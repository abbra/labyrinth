//! Zero-edge contraction and source-component restriction for Kintali SSSP.

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PreprocessError {
    SourceOutOfRange { source: usize, vertex_count: usize },
    VertexOutOfRange { vertex: usize, vertex_count: usize },
}

impl fmt::Display for PreprocessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SourceOutOfRange {
                source,
                vertex_count,
            } => write!(f, "source {source} is outside 0..{vertex_count}"),
            Self::VertexOutOfRange {
                vertex,
                vertex_count,
            } => write!(f, "vertex {vertex} is outside 0..{vertex_count}"),
        }
    }
}

impl std::error::Error for PreprocessError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MappedEdge {
    pub(crate) u: usize,
    pub(crate) v: usize,
    pub(crate) weight: u64,
    pub(crate) original_edge: usize,
    pub(crate) original_u: usize,
    pub(crate) original_v: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SourceGraph {
    /// Zero-contracted vertex ID for each original vertex.
    pub(crate) zero_component: Vec<usize>,
    /// Local source-graph vertex ID, or `None` outside the source component.
    pub(crate) original_to_vertex: Vec<Option<usize>>,
    pub(crate) source: usize,
    pub(crate) original_source: usize,
    /// Original endpoints and edge ID for zero-weight edges in the source component.
    pub(crate) zero_edges: Vec<(usize, usize, usize)>,
    pub(crate) edges: Vec<MappedEdge>,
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

    fn find(&mut self, vertex: usize) -> usize {
        if self.parent[vertex] != vertex {
            self.parent[vertex] = self.find(self.parent[vertex]);
        }
        self.parent[vertex]
    }

    fn union(&mut self, a: usize, b: usize) {
        let mut a = self.find(a);
        let mut b = self.find(b);
        if a == b {
            return;
        }
        if self.size[a] < self.size[b] {
            std::mem::swap(&mut a, &mut b);
        }
        self.parent[b] = a;
        self.size[a] += self.size[b];
    }
}

pub(crate) fn preprocess(
    vertex_count: usize,
    edges: &[(usize, usize, u64)],
    source: usize,
) -> Result<SourceGraph, PreprocessError> {
    let original_source = source;
    if source >= vertex_count {
        return Err(PreprocessError::SourceOutOfRange {
            source,
            vertex_count,
        });
    }
    for &(u, v, _) in edges {
        for vertex in [u, v] {
            if vertex >= vertex_count {
                return Err(PreprocessError::VertexOutOfRange {
                    vertex,
                    vertex_count,
                });
            }
        }
    }

    let mut dsu = Dsu::new(vertex_count);
    for &(u, v, weight) in edges {
        if weight == 0 {
            dsu.union(u, v);
        }
    }

    let mut root_to_component = vec![usize::MAX; vertex_count];
    let mut zero_component = vec![0; vertex_count];
    let mut component_count = 0;
    for (vertex, component) in zero_component.iter_mut().enumerate() {
        let root = dsu.find(vertex);
        if root_to_component[root] == usize::MAX {
            root_to_component[root] = component_count;
            component_count += 1;
        }
        *component = root_to_component[root];
    }

    let mut adjacency = vec![Vec::new(); component_count];
    for &(u, v, weight) in edges {
        if weight > 0 {
            let a = zero_component[u];
            let b = zero_component[v];
            if a != b {
                adjacency[a].push(b);
                adjacency[b].push(a);
            }
        }
    }
    let source_component = zero_component[source];
    let mut reachable = vec![false; component_count];
    let mut queue = vec![source_component];
    reachable[source_component] = true;
    let mut head = 0;
    while head < queue.len() {
        let u = queue[head];
        head += 1;
        for &v in &adjacency[u] {
            if !reachable[v] {
                reachable[v] = true;
                queue.push(v);
            }
        }
    }

    let mut component_to_vertex = vec![None; component_count];
    let mut retained_vertices = 0;
    for (component, &is_reachable) in reachable.iter().enumerate() {
        if is_reachable {
            component_to_vertex[component] = Some(retained_vertices);
            retained_vertices += 1;
        }
    }
    let original_to_vertex: Vec<Option<usize>> = zero_component
        .iter()
        .map(|&component| component_to_vertex[component])
        .collect();
    let source = component_to_vertex[source_component]
        .expect("source component is marked reachable before remapping");
    let mut mapped_edges = Vec::new();
    for (original_edge, &(u_original, v_original, weight)) in edges.iter().enumerate() {
        if weight == 0 {
            continue;
        }
        if let (Some(u), Some(v)) = (
            original_to_vertex[u_original],
            original_to_vertex[v_original],
        ) {
            if u != v {
                mapped_edges.push(MappedEdge {
                    u,
                    v,
                    weight,
                    original_edge,
                    original_u: u_original,
                    original_v: v_original,
                });
            }
        }
    }

    let zero_edges = edges
        .iter()
        .enumerate()
        .filter_map(|(edge_id, &(u, v, weight))| {
            (weight == 0 && reachable[zero_component[u]]).then_some((u, v, edge_id))
        })
        .collect();

    Ok(SourceGraph {
        zero_component,
        original_to_vertex,
        source,
        original_source,
        zero_edges,
        edges: mapped_edges,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contracts_zero_edges_and_restricts_to_source_component() {
        let edges = [
            (0, 1, 0),
            (1, 2, 3),
            (2, 3, 0),
            (3, 4, 5),
            (5, 6, 0),
            (4, 4, 2),
        ];
        let graph = preprocess(7, &edges, 0).unwrap();

        assert_eq!(graph.zero_component[0], graph.zero_component[1]);
        assert_eq!(graph.zero_component[2], graph.zero_component[3]);
        assert_eq!(
            graph.original_to_vertex,
            [Some(0), Some(0), Some(1), Some(1), Some(2), None, None]
        );
        assert_eq!(graph.source, 0);
        assert_eq!(
            graph.edges,
            [
                MappedEdge {
                    u: 0,
                    v: 1,
                    weight: 3,
                    original_edge: 1,
                    original_u: 1,
                    original_v: 2,
                },
                MappedEdge {
                    u: 1,
                    v: 2,
                    weight: 5,
                    original_edge: 3,
                    original_u: 3,
                    original_v: 4,
                },
            ]
        );
    }

    #[test]
    fn rejects_invalid_source_and_endpoints() {
        assert_eq!(
            preprocess(2, &[], 2),
            Err(PreprocessError::SourceOutOfRange {
                source: 2,
                vertex_count: 2,
            })
        );
        assert_eq!(
            preprocess(2, &[(0, 2, 1)], 0),
            Err(PreprocessError::VertexOutOfRange {
                vertex: 2,
                vertex_count: 2,
            })
        );
    }
}
