//! Owner decomposition of a minimum spanning tree.

use std::fmt;

use crate::deterministic_routes::{RouteCertificates, RouteError, certify_routes};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OwnerError {
    InvalidBound,
    InvalidTree,
    DisconnectedGraph,
    ArithmeticOverflow,
    Route(RouteError),
}

impl fmt::Display for OwnerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBound => write!(f, "owner bound must be positive"),
            Self::InvalidTree => write!(f, "input edges must form a spanning tree"),
            Self::DisconnectedGraph => write!(f, "source graph must be connected"),
            Self::ArithmeticOverflow => write!(f, "owner radius exceeds u128"),
            Self::Route(error) => write!(f, "route certification failed: {error}"),
        }
    }
}

impl std::error::Error for OwnerError {}

impl From<RouteError> for OwnerError {
    fn from(error: RouteError) -> Self {
        Self::Route(error)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Corridor {
    pub(crate) owner_u: usize,
    pub(crate) owner_v: usize,
    pub(crate) cut_edge: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OwnerDecomposition {
    /// Pivot vertex IDs, in ascending order.
    pub(crate) pivots: Vec<usize>,
    /// Pivot owner of each tree vertex.
    pub(crate) owner: Vec<usize>,
    /// Tree distance from each vertex to its owner.
    pub(crate) radius: Vec<u128>,
    /// Largest edge on each vertex-to-owner path.
    pub(crate) max_edge: Vec<u64>,
    /// Maximum-edge cuts, one for each corridor in the pivot tree.
    pub(crate) corridors: Vec<Corridor>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OwnerRequest {
    pub(crate) owner_u: usize,
    pub(crate) owner_v: usize,
    pub(crate) original_edge: usize,
    pub(crate) projected_weight: u128,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OwnerGraph {
    pub(crate) tree_edges: Vec<crate::kintali_preprocess::MappedEdge>,
    pub(crate) decomposition: OwnerDecomposition,
    pub(crate) requests: Vec<OwnerRequest>,
    pub(crate) route_certificates: RouteCertificates,
}

/// Builds the owner tree and projects every inter-owner physical edge into a request.
pub(crate) fn build_owner_graph(
    graph: &crate::kintali_preprocess::SourceGraph,
    bound: usize,
) -> Result<OwnerGraph, OwnerError> {
    let vertex_count = graph
        .original_to_vertex
        .iter()
        .flatten()
        .copied()
        .max()
        .map_or(0, |vertex| vertex + 1);
    let mut edge_order: Vec<_> = (0..graph.edges.len()).collect();
    edge_order.sort_by_key(|&i| (graph.edges[i].weight, graph.edges[i].original_edge));
    let mut dsu = Dsu::new(vertex_count);
    let mut tree_edges = Vec::with_capacity(vertex_count.saturating_sub(1));
    for edge_index in edge_order {
        let edge = graph.edges[edge_index];
        if dsu.union(edge.u, edge.v) {
            tree_edges.push(edge);
        }
    }
    if vertex_count > 0 && tree_edges.len() != vertex_count - 1 {
        return Err(OwnerError::DisconnectedGraph);
    }
    let tree: Vec<_> = tree_edges
        .iter()
        .map(|edge| (edge.u, edge.v, edge.weight))
        .collect();
    let decomposition = decompose(vertex_count, &tree, bound)?;
    let mut requests = Vec::new();
    for edge in &graph.edges {
        let owner_u = decomposition.owner[edge.u];
        let owner_v = decomposition.owner[edge.v];
        if owner_u != owner_v {
            let projected_weight = decomposition.radius[edge.u]
                .checked_add(u128::from(edge.weight))
                .and_then(|weight| weight.checked_add(decomposition.radius[edge.v]))
                .ok_or(OwnerError::ArithmeticOverflow)?;
            requests.push(OwnerRequest {
                owner_u,
                owner_v,
                original_edge: edge.original_edge,
                projected_weight,
            });
        }
    }
    let route_requests: Vec<_> = requests
        .iter()
        .map(|request| (request.owner_u, request.owner_v, request.projected_weight))
        .collect();
    let route_certificates = certify_routes(vertex_count, &route_requests)?;
    Ok(OwnerGraph {
        tree_edges,
        decomposition,
        requests,
        route_certificates,
    })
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

/// Builds owner cells with fewer than `bound` vertices in each pivot-removed component.
pub(crate) fn decompose(
    vertex_count: usize,
    edges: &[(usize, usize, u64)],
    bound: usize,
) -> Result<OwnerDecomposition, OwnerError> {
    if bound == 0 {
        return Err(OwnerError::InvalidBound);
    }
    if (vertex_count == 0 && !edges.is_empty()) || edges.len() != vertex_count.saturating_sub(1) {
        return Err(OwnerError::InvalidTree);
    }
    if vertex_count == 0 {
        return Ok(OwnerDecomposition {
            pivots: Vec::new(),
            owner: Vec::new(),
            radius: Vec::new(),
            max_edge: Vec::new(),
            corridors: Vec::new(),
        });
    }

    let mut adjacency = vec![Vec::new(); vertex_count];
    let mut dsu = Dsu::new(vertex_count);
    for (edge_id, &(u, v, _)) in edges.iter().enumerate() {
        if u >= vertex_count || v >= vertex_count || u == v || !dsu.union(u, v) {
            return Err(OwnerError::InvalidTree);
        }
        adjacency[u].push((v, edge_id));
        adjacency[v].push((u, edge_id));
    }

    let mut parent = vec![usize::MAX; vertex_count];
    let mut order = Vec::with_capacity(vertex_count);
    parent[0] = 0;
    let mut stack = vec![0];
    while let Some(vertex) = stack.pop() {
        order.push(vertex);
        for &(next, _) in &adjacency[vertex] {
            if next != parent[vertex] {
                parent[next] = vertex;
                stack.push(next);
            }
        }
    }
    if order.len() != vertex_count {
        return Err(OwnerError::InvalidTree);
    }

    let mut residual = vec![1usize; vertex_count];
    let mut pivots = vec![false; vertex_count];
    for &vertex in order.iter().rev() {
        if residual[vertex] >= bound {
            pivots[vertex] = true;
            residual[vertex] = 0;
        }
        if vertex != 0 {
            let p = parent[vertex];
            residual[p] = residual[p]
                .checked_add(residual[vertex])
                .ok_or(OwnerError::ArithmeticOverflow)?;
        }
    }
    if !pivots.iter().any(|&pivot| pivot) {
        pivots[0] = true;
    }

    let pivot_count = pivots.iter().filter(|&&pivot| pivot).count();
    let mut pivot_subtree_count = pivots
        .iter()
        .map(|&pivot| usize::from(pivot))
        .collect::<Vec<_>>();
    for &vertex in order.iter().rev() {
        if vertex != 0 {
            pivot_subtree_count[parent[vertex]] += pivot_subtree_count[vertex];
        }
    }
    let mut in_pivot_subtree = vec![false; vertex_count];
    for vertex in 0..vertex_count {
        let pivot_child_branches = adjacency[vertex]
            .iter()
            .filter(|&&(next, _)| parent[next] == vertex && pivot_subtree_count[next] > 0)
            .count();
        in_pivot_subtree[vertex] = pivots[vertex]
            || (pivot_subtree_count[vertex] > 0 && pivot_subtree_count[vertex] < pivot_count)
            || pivot_child_branches >= 2;
    }
    for vertex in 0..vertex_count {
        if !in_pivot_subtree[vertex] || pivots[vertex] {
            continue;
        }
        let degree = adjacency[vertex]
            .iter()
            .filter(|&&(next, _)| in_pivot_subtree[next])
            .count();
        if degree >= 3 {
            pivots[vertex] = true;
        }
    }
    let pivots: Vec<_> = pivots
        .iter()
        .enumerate()
        .filter_map(|(vertex, &is_pivot)| is_pivot.then_some(vertex))
        .collect();
    let pivot_count = pivots.len();
    let mut is_pivot = vec![false; vertex_count];
    for &pivot in &pivots {
        is_pivot[pivot] = true;
    }

    let mut cut_edges = vec![false; edges.len()];
    let mut corridors = Vec::new();
    let mut seen_edges = vec![false; edges.len()];
    if pivot_count > 1 {
        for &start in &pivots {
            for &(next, first_edge) in &adjacency[start] {
                if !in_pivot_subtree[next] || seen_edges[first_edge] {
                    continue;
                }
                let (mut previous, mut current, mut edge_id) = (start, next, first_edge);
                let mut max_edge = first_edge;
                seen_edges[edge_id] = true;
                while !is_pivot[current] {
                    for &(candidate, candidate_edge) in &adjacency[current] {
                        if candidate != previous && in_pivot_subtree[candidate] {
                            previous = current;
                            current = candidate;
                            edge_id = candidate_edge;
                            break;
                        }
                    }
                    seen_edges[edge_id] = true;
                    if edges[edge_id].2 > edges[max_edge].2
                        || (edges[edge_id].2 == edges[max_edge].2 && edge_id < max_edge)
                    {
                        max_edge = edge_id;
                    }
                }
                cut_edges[max_edge] = true;
                corridors.push(Corridor {
                    owner_u: start,
                    owner_v: current,
                    cut_edge: max_edge,
                });
            }
        }
    }
    corridors.sort_by_key(|corridor| (corridor.owner_u, corridor.owner_v, corridor.cut_edge));

    let mut owner = vec![usize::MAX; vertex_count];
    let mut radius = vec![0u128; vertex_count];
    let mut max_edge = vec![0u64; vertex_count];
    for &pivot in &pivots {
        let mut walk = vec![(pivot, pivot, usize::MAX, 0u128, 0u64)];
        while let Some((vertex, from, _, distance, largest)) = walk.pop() {
            if owner[vertex] != usize::MAX {
                return Err(OwnerError::InvalidTree);
            }
            owner[vertex] = pivot;
            radius[vertex] = distance;
            max_edge[vertex] = largest;
            for &(next, edge_id) in &adjacency[vertex] {
                if next == from || cut_edges[edge_id] {
                    continue;
                }
                walk.push((
                    next,
                    vertex,
                    edge_id,
                    distance
                        .checked_add(u128::from(edges[edge_id].2))
                        .ok_or(OwnerError::ArithmeticOverflow)?,
                    largest.max(edges[edge_id].2),
                ));
            }
        }
    }
    if owner.contains(&usize::MAX) {
        return Err(OwnerError::InvalidTree);
    }
    Ok(OwnerDecomposition {
        pivots,
        owner,
        radius,
        max_edge,
        corridors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_pivot_removed_components_are_small(
        vertex_count: usize,
        edges: &[(usize, usize, u64)],
        result: &OwnerDecomposition,
        bound: usize,
    ) {
        let mut adjacency = vec![Vec::new(); vertex_count];
        for &(u, v, _) in edges {
            adjacency[u].push(v);
            adjacency[v].push(u);
        }
        let mut is_pivot = vec![false; vertex_count];
        for &pivot in &result.pivots {
            is_pivot[pivot] = true;
        }
        let mut seen = is_pivot.clone();
        for start in 0..vertex_count {
            if seen[start] {
                continue;
            }
            let mut size = 0;
            let mut stack = vec![start];
            seen[start] = true;
            while let Some(vertex) = stack.pop() {
                size += 1;
                for &next in &adjacency[vertex] {
                    if !seen[next] && !is_pivot[next] {
                        seen[next] = true;
                        stack.push(next);
                    }
                }
            }
            assert!(size < bound, "component size {size}, result {result:?}");
        }
    }

    #[test]
    fn covers_a_path_with_small_pivot_removed_components() {
        let edges: Vec<_> = (0..10).map(|vertex| (vertex, vertex + 1, 1)).collect();
        let result = decompose(11, &edges, 3).unwrap();
        assert!(result.pivots.len() <= 11 / 3 + 1);
        assert_pivot_removed_components_are_small(11, &edges, &result, 3);
        assert_eq!(result.corridors.len(), result.pivots.len() - 1);
    }

    #[test]
    fn handles_a_star_and_rejects_non_trees() {
        let edges: Vec<_> = (1..8).map(|leaf| (0, leaf, leaf as u64)).collect();
        let result = decompose(8, &edges, 4).unwrap();
        assert_eq!(result.owner, vec![0; 8]);
        assert_eq!(result.pivots, vec![0]);
        assert_pivot_removed_components_are_small(8, &edges, &result, 4);
        assert_eq!(
            decompose(3, &[(0, 1, 1), (0, 1, 2)], 2),
            Err(OwnerError::InvalidTree)
        );
    }

    #[test]
    fn adds_branch_vertices_to_the_pivot_tree() {
        let edges = [
            (0, 1, 1),
            (1, 2, 1),
            (2, 3, 1),
            (3, 4, 1),
            (0, 5, 1),
            (5, 6, 1),
            (6, 7, 1),
            (7, 8, 1),
            (0, 9, 1),
            (9, 10, 1),
            (10, 11, 1),
            (11, 12, 1),
        ];
        let result = decompose(13, &edges, 2).unwrap();
        assert!(result.pivots.contains(&0));
        assert_pivot_removed_components_are_small(13, &edges, &result, 2);
        assert_eq!(result.corridors.len(), result.pivots.len() - 1);
    }

    #[test]
    fn projects_interowner_edges_from_the_deterministic_mst() {
        let graph =
            crate::kintali_preprocess::preprocess(3, &[(0, 1, 2), (1, 2, 3), (0, 2, 10)], 0)
                .unwrap();
        let owners = build_owner_graph(&graph, 1).unwrap();
        assert_eq!(
            owners
                .tree_edges
                .iter()
                .map(|edge| edge.original_edge)
                .collect::<Vec<_>>(),
            vec![0, 1]
        );
        assert!(
            owners
                .requests
                .iter()
                .any(|request| { request.original_edge == 0 && request.projected_weight == 2 })
        );
        assert!(
            owners
                .requests
                .iter()
                .any(|request| { request.original_edge == 2 && request.projected_weight == 10 })
        );
        assert_eq!(
            owners.route_certificates.request_indices.len(),
            owners.requests.len()
        );
    }

    #[test]
    fn certifies_parallel_edges_after_zero_contraction_and_source_restriction() {
        let graph = crate::kintali_preprocess::preprocess(4, &[(0, 1, 0), (1, 2, 5), (1, 2, 7)], 0)
            .unwrap();
        let owners = build_owner_graph(&graph, 1).unwrap();

        assert_eq!(graph.edges.len(), 2);
        assert_eq!(owners.requests.len(), 2);
        assert_eq!(owners.route_certificates.request_indices.len(), 2);
        assert!(
            owners
                .requests
                .iter()
                .any(|request| request.original_edge == 1 && request.projected_weight == 5)
        );
        assert!(
            owners
                .requests
                .iter()
                .any(|request| request.original_edge == 2 && request.projected_weight == 7)
        );
    }

    #[test]
    fn zero_contracted_singleton_has_no_route_requests() {
        let graph = crate::kintali_preprocess::preprocess(3, &[(0, 1, 0), (1, 2, 0)], 0).unwrap();
        let owners = build_owner_graph(&graph, 1).unwrap();

        assert!(graph.edges.is_empty());
        assert!(owners.requests.is_empty());
        assert!(owners.route_certificates.request_indices.is_empty());
        assert!(owners.route_certificates.support_edges.is_empty());
    }
}
