//! End-to-end deterministic Kintali SSSP driver combining preprocessing,
//! MST chord pruning, owner decomposition, pivot-route certification,
//! auxiliary owner coordinates, outer state-graph hierarchy evaluation,
//! and predecessor-tree recovery.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::kintali_auxiliary::{self, AuxiliaryError};
use crate::kintali_owner::{self, OwnerError};
use crate::kintali_preprocess::{self, PreprocessError, SourceGraph};
use crate::kintali_quotient::MergeLca;
use crate::kintali_recovery;
use crate::kintali_state::{self, OuterStateGraph, StateError};
use crate::weighted::{WeightedGraphError, WeightedPaths};

fn default_owner_bound(vertex_count: usize) -> usize {
    let log_n = if vertex_count <= 1 {
        1
    } else {
        (vertex_count + 1).bit_width() as usize
    };
    log_n.max(2)
}

struct Dsu {
    parent: Vec<usize>,
    size: Vec<usize>,
}

impl Dsu {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
            size: vec![1; n],
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) -> bool {
        let (mut a, mut b) = (self.find(a), self.find(b));
        if a == b {
            return false;
        }
        if self.size[a] < self.size[b] {
            std::mem::swap(&mut a, &mut b);
        }
        self.parent[b] = a;
        self.size[a] += self.size[b];
        true
    }
}

/// Discards non-tree edges strictly longer than their MST path (Section 4.1).
///
/// A shortest path cannot use an edge `e = xy` with `w(e) > T[x, y]`, because
/// replacing `e` with the tree path strictly shortens the walk.
fn prune_mst_dominated_edges(source_graph: &mut SourceGraph) {
    let vertex_count = source_graph
        .original_to_vertex
        .iter()
        .flatten()
        .copied()
        .max()
        .map_or(0, |v| v + 1);
    if vertex_count <= 1 || source_graph.edges.len() < vertex_count {
        return;
    }

    let mut edge_order: Vec<usize> = (0..source_graph.edges.len()).collect();
    edge_order.sort_by_key(|&i| {
        (
            source_graph.edges[i].weight,
            source_graph.edges[i].original_edge,
        )
    });

    let mut dsu = Dsu::new(vertex_count);
    let mut is_tree = vec![false; source_graph.edges.len()];
    let mut adjacency = vec![Vec::new(); vertex_count];
    let mut tree_count = 0;
    for edge_idx in edge_order {
        let edge = source_graph.edges[edge_idx];
        if dsu.union(edge.u, edge.v) {
            is_tree[edge_idx] = true;
            adjacency[edge.u].push((edge.v, u128::from(edge.weight)));
            adjacency[edge.v].push((edge.u, u128::from(edge.weight)));
            tree_count += 1;
        }
    }
    if tree_count != vertex_count - 1 {
        return;
    }

    // Root the MST at 0, compute root distances, and build LCA children lists.
    let mut parent = vec![usize::MAX; vertex_count];
    let mut root_dist = vec![0_u128; vertex_count];
    let mut children = vec![Vec::new(); vertex_count];
    parent[0] = 0;
    let mut stack = vec![0];
    while let Some(u) = stack.pop() {
        for &(v, w) in &adjacency[u] {
            if parent[v] == usize::MAX {
                let Some(next_dist) = root_dist[u].checked_add(w) else {
                    // If MST root distances overflow u128, skip pruning safely.
                    return;
                };
                parent[v] = u;
                root_dist[v] = next_dist;
                children[u].push(v);
                stack.push(v);
            }
        }
    }
    let lca = MergeLca::new(&children, &[0], vertex_count);

    let mut retained = Vec::with_capacity(source_graph.edges.len());
    for (idx, edge) in source_graph.edges.iter().copied().enumerate() {
        if is_tree[idx] {
            retained.push(edge);
            continue;
        }
        let ancestor = lca.lca(edge.u, edge.v);
        let tree_path = (root_dist[edge.u] - root_dist[ancestor])
            .checked_add(root_dist[edge.v] - root_dist[ancestor]);
        if tree_path.is_none_or(|path_len| u128::from(edge.weight) <= path_len) {
            retained.push(edge);
        }
    }
    source_graph.edges = retained;
}

