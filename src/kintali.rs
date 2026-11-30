use std::fmt;

use crate::kintali_partition::{PartitionError, partition};
use crate::kintali_quotient::{PairProjection, QuotientError, QuotientIndex, build_quotient_index};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EstimatorError {
    Quotient(QuotientError),
    Partition(PartitionError),
    ArithmeticOverflow,
    InvariantViolation,
}

impl fmt::Display for EstimatorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Quotient(error) => write!(f, "quotient construction failed: {error}"),
            Self::Partition(error) => write!(f, "partition construction failed: {error}"),
            Self::ArithmeticOverflow => f.write_str("estimator arithmetic overflow"),
            Self::InvariantViolation => f.write_str("estimator invariant violated"),
        }
    }
}

impl std::error::Error for EstimatorError {}

#[cfg(test)]
#[derive(Debug)]
pub(crate) struct Estimates {
    pub(crate) table: Vec<u128>,
    pub(crate) query_indices: Vec<Option<usize>>,
}

#[derive(Debug)]
struct TreeNode {
    parent: Option<usize>,
    table_index: Option<usize>,
}

struct QueryTree {
    leaves: Vec<usize>,
    euler: Vec<usize>,
    depth: Vec<usize>,
    first: Vec<usize>,
    logs: Vec<usize>,
    sparse: Vec<Vec<usize>>,
    table_index: Vec<Option<usize>>,
}

impl QueryTree {
    fn new(nodes: &[TreeNode], leaves: Vec<usize>, vertex_count: usize) -> Self {
        let mut children = vec![Vec::new(); nodes.len()];
        let mut root = 0;
        for (node, entry) in nodes.iter().enumerate().skip(1) {
            if let Some(parent) = entry.parent {
                children[parent].push(node);
            } else {
                root = node;
            }
        }

        let mut euler = Vec::with_capacity(nodes.len() * 2 - 1);
        let mut depth = Vec::with_capacity(nodes.len() * 2 - 1);
        let mut first = vec![usize::MAX; nodes.len()];
        fn visit(
            node: usize,
            level: usize,
            children: &[Vec<usize>],
            euler: &mut Vec<usize>,
            depth: &mut Vec<usize>,
            first: &mut [usize],
        ) {
            first[node] = euler.len();
            euler.push(node);
            depth.push(level);
            for &child in &children[node] {
                visit(child, level + 1, children, euler, depth, first);
                euler.push(node);
                depth.push(level);
            }
        }
        visit(root, 0, &children, &mut euler, &mut depth, &mut first);

        let mut logs = vec![0; euler.len() + 1];
        for length in 2..logs.len() {
            logs[length] = logs[length / 2] + 1;
        }
        let mut sparse = vec![euler.iter().enumerate().map(|(i, _)| i).collect::<Vec<_>>()];
        let mut width = 2;
        while width <= euler.len() {
            let half = width / 2;
            let previous = sparse.last().expect("sparse table has a base level");
            let mut level = Vec::with_capacity(euler.len() - width + 1);
            for start in 0..=euler.len() - width {
                let left = previous[start];
                let right = previous[start + half];
                level.push(if depth[left] <= depth[right] {
                    left
                } else {
                    right
                });
            }
            sparse.push(level);
            width *= 2;
        }

        let mut leaf_by_vertex = vec![0; vertex_count];
        for (vertex, &leaf) in leaves.iter().enumerate() {
            leaf_by_vertex[vertex] = leaf;
        }
        Self {
            leaves: leaf_by_vertex,
            euler,
            depth,
            first,
            logs,
            sparse,
            table_index: nodes.iter().map(|node| node.table_index).collect(),
        }
    }

    fn lowest_common_ancestor(&self, left: usize, right: usize) -> Option<usize> {
        let mut start = self.first[self.leaves[left]];
        let mut end = self.first[self.leaves[right]];
        if start > end {
            std::mem::swap(&mut start, &mut end);
        }
        let length = end - start + 1;
        let level = self.logs[length];
        let width = 1 << level;
        let a = self.sparse[level][start];
        let b = self.sparse[level][end + 1 - width];
        let euler_index = if self.depth[a] <= self.depth[b] { a } else { b };
        self.table_index[self.euler[euler_index]]
    }
}

fn ceil_log2(value: u128) -> u32 {
    debug_assert!(value > 0);
    u128::BITS - (value - 1).leading_zeros()
}

fn next_power_of_two(value: usize) -> Option<usize> {
    value.checked_next_power_of_two()
}

struct BandTrees {
    assigned: Vec<Option<usize>>,
    trees: Vec<QueryTree>,
}

/// Reusable static distance estimator for a fixed support graph.
///
/// Quotient bands and padded-partition trees are cached across queries as long as
/// the support graph is unchanged.
pub(crate) struct StaticEstimator {
    quotients: QuotientIndex,
    radii_count: usize,
    sigma_squared: u128,
    table: Vec<u128>,
    band_trees: Vec<Option<BandTrees>>,
}

