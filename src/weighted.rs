//! Weighted undirected multigraphs and an exact integer-weight reference solver.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fmt;

/// A stable identifier for an edge in a [`WeightedGraph`].
pub type EdgeId = usize;

/// An undirected multigraph with nonnegative integer edge weights.
#[derive(Clone, Debug, Default)]
pub struct WeightedGraph {
    adjacency: Vec<Vec<AdjacentEdge>>,
    edges: Vec<(usize, usize, u64)>,
}

#[derive(Clone, Copy, Debug)]
struct AdjacentEdge {
    to: usize,
    weight: u64,
    edge: EdgeId,
}

/// The result of a single-source shortest-path computation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeightedPaths {
    /// Exact path costs; `None` means unreachable.
    pub distances: Vec<Option<u128>>,
    /// The edge and previous vertex selected for each reachable non-source vertex.
    pub predecessors: Vec<Option<(usize, EdgeId)>>,
}

/// Errors produced by weighted graph operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WeightedGraphError {
    /// An endpoint or source is outside the graph's vertex range.
    VertexOutOfRange { vertex: usize, vertex_count: usize },
    /// A path sum exceeds the exact accumulator type.
    DistanceOverflow,
}

impl fmt::Display for WeightedGraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::VertexOutOfRange {
                vertex,
                vertex_count,
            } => {
                write!(f, "vertex {vertex} is outside graph of size {vertex_count}")
            }
            Self::DistanceOverflow => f.write_str("shortest-path distance overflow"),
        }
    }
}

impl std::error::Error for WeightedGraphError {}

impl WeightedGraph {
    /// Creates a graph with `vertex_count` vertices and no edges.
    #[must_use]
    pub fn new(vertex_count: usize) -> Self {
        Self {
            adjacency: vec![Vec::new(); vertex_count],
            edges: Vec::new(),
        }
    }

    /// Returns the number of vertices.
    #[must_use]
    pub fn vertex_count(&self) -> usize {
        self.adjacency.len()
    }

    /// Returns the number of undirected edges, including parallel edges and loops.
    #[must_use]
    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    /// Adds an undirected edge and returns its stable identifier.
    ///
    /// Parallel edges and self-loops are retained as distinct input edges.
    ///
    /// # Errors
    /// Returns [`WeightedGraphError::VertexOutOfRange`] if either endpoint is invalid.
    pub fn add_edge(
        &mut self,
        u: usize,
        v: usize,
        weight: u64,
    ) -> Result<EdgeId, WeightedGraphError> {
        for vertex in [u, v] {
            if vertex >= self.vertex_count() {
                return Err(WeightedGraphError::VertexOutOfRange {
                    vertex,
                    vertex_count: self.vertex_count(),
                });
            }
        }

        let edge = self.edges.len();
        self.edges.push((u, v, weight));
        self.adjacency[u].push(AdjacentEdge {
            to: v,
            weight,
            edge,
        });
        self.adjacency[v].push(AdjacentEdge {
            to: u,
            weight,
            edge,
        });
        Ok(edge)
    }

    /// Returns an edge as `(u, v, weight)` by its stable identifier.
    #[must_use]
    pub fn edge(&self, edge: EdgeId) -> Option<(usize, usize, u64)> {
        self.edges.get(edge).copied()
    }

    /// Computes exact shortest-path distances and a predecessor tree from `source`.
    ///
    /// Distances use a `u128` accumulator; edge weights remain `u64`.
    ///
    /// # Errors
    /// Returns an error if `source` is outside this graph or a path sum overflows `u128`.
    pub fn shortest_paths(&self, source: usize) -> Result<WeightedPaths, WeightedGraphError> {
        let n = self.vertex_count();
        if source >= n {
            return Err(WeightedGraphError::VertexOutOfRange {
                vertex: source,
                vertex_count: n,
            });
        }

        let mut distances = vec![None; n];
        let mut predecessors = vec![None; n];
        let mut settled = vec![false; n];
        let mut heap = BinaryHeap::with_capacity(n);
        distances[source] = Some(0);
        heap.push(Reverse((0_u128, source)));

        while let Some(Reverse((distance, vertex))) = heap.pop() {
            if settled[vertex] || distances[vertex] != Some(distance) {
                continue;
            }
            settled[vertex] = true;

            for adjacent in &self.adjacency[vertex] {
                if settled[adjacent.to] {
                    continue;
                }
                let candidate = distance
                    .checked_add(u128::from(adjacent.weight))
                    .ok_or(WeightedGraphError::DistanceOverflow)?;
                if distances[adjacent.to].is_none_or(|known| candidate < known) {
                    distances[adjacent.to] = Some(candidate);
                    predecessors[adjacent.to] = Some((vertex, adjacent.edge));
                    heap.push(Reverse((candidate, adjacent.to)));
                }
            }
        }

        Ok(WeightedPaths {
            distances,
            predecessors,
        })
    }

    /// Precomputes source-independent Kintali SSSP structures for repeated queries.
    ///
    /// Use [`crate::KintaliIndex::shortest_paths`] to answer single-source shortest-path
    /// queries without rebuilding the owner decomposition, route certificates, auxiliary
    /// coordinates, or outer state graph.
    #[must_use]
    pub fn prepare_kintali(&self) -> crate::kintali_sssp::KintaliIndex {
        crate::kintali_sssp::KintaliIndex::new(self.vertex_count(), &self.edges)
    }

