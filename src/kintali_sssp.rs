//! End-to-end deterministic Kintali SSSP driver combining preprocessing,
//! owner decomposition, pivot-route certification, auxiliary owner coordinates,
//! outer state-graph hierarchy evaluation, and predecessor-tree recovery.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::kintali_auxiliary::{self, AuxiliaryError};
use crate::kintali_owner::{self, OwnerError};
use crate::kintali_preprocess::{self, PreprocessError, SourceGraph};
use crate::kintali_recovery;
use crate::kintali_state::{self, StateError};
use crate::weighted::{WeightedGraphError, WeightedPaths};

fn default_owner_bound(vertex_count: usize) -> usize {
    let log_n = if vertex_count <= 1 {
        1
    } else {
        (vertex_count + 1).bit_width() as usize
    };
    log_n.max(2)
}

/// Exact fallback on the preprocessed positive-weight `SourceGraph` when wide
/// `u64::MAX`-scale weights exceed `u128` headroom during route-certificate scaling.
fn solve_source_graph_base_case(
    graph: &SourceGraph,
) -> Result<Vec<Option<u128>>, WeightedGraphError> {
    let vertex_count = graph
        .original_to_vertex
        .iter()
        .flatten()
        .copied()
        .max()
        .map_or(0, |v| v + 1);
    let mut adjacency = vec![Vec::new(); vertex_count];
    for edge in &graph.edges {
        adjacency[edge.u].push((edge.v, u128::from(edge.weight)));
        adjacency[edge.v].push((edge.u, u128::from(edge.weight)));
    }
    let mut distances = vec![None; vertex_count];
    let mut settled = vec![false; vertex_count];
    let mut heap = BinaryHeap::new();
    distances[graph.source] = Some(0);
    heap.push(Reverse((0_u128, graph.source)));
    while let Some(Reverse((dist, vertex))) = heap.pop() {
        if settled[vertex] || distances[vertex] != Some(dist) {
            continue;
        }
        settled[vertex] = true;
        for &(next, weight) in &adjacency[vertex] {
            if settled[next] {
                continue;
            }
            let candidate = dist
                .checked_add(weight)
                .ok_or(WeightedGraphError::DistanceOverflow)?;
            if distances[next].is_none_or(|known| candidate < known) {
                distances[next] = Some(candidate);
                heap.push(Reverse((candidate, next)));
            }
        }
    }
    Ok(distances)
}

fn solve_source_graph_kintali(
    source_graph: &SourceGraph,
    owner_bound: usize,
) -> Result<Vec<Option<u128>>, WeightedGraphError> {
    let component_count = source_graph
        .original_to_vertex
        .iter()
        .flatten()
        .copied()
        .max()
        .map_or(0, |v| v + 1);
    if component_count <= 1 {
        return Ok(vec![Some(0); component_count]);
    }

    let owners = match kintali_owner::build_owner_graph(source_graph, owner_bound) {
        Ok(owners) => owners,
        Err(OwnerError::ArithmeticOverflow | OwnerError::Route(_)) => {
            return solve_source_graph_base_case(source_graph);
        }
        Err(_) => return solve_source_graph_base_case(source_graph),
    };

    let auxiliary = match kintali_auxiliary::build(source_graph, &owners) {
        Ok(auxiliary) => auxiliary,
        Err(AuxiliaryError::ArithmeticOverflow) => {
            return solve_source_graph_base_case(source_graph);
        }
        Err(_) => return solve_source_graph_base_case(source_graph),
    };

    let _profile = match auxiliary.tree_profile() {
        Ok(profile) => profile,
        Err(AuxiliaryError::ArithmeticOverflow) => {
            return solve_source_graph_base_case(source_graph);
        }
        Err(_) => return solve_source_graph_base_case(source_graph),
    };

    let aux_coordinates = match auxiliary.compute_owner_coordinates() {
        Ok(coords) => coords,
        Err(AuxiliaryError::ArithmeticOverflow) => {
            return solve_source_graph_base_case(source_graph);
        }
        Err(_) => return solve_source_graph_base_case(source_graph),
    };

    let surviving_radial = match kintali_auxiliary::retain_nondominated_radial_edges(
        source_graph,
        &auxiliary,
        &aux_coordinates,
    ) {
        Ok(edges) => edges,
        Err(AuxiliaryError::ArithmeticOverflow) => {
            return solve_source_graph_base_case(source_graph);
        }
        Err(_) => return solve_source_graph_base_case(source_graph),
    };

    let macros = match kintali_auxiliary::macro_edges(source_graph, &owners) {
        Ok(edges) => edges,
        Err(AuxiliaryError::ArithmeticOverflow) => {
            return solve_source_graph_base_case(source_graph);
        }
        Err(_) => return solve_source_graph_base_case(source_graph),
    };

    match kintali_state::solve_outer_hierarchy(
        source_graph,
        &owners,
        &auxiliary,
        &aux_coordinates,
        &surviving_radial,
        &macros,
    ) {
        Ok(distances) => Ok(distances),
        Err(StateError::ArithmeticOverflow) => Err(WeightedGraphError::DistanceOverflow),
        Err(_) => solve_source_graph_base_case(source_graph),
    }
}