impl StaticEstimator {
    pub(crate) fn new(
        vertex_count: usize,
        edges: &[(usize, usize, u128)],
    ) -> Result<Self, EstimatorError> {
        let four_p = vertex_count
            .max(1)
            .checked_mul(4)
            .ok_or(EstimatorError::ArithmeticOverflow)?;
        let sigma = next_power_of_two(four_p).ok_or(EstimatorError::ArithmeticOverflow)?;
        let sigma_log = sigma.trailing_zeros() as usize;
        let radii_count = sigma_log
            .checked_mul(2)
            .and_then(|value| value.checked_add(1))
            .ok_or(EstimatorError::ArithmeticOverflow)?;
        let sigma_squared = (sigma as u128)
            .checked_mul(sigma as u128)
            .ok_or(EstimatorError::ArithmeticOverflow)?;

        let quotients =
            build_quotient_index(vertex_count, edges).map_err(EstimatorError::Quotient)?;
        let band_count = quotients.bands.len();
        Ok(Self {
            quotients,
            radii_count,
            sigma_squared,
            table: vec![0],
            band_trees: (0..band_count).map(|_| None).collect(),
        })
    }

    fn ensure_band(&mut self, band_index: usize) -> Result<&BandTrees, EstimatorError> {
        if self.band_trees[band_index].is_none() {
            let band = &self.quotients.bands[band_index];
            let edge_list: Vec<_> = band
                .edges
                .iter()
                .map(|edge| (edge.u, edge.v, edge.weight))
                .collect();
            let vertex_count = band.vertices;
            let doubled_edge_count = (edge_list.len() as u128)
                .checked_mul(2)
                .ok_or(EstimatorError::ArithmeticOverflow)?;
            let mass_bound = (vertex_count as u128)
                .checked_add(doubled_edge_count)
                .and_then(|value| value.checked_mul(3))
                .and_then(|value| value.checked_add(2))
                .ok_or(EstimatorError::ArithmeticOverflow)?;
            let ell = ceil_log2(mass_bound);
            let j = self.radii_count;
            let diameter = 4u128
                .checked_add(
                    48u128
                        .checked_mul(j as u128)
                        .and_then(|value| value.checked_mul(ell as u128))
                        .ok_or(EstimatorError::ArithmeticOverflow)?,
                )
                .ok_or(EstimatorError::ArithmeticOverflow)?;

            let mut radii = Vec::with_capacity(self.radii_count);
            let mut radius = band.anchor;
            for _ in 0..self.radii_count {
                radii.push(radius);
                radius = radius
                    .checked_mul(2)
                    .ok_or(EstimatorError::ArithmeticOverflow)?;
            }
            if radii.last().copied()
                != Some(
                    band.anchor
                        .checked_mul(self.sigma_squared)
                        .ok_or(EstimatorError::ArithmeticOverflow)?,
                )
            {
                return Err(EstimatorError::InvariantViolation);
            }

            let mut remaining: Vec<usize> = (0..vertex_count).collect();
            let mut assigned = vec![None; vertex_count];
            let mut trees = Vec::new();
            while !remaining.is_empty() {
                let mut nodes = vec![TreeNode {
                    parent: None,
                    table_index: None,
                }];
                let mut current_node = vec![0; vertex_count];
                let mut marked = vec![false; vertex_count];
                let mut partitions = Vec::with_capacity(self.radii_count);
                for &r in &radii {
                    let part = partition(vertex_count, &edge_list, &remaining, j, r)
                        .map_err(EstimatorError::Partition)?;
                    for &vertex in &part.marked {
                        let Some(is_marked) = marked.get_mut(vertex) else {
                            return Err(EstimatorError::InvariantViolation);
                        };
                        *is_marked = true;
                    }
                    partitions.push(part);
                }

                for (&r, part) in radii.iter().rev().zip(partitions.iter().rev()) {
                    let mut order: Vec<_> = (0..vertex_count)
                        .map(|vertex| (current_node[vertex], part.part_ids[vertex], vertex))
                        .collect();
                    order.sort_unstable();
                    let table_value = diameter
                        .checked_mul(r)
                        .and_then(|value| value.checked_add(band.anchor))
                        .ok_or(EstimatorError::ArithmeticOverflow)?;
                    let table_index = self.table.len();
                    self.table.push(table_value);
                    let mut previous_key = None;
                    let mut group_node = 0;
                    for (parent, part_id, vertex) in order {
                        let key = (parent, part_id);
                        if previous_key != Some(key) {
                            group_node = nodes.len();
                            nodes.push(TreeNode {
                                parent: Some(parent),
                                table_index: Some(table_index),
                            });
                            previous_key = Some(key);
                        }
                        current_node[vertex] = group_node;
                    }
                }

                let mut leaves = Vec::with_capacity(vertex_count);
                for &parent in &current_node {
                    let leaf = nodes.len();
                    nodes.push(TreeNode {
                        parent: Some(parent),
                        table_index: None,
                    });
                    leaves.push(leaf);
                }
                let tree = QueryTree::new(&nodes, leaves, vertex_count);
                let tree_id = trees.len();
                let mut next_remaining = Vec::new();
                for vertex in remaining.iter().copied() {
                    if marked[vertex] {
                        next_remaining.push(vertex);
                    } else {
                        assigned[vertex] = Some(tree_id);
                    }
                }
                if next_remaining.len() == remaining.len() {
                    return Err(EstimatorError::InvariantViolation);
                }
                trees.push(tree);
                remaining = next_remaining;
            }
            self.band_trees[band_index] = Some(BandTrees { assigned, trees });
        }
        Ok(self.band_trees[band_index]
            .as_ref()
            .expect("band trees were just initialized"))
    }