/// Exact fallback on the preprocessed positive-weight `SourceGraph` when wide
/// `u64::MAX`-scale weights exceed `u128` headroom during route-certificate scaling.
fn solve_source_graph_base_case(
    graph: &SourceGraph,
    source: usize,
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
    let mut heap = BinaryHeap::with_capacity(vertex_count);
    distances[source] = Some(0);
    heap.push(Reverse((0_u128, source)));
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

enum PreparedComponent {
    Singleton,
    StateGraph(OuterStateGraph),
    Fallback,
}

struct ComponentIndex {
    source_graph: SourceGraph,
    prepared: PreparedComponent,
}

/// Source-independent Kintali SSSP index for repeated single-source queries.
///
/// Built once per [`crate::WeightedGraph`] via [`crate::WeightedGraph::prepare_kintali`],
/// this reuses zero-edge contraction, MST chord pruning, owner decomposition,
/// pivot-route certification, auxiliary owner coordinates, and the outer state graph
/// across any number of [`KintaliIndex::shortest_paths`] queries.
#[derive(Debug)]
pub struct KintaliIndex {
    vertex_count: usize,
    vertex_component: Vec<Option<usize>>,
    components: Vec<ComponentIndex>,
}

impl std::fmt::Debug for ComponentIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ComponentIndex")
            .field("edges", &self.source_graph.edges.len())
            .finish()
    }
}

fn prepare_component(source_graph: &SourceGraph, owner_bound: usize) -> PreparedComponent {
    let component_count = source_graph
        .original_to_vertex
        .iter()
        .flatten()
        .copied()
        .max()
        .map_or(0, |v| v + 1);
    if component_count <= 1 {
        return PreparedComponent::Singleton;
    }

    let Ok(owners) = kintali_owner::build_owner_graph(source_graph, owner_bound) else {
        return PreparedComponent::Fallback;
    };
    let Ok(auxiliary) = kintali_auxiliary::build(source_graph, &owners) else {
        return PreparedComponent::Fallback;
    };
    let Ok(_profile) = auxiliary.tree_profile() else {
        return PreparedComponent::Fallback;
    };
    let Ok(aux_coordinates) = auxiliary.compute_owner_coordinates() else {
        return PreparedComponent::Fallback;
    };
    let Ok(surviving_radial) = kintali_auxiliary::retain_nondominated_radial_edges(
        source_graph,
        &auxiliary,
        &aux_coordinates,
    ) else {
        return PreparedComponent::Fallback;
    };
    let Ok(macros) = kintali_auxiliary::macro_edges(source_graph, &owners) else {
        return PreparedComponent::Fallback;
    };
    match kintali_state::build_outer_state_graph(
        source_graph,
        &owners,
        &auxiliary,
        &aux_coordinates,
        &surviving_radial,
        &macros,
    ) {
        Ok(state_graph) => PreparedComponent::StateGraph(state_graph),
        Err(_) => PreparedComponent::Fallback,
    }
}

impl KintaliIndex {
    pub(crate) fn new(vertex_count: usize, edges: &[(usize, usize, u64)]) -> Self {
        let mut has_edge = vec![false; vertex_count];
        for &(u, v, _) in edges {
            has_edge[u] = true;
            has_edge[v] = true;
        }
        let mut vertex_component = vec![None; vertex_count];
        let mut components = Vec::new();
        for start in 0..vertex_count {
            if !has_edge[start] || vertex_component[start].is_some() {
                continue;
            }
            let mut source_graph = kintali_preprocess::preprocess(vertex_count, edges, start)
                .expect("validated WeightedGraph edges and vertex range");
            prune_mst_dominated_edges(&mut source_graph);
            let comp_id = components.len();
            let local_count = source_graph
                .original_to_vertex
                .iter()
                .flatten()
                .copied()
                .max()
                .map_or(0, |v| v + 1);
            for (v, entry) in source_graph.original_to_vertex.iter().enumerate() {
                if entry.is_some() {
                    vertex_component[v] = Some(comp_id);
                }
            }
            let prepared = prepare_component(&source_graph, default_owner_bound(local_count));
            components.push(ComponentIndex {
                source_graph,
                prepared,
            });
        }
        Self {
            vertex_count,
            vertex_component,
            components,
        }
    }

