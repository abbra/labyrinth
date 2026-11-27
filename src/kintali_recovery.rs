//! Exact shortest-path tree recovery from certified source distances.

use crate::kintali_preprocess::SourceGraph;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ParentEdge {
    pub(crate) parent: usize,
    pub(crate) original_edge: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RecoveryError {
    DistanceCountMismatch,
    InvalidSourceDistance,
    MissingDistance { vertex: usize },
    MissingTightPredecessor { vertex: usize },
}

pub(crate) fn recover_tree(
    graph: &SourceGraph,
    distances: &[Option<u128>],
) -> Result<Vec<Option<ParentEdge>>, RecoveryError> {
    let component_count = graph
        .original_to_vertex
        .iter()
        .filter_map(|vertex| *vertex)
        .max()
        .map_or(0, |vertex| vertex + 1);
    if distances.len() != component_count {
        return Err(RecoveryError::DistanceCountMismatch);
    }
    if distances.get(graph.source) != Some(&Some(0)) {
        return Err(RecoveryError::InvalidSourceDistance);
    }
    if let Some(vertex) = distances.iter().position(Option::is_none) {
        return Err(RecoveryError::MissingDistance { vertex });
    }

    let mut component_parents = vec![None; component_count];
    let mut roots = vec![graph.original_source; component_count];
    for edge in &graph.edges {
        let (Some(&Some(u_distance)), Some(&Some(v_distance))) =
            (distances.get(edge.u), distances.get(edge.v))
        else {
            continue;
        };
        if u_distance.checked_add(u128::from(edge.weight)) == Some(v_distance) {
            let parent = ParentEdge {
                parent: edge.original_u,
                original_edge: edge.original_edge,
            };
            if component_parents[edge.v]
                .is_none_or(|old: ParentEdge| parent.original_edge < old.original_edge)
            {
                component_parents[edge.v] = Some(parent);
                roots[edge.v] = edge.original_v;
            }
        }
        if v_distance.checked_add(u128::from(edge.weight)) == Some(u_distance) {
            let parent = ParentEdge {
                parent: edge.original_v,
                original_edge: edge.original_edge,
            };
            if component_parents[edge.u]
                .is_none_or(|old: ParentEdge| parent.original_edge < old.original_edge)
            {
                component_parents[edge.u] = Some(parent);
                roots[edge.u] = edge.original_u;
            }
        }
    }
    for (vertex, distance) in distances.iter().enumerate() {
        if distance.is_some() && vertex != graph.source && component_parents[vertex].is_none() {
            return Err(RecoveryError::MissingTightPredecessor { vertex });
        }
    }

    let mut parents = vec![None; graph.original_to_vertex.len()];
    let mut zero_adjacency = vec![Vec::new(); parents.len()];
    for &(u, v, edge_id) in &graph.zero_edges {
        zero_adjacency[u].push((v, edge_id));
        zero_adjacency[v].push((u, edge_id));
    }
    for component in 0..component_count {
        if distances[component].is_none() {
            continue;
        }
        let root = roots[component];
        if component != graph.source {
            parents[root] = component_parents[component];
        }
        let mut stack = vec![root];
        while let Some(parent) = stack.pop() {
            for &(child, edge_id) in &zero_adjacency[parent] {
                if graph.zero_component[child] == graph.zero_component[parent]
                    && parents[child].is_none()
                    && child != graph.original_source
                {
                    parents[child] = Some(ParentEdge {
                        parent,
                        original_edge: edge_id,
                    });
                    stack.push(child);
                }
            }
        }
    }
    Ok(parents)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_stable_tight_parent_edges_and_ignores_unreachable_vertices() {
        let input = [(0, 1, 3), (0, 2, 1), (2, 1, 2), (1, 3, 4), (4, 4, 1)];
        let graph = crate::kintali_preprocess::preprocess(5, &input, 0).unwrap();
        let parents = recover_tree(&graph, &[Some(0), Some(3), Some(1), Some(7)])
            .expect("exact distances have tight incoming edges");

        assert_eq!(parents[0], None);
        assert_eq!(
            parents[1],
            Some(ParentEdge {
                parent: 0,
                original_edge: 0
            })
        );
        assert_eq!(
            parents[2],
            Some(ParentEdge {
                parent: 0,
                original_edge: 1
            })
        );
        assert_eq!(
            parents[3],
            Some(ParentEdge {
                parent: 1,
                original_edge: 3
            })
        );
    }

    #[test]
    fn restores_zero_contracted_components_as_original_edge_trees() {
        let input = [(0, 1, 0), (1, 2, 0), (2, 3, 5), (3, 4, 0)];
        let graph = crate::kintali_preprocess::preprocess(5, &input, 1).unwrap();
        let component_count = graph
            .original_to_vertex
            .iter()
            .filter_map(|vertex| *vertex)
            .max()
            .unwrap()
            + 1;
        let mut distances = vec![None; component_count];
        for vertex in graph.original_to_vertex.iter().flatten() {
            distances[*vertex] = Some(if *vertex == graph.source { 0 } else { 5 });
        }

        let parents = recover_tree(&graph, &distances).unwrap();
        assert_eq!(parents[1], None);
        for vertex in [0, 2, 3, 4] {
            let parent = parents[vertex].expect("reachable vertex has a tree parent");
            let &(u, v, weight) = &input[parent.original_edge];
            assert!(u == vertex && v == parent.parent || v == vertex && u == parent.parent);
            let child_distance = distances[graph.original_to_vertex[vertex].unwrap()].unwrap();
            let parent_distance =
                distances[graph.original_to_vertex[parent.parent].unwrap()].unwrap();
            assert_eq!(parent_distance + u128::from(weight), child_distance);
        }
    }

    #[test]
    fn rejects_distances_without_a_tight_predecessor() {
        let graph = crate::kintali_preprocess::preprocess(2, &[(0, 1, 2)], 0).unwrap();
        assert_eq!(
            recover_tree(&graph, &[Some(0), Some(3)]),
            Err(RecoveryError::MissingTightPredecessor { vertex: 1 })
        );
    }

    #[test]
    fn rejects_missing_source_component_distances() {
        let graph = crate::kintali_preprocess::preprocess(3, &[(0, 1, 2), (1, 2, 3)], 0)
            .expect("valid source graph");
        assert_eq!(
            recover_tree(&graph, &[Some(0), Some(2), None]),
            Err(RecoveryError::MissingDistance { vertex: 2 })
        );
    }
}