    /// Computes exact shortest-path distances and a predecessor tree from `source`
    /// using Kintali's deterministic single-source shortest-path algorithm.
    ///
    /// Distances use a `u128` accumulator; edge weights remain `u64`.
    ///
    /// # Errors
    /// Returns an error if `source` is outside this graph or a path sum overflows `u128`.
    pub fn shortest_paths_kintali(
        &self,
        source: usize,
    ) -> Result<WeightedPaths, WeightedGraphError> {
        crate::kintali_sssp::solve(self.vertex_count(), &self.edges, source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_parallel_edges_and_returns_exact_tree() {
        let mut graph = WeightedGraph::new(5);
        let expensive = graph.add_edge(0, 1, 9).expect("valid endpoint");
        let cheap = graph.add_edge(0, 1, 2).expect("valid endpoint");
        let zero = graph.add_edge(1, 2, 0).expect("valid endpoint");
        graph.add_edge(2, 3, 4).expect("valid endpoint");
        graph.add_edge(0, 3, 20).expect("valid endpoint");

        let paths = graph.shortest_paths(0).expect("valid source");
        assert_eq!(graph.edge_count(), 5);
        assert_eq!(graph.edge(expensive), Some((0, 1, 9)));
        assert_eq!(
            paths.distances,
            vec![Some(0), Some(2), Some(2), Some(6), None]
        );
        assert_eq!(paths.predecessors[1], Some((0, cheap)));
        assert_eq!(paths.predecessors[2], Some((1, zero)));
        assert_eq!(paths.predecessors[4], None);
    }

    #[test]
    fn rejects_invalid_edges_and_sources() {
        let mut graph = WeightedGraph::new(2);
        assert!(matches!(
            graph.add_edge(0, 2, 1),
            Err(WeightedGraphError::VertexOutOfRange { vertex: 2, .. })
        ));
        assert!(matches!(
            graph.shortest_paths(2),
            Err(WeightedGraphError::VertexOutOfRange { vertex: 2, .. })
        ));
    }

    #[test]
    fn zero_weight_edges_still_produce_a_predecessor_tree() {
        let mut graph = WeightedGraph::new(3);
        graph.add_edge(0, 1, 0).expect("valid endpoint");
        graph.add_edge(1, 2, 0).expect("valid endpoint");
        graph.add_edge(2, 0, 0).expect("valid endpoint");

        let paths = graph.shortest_paths(0).expect("valid source");
        assert_eq!(paths.distances, vec![Some(0); 3]);
        assert_eq!(paths.predecessors[0], None);
        assert!(paths.predecessors[1].is_some());
        assert!(paths.predecessors[2].is_some());
    }

    #[test]
    fn matches_floyd_warshall_on_disconnected_multigraphs() {
        let n = 9;
        let mut graph = WeightedGraph::new(n);
        for u in 0..n {
            for v in u..n {
                if (u * 7 + v * 3) % 5 == 0 {
                    graph
                        .add_edge(u, v, ((u * 11 + v * 13) % 17) as u64)
                        .expect("generated endpoints are valid");
                    if (u + v) % 3 == 0 {
                        graph
                            .add_edge(u, v, 0)
                            .expect("generated endpoints are valid");
                    }
                }
            }
        }

        let mut reference = vec![vec![None; n]; n];
        for (v, row) in reference.iter_mut().enumerate() {
            row[v] = Some(0_u128);
        }
        for edge in 0..graph.edge_count() {
            let (u, v, weight) = graph.edge(edge).expect("edge id is valid");
            let weight = u128::from(weight);
            for (from, to) in [(u, v), (v, u)] {
                if reference[from][to].is_none_or(|known| weight < known) {
                    reference[from][to] = Some(weight);
                }
            }
        }
        for k in 0..n {
            for i in 0..n {
                for j in 0..n {
                    if let (Some(left), Some(right)) = (reference[i][k], reference[k][j]) {
                        let through = left + right;
                        if reference[i][j].is_none_or(|known| through < known) {
                            reference[i][j] = Some(through);
                        }
                    }
                }
            }
        }

        for (source, expected) in reference.iter().enumerate() {
            let paths = graph.shortest_paths(source).expect("valid source");
            assert_eq!(&paths.distances, expected);
        }
    }

    #[test]
    fn accumulates_paths_larger_than_a_physical_edge_weight() {
        let mut graph = WeightedGraph::new(3);
        graph.add_edge(0, 1, u64::MAX).expect("valid endpoint");
        graph.add_edge(1, 2, u64::MAX).expect("valid endpoint");

        let paths = graph.shortest_paths(0).expect("u128 path sum is valid");
        assert_eq!(paths.distances[2], Some(2 * u128::from(u64::MAX)));
    }

    #[test]
    fn retains_self_loops_without_corrupting_distances() {
        let mut graph = WeightedGraph::new(2);
        graph.add_edge(0, 0, 0).expect("valid endpoint");
        graph.add_edge(0, 0, 1).expect("valid endpoint");
        graph.add_edge(0, 1, 7).expect("valid endpoint");

        assert_eq!(
            graph.shortest_paths(0).expect("valid source").distances,
            vec![Some(0), Some(7)]
        );
    }
}