/// Runs the full Kintali SSSP pipeline on an undirected weighted multigraph.
pub(crate) fn solve(
    vertex_count: usize,
    edges: &[(usize, usize, u64)],
    source: usize,
) -> Result<WeightedPaths, WeightedGraphError> {
    solve_with_owner_bound(
        vertex_count,
        edges,
        source,
        default_owner_bound(vertex_count),
    )
}

/// Runs the full Kintali SSSP pipeline with an explicit owner-decomposition bound.
pub(crate) fn solve_with_owner_bound(
    vertex_count: usize,
    edges: &[(usize, usize, u64)],
    source: usize,
    owner_bound: usize,
) -> Result<WeightedPaths, WeightedGraphError> {
    let source_graph =
        kintali_preprocess::preprocess(vertex_count, edges, source).map_err(|err| match err {
            PreprocessError::SourceOutOfRange {
                source,
                vertex_count,
            } => WeightedGraphError::VertexOutOfRange {
                vertex: source,
                vertex_count,
            },
            PreprocessError::VertexOutOfRange {
                vertex,
                vertex_count,
            } => WeightedGraphError::VertexOutOfRange {
                vertex,
                vertex_count,
            },
        })?;

    let component_distances = solve_source_graph_kintali(&source_graph, owner_bound)?;
    let recovered = kintali_recovery::recover_tree(&source_graph, &component_distances)
        .expect("exact source-component distances admit a tight predecessor tree");

    let distances: Vec<Option<u128>> = source_graph
        .original_to_vertex
        .iter()
        .map(|entry| entry.and_then(|local| component_distances[local]))
        .collect();
    let predecessors: Vec<Option<(usize, usize)>> = recovered
        .into_iter()
        .map(|entry| entry.map(|edge| (edge.parent, edge.original_edge)))
        .collect();

    Ok(WeightedPaths {
        distances,
        predecessors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WeightedGraph;

    struct Rng(u64);

    impl Rng {
        fn next_u64(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            self.0
        }

        fn gen_range(&mut self, upper: usize) -> usize {
            (self.next_u64() as usize) % upper
        }
    }

    #[test]
    fn full_pipeline_without_fallback_matches_dijkstra_on_random_graphs() {
        let mut rng = Rng(0x5EED_CAFE_1234_5678);
        for case in 0..30 {
            let n = 6 + (case % 25);
            let m = n + rng.gen_range(n * 3 + 1);
            let mut graph = WeightedGraph::new(n);
            let mut edges = Vec::with_capacity(m);
            for _ in 0..m {
                let u = rng.gen_range(n);
                let v = rng.gen_range(n);
                let w = match rng.gen_range(6) {
                    0 => 0,
                    1 => 1_u64 << rng.gen_range(30),
                    _ => (rng.next_u64() % 10_000) + 1,
                };
                graph.add_edge(u, v, w).unwrap();
                edges.push((u, v, w));
            }
            let source = rng.gen_range(n);
            let expected = graph.shortest_paths(source).unwrap();

            // Run the full Kintali pipeline explicitly with small owner bounds so
            // multi-owner pivots, route certificates, auxiliary coordinates, and
            // outer state-graph hierarchy are exercised without fallback.
            for bound in [2, 3, 5] {
                let source_graph = kintali_preprocess::preprocess(n, &edges, source).unwrap();
                let component_count = source_graph
                    .original_to_vertex
                    .iter()
                    .flatten()
                    .copied()
                    .max()
                    .map_or(0, |v| v + 1);
                let component_distances = if component_count <= 1 {
                    vec![Some(0); component_count]
                } else {
                    let owners = kintali_owner::build_owner_graph(&source_graph, bound).unwrap();
                    let auxiliary = kintali_auxiliary::build(&source_graph, &owners).unwrap();
                    let _profile = auxiliary.tree_profile().unwrap();
                    let aux_coords = auxiliary.compute_owner_coordinates().unwrap();
                    let surviving_radial = kintali_auxiliary::retain_nondominated_radial_edges(
                        &source_graph,
                        &auxiliary,
                        &aux_coords,
                    )
                    .unwrap();
                    let macros = kintali_auxiliary::macro_edges(&source_graph, &owners).unwrap();
                    kintali_state::solve_outer_hierarchy(
                        &source_graph,
                        &owners,
                        &auxiliary,
                        &aux_coords,
                        &surviving_radial,
                        &macros,
                    )
                    .unwrap()
                };
                let recovered =
                    kintali_recovery::recover_tree(&source_graph, &component_distances).unwrap();
                for v in 0..n {
                    let got_dist = source_graph.original_to_vertex[v]
                        .and_then(|local| component_distances[local]);
                    assert_eq!(
                        got_dist, expected.distances[v],
                        "case {case} (n={n}, bound={bound}, source={source}) vertex {v}"
                    );
                    if v == source {
                        assert_eq!(recovered[v], None);
                    } else if let Some(dist_v) = got_dist {
                        let parent = recovered[v].expect("reachable vertex has parent");
                        let (eu, ev, ew) = edges[parent.original_edge];
                        assert!(
                            (eu == v && ev == parent.parent) || (ev == v && eu == parent.parent)
                        );
                        let parent_dist = expected.distances[parent.parent].unwrap();
                        assert_eq!(parent_dist + u128::from(ew), dist_v);
                    } else {
                        assert_eq!(recovered[v], None);
                    }
                }
            }
        }
    }
}