    /// Computes exact shortest-path distances and a predecessor tree from `source`
    /// using the precomputed Kintali hierarchy.
    ///
    /// # Errors
    /// Returns an error if `source` is outside the graph or a path sum overflows `u128`.
    pub fn shortest_paths(&self, source: usize) -> Result<WeightedPaths, WeightedGraphError> {
        if source >= self.vertex_count {
            return Err(WeightedGraphError::VertexOutOfRange {
                vertex: source,
                vertex_count: self.vertex_count,
            });
        }
        let Some(comp_id) = self.vertex_component[source] else {
            let mut distances = vec![None; self.vertex_count];
            distances[source] = Some(0);
            return Ok(WeightedPaths {
                distances,
                predecessors: vec![None; self.vertex_count],
            });
        };
        let comp = &self.components[comp_id];
        let local_source = comp.source_graph.original_to_vertex[source]
            .expect("source belongs to its own connected component");

        let component_distances = match &comp.prepared {
            PreparedComponent::Singleton => vec![Some(0)],
            PreparedComponent::StateGraph(state_graph) => {
                match kintali_state::evaluate_from_source(state_graph, local_source) {
                    Ok(distances) => distances,
                    Err(StateError::ArithmeticOverflow) => {
                        return Err(WeightedGraphError::DistanceOverflow);
                    }
                    Err(_) => solve_source_graph_base_case(&comp.source_graph, local_source)?,
                }
            }
            PreparedComponent::Fallback => {
                solve_source_graph_base_case(&comp.source_graph, local_source)?
            }
        };

        let mut query_graph = comp.source_graph.clone();
        query_graph.source = local_source;
        query_graph.original_source = source;
        let recovered = kintali_recovery::recover_tree(&query_graph, &component_distances)
            .expect("exact source-component distances admit a tight predecessor tree");

        let distances: Vec<Option<u128>> = comp
            .source_graph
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
            return solve_source_graph_base_case(source_graph, source_graph.source);
        }
        Err(_) => return solve_source_graph_base_case(source_graph, source_graph.source),
    };

    let auxiliary = match kintali_auxiliary::build(source_graph, &owners) {
        Ok(auxiliary) => auxiliary,
        Err(AuxiliaryError::ArithmeticOverflow) => {
            return solve_source_graph_base_case(source_graph, source_graph.source);
        }
        Err(_) => return solve_source_graph_base_case(source_graph, source_graph.source),
    };

    let _profile = match auxiliary.tree_profile() {
        Ok(profile) => profile,
        Err(AuxiliaryError::ArithmeticOverflow) => {
            return solve_source_graph_base_case(source_graph, source_graph.source);
        }
        Err(_) => return solve_source_graph_base_case(source_graph, source_graph.source),
    };

    let aux_coordinates = match auxiliary.compute_owner_coordinates() {
        Ok(coords) => coords,
        Err(AuxiliaryError::ArithmeticOverflow) => {
            return solve_source_graph_base_case(source_graph, source_graph.source);
        }
        Err(_) => return solve_source_graph_base_case(source_graph, source_graph.source),
    };

    let surviving_radial = match kintali_auxiliary::retain_nondominated_radial_edges(
        source_graph,
        &auxiliary,
        &aux_coordinates,
    ) {
        Ok(edges) => edges,
        Err(AuxiliaryError::ArithmeticOverflow) => {
            return solve_source_graph_base_case(source_graph, source_graph.source);
        }
        Err(_) => return solve_source_graph_base_case(source_graph, source_graph.source),
    };

    let macros = match kintali_auxiliary::macro_edges(source_graph, &owners) {
        Ok(edges) => edges,
        Err(AuxiliaryError::ArithmeticOverflow) => {
            return solve_source_graph_base_case(source_graph, source_graph.source);
        }
        Err(_) => return solve_source_graph_base_case(source_graph, source_graph.source),
    };

    let state_graph = match kintali_state::build_outer_state_graph(
        source_graph,
        &owners,
        &auxiliary,
        &aux_coordinates,
        &surviving_radial,
        &macros,
    ) {
        Ok(state_graph) => state_graph,
        Err(_) => return solve_source_graph_base_case(source_graph, source_graph.source),
    };

    match kintali_state::evaluate_from_source(&state_graph, source_graph.source) {
        Ok(distances) => Ok(distances),
        Err(StateError::ArithmeticOverflow) => Err(WeightedGraphError::DistanceOverflow),
        Err(_) => solve_source_graph_base_case(source_graph, source_graph.source),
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
    let mut source_graph =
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
    prune_mst_dominated_edges(&mut source_graph);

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
    fn prunes_edges_strictly_longer_than_mst_path() {
        let mut graph =
            kintali_preprocess::preprocess(3, &[(0, 1, 2), (1, 2, 3), (0, 2, 5), (0, 2, 6)], 0)
                .unwrap();
        prune_mst_dominated_edges(&mut graph);
        let retained: Vec<_> = graph.edges.iter().map(|e| e.original_edge).collect();
        assert_eq!(retained, vec![0, 1, 2]);
    }

    #[test]
    fn prepared_index_matches_dijkstra_from_every_source() {
        let mut graph = WeightedGraph::new(10);
        for &(u, v, w) in &[
            (0, 1, 0),
            (1, 2, 3),
            (2, 3, 4),
            (0, 3, 20),
            (3, 4, 2),
            (2, 4, 5),
            (5, 6, 1),
            (6, 7, 2),
            (5, 7, 10),
        ] {
            graph.add_edge(u, v, w).unwrap();
        }
        let index = graph.prepare_kintali();
        for source in 0..10 {
            let expected = graph.shortest_paths(source).unwrap();
            let got = index.shortest_paths(source).unwrap();
            assert_eq!(got.distances, expected.distances, "source {source}");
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

            for bound in [2, 3, 5] {
                let mut source_graph = kintali_preprocess::preprocess(n, &edges, source).unwrap();
                prune_mst_dominated_edges(&mut source_graph);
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