    pub(crate) fn query_values(
        &mut self,
        pairs: &[(usize, usize)],
    ) -> Result<Vec<Option<u128>>, EstimatorError> {
        let mut results = Vec::with_capacity(pairs.len());
        for (query, &(x, y)) in pairs.iter().enumerate() {
            let projection = self
                .quotients
                .project(x, y, query)
                .map_err(EstimatorError::Quotient)?;
            let value = match projection {
                PairProjection::Identity => Some(self.table[0]),
                PairProjection::Disconnected => None,
                PairProjection::Projected { band, u, v } => {
                    let band_trees = self.ensure_band(band)?;
                    let tree_id = band_trees
                        .assigned
                        .get(u)
                        .and_then(|tree| *tree)
                        .ok_or(EstimatorError::InvariantViolation)?;
                    let tree = band_trees
                        .trees
                        .get(tree_id)
                        .ok_or(EstimatorError::InvariantViolation)?;
                    let table_index = tree
                        .lowest_common_ancestor(u, v)
                        .ok_or(EstimatorError::InvariantViolation)?;
                    Some(self.table[table_index])
                }
            };
            results.push(value);
        }
        Ok(results)
    }

    #[cfg(test)]
    pub(crate) fn query(&mut self, pairs: &[(usize, usize)]) -> Result<Estimates, EstimatorError> {
        let mut query_indices = Vec::with_capacity(pairs.len());
        for (query, &(x, y)) in pairs.iter().enumerate() {
            let projection = self
                .quotients
                .project(x, y, query)
                .map_err(EstimatorError::Quotient)?;
            let index = match projection {
                PairProjection::Identity => Some(0),
                PairProjection::Disconnected => None,
                PairProjection::Projected { band, u, v } => {
                    let band_trees = self.ensure_band(band)?;
                    let tree_id = band_trees
                        .assigned
                        .get(u)
                        .and_then(|tree| *tree)
                        .ok_or(EstimatorError::InvariantViolation)?;
                    let tree = band_trees
                        .trees
                        .get(tree_id)
                        .ok_or(EstimatorError::InvariantViolation)?;
                    Some(
                        tree.lowest_common_ancestor(u, v)
                            .ok_or(EstimatorError::InvariantViolation)?,
                    )
                }
            };
            query_indices.push(index);
        }
        Ok(Estimates {
            table: self.table.clone(),
            query_indices,
        })
    }
}

#[cfg(test)]
pub(crate) fn estimate_distances(
    vertex_count: usize,
    edges: &[(usize, usize, u128)],
    pairs: &[(usize, usize)],
) -> Result<Estimates, EstimatorError> {
    StaticEstimator::new(vertex_count, edges)?.query(pairs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_connected_pairs_and_preserves_disconnection() {
        let edges = [(0, 1, 2), (1, 2, 3), (2, 3, 5), (0, 3, 20), (0, 1, 4)];
        let pairs = [(0, 3), (1, 2), (0, 2), (3, 3), (0, 4)];
        let result = estimate_distances(5, &edges, &pairs).expect("valid support graph");
        let repeated = estimate_distances(5, &edges, &pairs).expect("deterministic estimator");
        assert_eq!(result.table, repeated.table);
        assert_eq!(result.query_indices, repeated.query_indices);

        let mut distances = vec![vec![u128::MAX; 5]; 5];
        for (vertex, row) in distances.iter_mut().enumerate() {
            row[vertex] = 0;
        }
        for &(u, v, weight) in &edges {
            distances[u][v] = distances[u][v].min(weight);
            distances[v][u] = distances[v][u].min(weight);
        }
        for k in 0..5 {
            for i in 0..5 {
                for j in 0..5 {
                    if distances[i][k] != u128::MAX && distances[k][j] != u128::MAX {
                        distances[i][j] = distances[i][j].min(distances[i][k] + distances[k][j]);
                    }
                }
            }
        }

        let mass = 3 * (5 + 2 * edges.len()) + 2;
        let ell = usize::BITS - (mass - 1).leading_zeros();
        let stretch = 2048_u128 * (ell as u128 + 1).pow(2);
        for (query, &(u, v)) in pairs.iter().enumerate() {
            match result.query_indices[query] {
                None => assert_eq!(distances[u][v], u128::MAX),
                Some(index) => {
                    let estimate = result.table[index];
                    assert_ne!(distances[u][v], u128::MAX);
                    assert!(estimate >= distances[u][v]);
                    assert!(estimate <= distances[u][v] * stretch);
                }
            }
        }
    }
}
