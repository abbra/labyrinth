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
    MissingTightPredecessor { vertex: usize },
}

pub(crate) fn recover_tree(
    graph: &SourceGraph,
    distances: &[Option<u128>],
) -> Result<Vec<Option<ParentEdge>>, RecoveryError> {
    let vertex_count = graph
        .original_to_vertex
        .iter()
        .filter_map(|vertex| *vertex)
        .max()
        .map_or(0, |vertex| vertex + 1);
    if distances.len() != vertex_count {
        return Err(RecoveryError::DistanceCountMismatch);
    }
    if distances.get(graph.source) != Some(&Some(0)) {
        return Err(RecoveryError::InvalidSourceDistance);
    }

    let mut parents = vec![None; distances.len()];
    for edge in &graph.edges {
        let (Some(&Some(u_distance)), Some(&Some(v_distance))) =
            (distances.get(edge.u), distances.get(edge.v))
        else {
            continue;
        };
        if u_distance.checked_add(u128::from(edge.weight)) == Some(v_distance) {
            let parent = ParentEdge {
                parent: edge.u,
                original_edge: edge.original_edge,
            };
            if parents[edge.v]
                .is_none_or(|old: ParentEdge| parent.original_edge < old.original_edge)
            {
                parents[edge.v] = Some(parent);
            }
        }
        if v_distance.checked_add(u128::from(edge.weight)) == Some(u_distance) {
            let parent = ParentEdge {
                parent: edge.v,
                original_edge: edge.original_edge,
            };
            if parents[edge.u]
                .is_none_or(|old: ParentEdge| parent.original_edge < old.original_edge)
            {
                parents[edge.u] = Some(parent);
            }
        }
    }

    for (vertex, distance) in distances.iter().enumerate() {
        if distance.is_some() && vertex != graph.source && parents[vertex].is_none() {
            return Err(RecoveryError::MissingTightPredecessor { vertex });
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
    fn rejects_distances_without_a_tight_predecessor() {
        let graph = crate::kintali_preprocess::preprocess(2, &[(0, 1, 2)], 0).unwrap();
        assert_eq!(
            recover_tree(&graph, &[Some(0), Some(3)]),
            Err(RecoveryError::MissingTightPredecessor { vertex: 1 })
        );
    }
}
