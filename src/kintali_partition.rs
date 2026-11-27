use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fmt;

const SHELL_FACTOR: u128 = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Partition {
    pub(crate) part_ids: Vec<usize>,
    pub(crate) marked: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PartitionError {
    EmptyDesignatedSet,
    InvalidParameter,
    VertexOutOfRange { vertex: usize, vertex_count: usize },
    DuplicateDesignatedVertex { vertex: usize },
    NonPositiveEdge { edge: usize },
    ArithmeticOverflow,
}

impl fmt::Display for PartitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyDesignatedSet => write!(f, "designated set is empty"),
            Self::InvalidParameter => write!(f, "J and radius must be positive"),
            Self::VertexOutOfRange {
                vertex,
                vertex_count,
            } => {
                write!(
                    f,
                    "vertex {vertex} is outside graph with {vertex_count} vertices"
                )
            }
            Self::DuplicateDesignatedVertex { vertex } => {
                write!(f, "designated vertex {vertex} occurs more than once")
            }
            Self::NonPositiveEdge { edge } => write!(f, "edge {edge} has zero weight"),
            Self::ArithmeticOverflow => write!(f, "partition arithmetic overflow"),
        }
    }
}

impl std::error::Error for PartitionError {}

/// Deterministically partitions a positive-weight graph using Kintali's padded-ball rule.
///
/// Edges are `(u, v, weight)` triples; `designated` must be a nonempty set of distinct
/// in-range vertices, and `j` and `radius` must be positive. Marked vertices are sorted.
pub(crate) fn partition(
    vertex_count: usize,
    edges: &[(usize, usize, u128)],
    designated: &[usize],
    j: usize,
    radius: u128,
) -> Result<Partition, PartitionError> {
    let n = vertex_count;
    if designated.is_empty() {
        return Err(PartitionError::EmptyDesignatedSet);
    }
    if j == 0 || radius == 0 {
        return Err(PartitionError::InvalidParameter);
    }

    let mut is_designated = vec![false; n];
    for &vertex in designated {
        if vertex >= n {
            return Err(PartitionError::VertexOutOfRange {
                vertex,
                vertex_count: n,
            });
        }
        if std::mem::replace(&mut is_designated[vertex], true) {
            return Err(PartitionError::DuplicateDesignatedVertex { vertex });
        }
    }

    let edge_count = edges.len();
    let mut adjacency = vec![Vec::<(usize, u128)>::new(); n];
    let mut degrees = vec![0_u128; n];
    for (edge, &(u, v, weight)) in edges.iter().enumerate() {
        for vertex in [u, v] {
            if vertex >= n {
                return Err(PartitionError::VertexOutOfRange {
                    vertex,
                    vertex_count: n,
                });
            }
        }
        if weight == 0 {
            return Err(PartitionError::NonPositiveEdge { edge });
        }
        adjacency[u].push((v, weight));
        adjacency[v].push((u, weight));
        degrees[u] = degrees[u]
            .checked_add(1)
            .ok_or(PartitionError::ArithmeticOverflow)?;
        degrees[v] = degrees[v]
            .checked_add(1)
            .ok_or(PartitionError::ArithmeticOverflow)?;
    }

    let doubled_edges = u128::try_from(edge_count)
        .map_err(|_| PartitionError::ArithmeticOverflow)?
        .checked_mul(2)
        .ok_or(PartitionError::ArithmeticOverflow)?;
    let base_mass = u128::try_from(n)
        .map_err(|_| PartitionError::ArithmeticOverflow)?
        .checked_add(doubled_edges)
        .ok_or(PartitionError::ArithmeticOverflow)?;
    let designated_count =
        u128::try_from(designated.len()).map_err(|_| PartitionError::ArithmeticOverflow)?;
    let mut c = 1_u128;
    while c
        .checked_mul(designated_count)
        .ok_or(PartitionError::ArithmeticOverflow)?
        < base_mass
    {
        c = c.checked_mul(2).ok_or(PartitionError::ArithmeticOverflow)?;
    }

    let mut masses = Vec::with_capacity(n);
    for vertex in 0..n {
        let mass = 1_u128
            .checked_add(degrees[vertex])
            .and_then(|mass| mass.checked_add(if is_designated[vertex] { c } else { 0 }))
            .ok_or(PartitionError::ArithmeticOverflow)?;
        masses.push(mass);
    }
    let scaled_j = SHELL_FACTOR
        .checked_mul(u128::try_from(j).map_err(|_| PartitionError::ArithmeticOverflow)?)
        .ok_or(PartitionError::ArithmeticOverflow)?;

    let mut part_ids = vec![usize::MAX; n];
    let mut marked = vec![false; n];
    let mut active = vec![true; n];
    let mut distance = vec![0_u128; n];
    let mut distance_search = vec![0_usize; n];
    let mut settled_search = vec![0_usize; n];
    let mut search = 0_usize;
    let mut next_center = 0_usize;
    let mut part_id = 0_usize;

    while let Some(center) = (next_center..n).find(|&vertex| active[vertex]) {
        next_center = center + 1;
        search = search
            .checked_add(1)
            .ok_or(PartitionError::ArithmeticOverflow)?;

        let mut heap = BinaryHeap::new();
        let mut settled_order = Vec::new();
        distance[center] = 0;
        distance_search[center] = search;
        heap.push(Reverse((0_u128, center)));
        let mut settled_mass = 0_u128;
        let mut radius_index = 0_u128;

        loop {
            let inner_radius = radius_index
                .checked_mul(radius)
                .ok_or(PartitionError::ArithmeticOverflow)?;
            settle_through(
                inner_radius,
                search,
                &adjacency,
                &active,
                &masses,
                &mut distance,
                &mut distance_search,
                &mut settled_search,
                &mut heap,
                &mut settled_order,
                &mut settled_mass,
            )?;
            let inner_mass = settled_mass;

            let outer_index = radius_index
                .checked_add(2)
                .ok_or(PartitionError::ArithmeticOverflow)?;
            let outer_radius = outer_index
                .checked_mul(radius)
                .ok_or(PartitionError::ArithmeticOverflow)?;
            settle_through(
                outer_radius,
                search,
                &adjacency,
                &active,
                &masses,
                &mut distance,
                &mut distance_search,
                &mut settled_search,
                &mut heap,
                &mut settled_order,
                &mut settled_mass,
            )?;
            let shell_mass = settled_mass
                .checked_sub(inner_mass)
                .ok_or(PartitionError::ArithmeticOverflow)?;
            if scaled_j
                .checked_mul(shell_mass)
                .ok_or(PartitionError::ArithmeticOverflow)?
                <= inner_mass
            {
                let part_radius = radius_index
                    .checked_add(1)
                    .and_then(|index| index.checked_mul(radius))
                    .ok_or(PartitionError::ArithmeticOverflow)?;
                for &vertex in &settled_order {
                    if distance[vertex] <= part_radius {
                        part_ids[vertex] = part_id;
                        active[vertex] = false;
                    } else if is_designated[vertex]
                        && distance[vertex] > inner_radius
                        && distance[vertex] <= outer_radius
                    {
                        marked[vertex] = true;
                    }
                }
                part_id = part_id
                    .checked_add(1)
                    .ok_or(PartitionError::ArithmeticOverflow)?;
                break;
            }
            radius_index = radius_index
                .checked_add(2)
                .ok_or(PartitionError::ArithmeticOverflow)?;
        }
    }

    if part_ids.iter().any(|&id| id == usize::MAX) {
        return Err(PartitionError::ArithmeticOverflow);
    }
    let marked = marked
        .iter()
        .enumerate()
        .filter_map(|(vertex, &is_marked)| is_marked.then_some(vertex))
        .collect();
    Ok(Partition { part_ids, marked })
}

#[allow(clippy::too_many_arguments)]
fn settle_through(
    limit: u128,
    search: usize,
    adjacency: &[Vec<(usize, u128)>],
    active: &[bool],
    masses: &[u128],
    distance: &mut [u128],
    distance_search: &mut [usize],
    settled_search: &mut [usize],
    heap: &mut BinaryHeap<Reverse<(u128, usize)>>,
    settled_order: &mut Vec<usize>,
    settled_mass: &mut u128,
) -> Result<(), PartitionError> {
    while let Some(&Reverse((key, vertex))) = heap.peek() {
        if key > limit {
            break;
        }
        heap.pop();
        if distance_search[vertex] != search
            || distance[vertex] != key
            || settled_search[vertex] == search
        {
            continue;
        }
        settled_search[vertex] = search;
        *settled_mass = settled_mass
            .checked_add(masses[vertex])
            .ok_or(PartitionError::ArithmeticOverflow)?;
        settled_order.push(vertex);

        for &(neighbor, weight) in &adjacency[vertex] {
            if !active[neighbor] || settled_search[neighbor] == search {
                continue;
            }
            let candidate = key
                .checked_add(weight)
                .ok_or(PartitionError::ArithmeticOverflow)?;
            if distance_search[neighbor] != search || candidate < distance[neighbor] {
                distance[neighbor] = candidate;
                distance_search[neighbor] = search;
                heap.push(Reverse((candidate, neighbor)));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verify(
        vertex_count: usize,
        edges: &[(usize, usize, u128)],
        designated: &[usize],
        j: usize,
        radius: u128,
    ) {
        let result =
            partition(vertex_count, edges, designated, j, radius).expect("valid partition input");
        let mut distances = vec![vec![None; vertex_count]; vertex_count];
        for source in 0..vertex_count {
            distances[source][source] = Some(0_u128);
            let mut heap = BinaryHeap::new();
            heap.push(Reverse((0_u128, source)));
            while let Some(Reverse((distance, vertex))) = heap.pop() {
                if distances[source][vertex] != Some(distance) {
                    continue;
                }
                for &(u, v, weight) in edges {
                    let neighbor = if u == vertex {
                        Some(v)
                    } else if v == vertex {
                        Some(u)
                    } else {
                        None
                    };
                    if let Some(neighbor) = neighbor {
                        let Some(candidate) = distance.checked_add(weight) else {
                            continue;
                        };
                        if distances[source][neighbor].is_none_or(|known| candidate < known) {
                            distances[source][neighbor] = Some(candidate);
                            heap.push(Reverse((candidate, neighbor)));
                        }
                    }
                }
            }
        }

        let diameter_limit = (4_u128
            + 48_u128
                * j as u128
                * ((3 * (vertex_count + 2 * edges.len()) + 2) as f64)
                    .log2()
                    .ceil() as u128)
            * radius;
        for u in 0..vertex_count {
            for v in 0..vertex_count {
                if result.part_ids[u] == result.part_ids[v] {
                    if let Some(distance) = distances[u][v] {
                        assert!(distance <= diameter_limit, "part pair ({u}, {v})");
                    }
                }
            }
        }
        for &vertex in designated {
            if !result.marked.contains(&vertex) {
                for other in 0..vertex_count {
                    if distances[vertex][other].is_some_and(|distance| distance <= radius) {
                        assert_eq!(result.part_ids[vertex], result.part_ids[other]);
                    }
                }
            }
        }
        assert!(result.marked.len() as u128 <= designated.len() as u128 / (4 * j as u128));
        assert_eq!(
            result,
            partition(vertex_count, edges, designated, j, radius).expect("deterministic partition")
        );
    }

    #[test]
    fn satisfies_lemma_on_small_weighted_graphs() {
        verify(1, &[], &[0], 1, 1);
        verify(
            5,
            &[(0, 1, 1), (1, 2, 3), (2, 3, 2), (3, 4, 1)],
            &[0, 2, 4],
            1,
            2,
        );
        verify(
            6,
            &[(0, 1, 2), (1, 2, 1), (2, 0, 4), (3, 4, 3), (4, 5, 2)],
            &[0, 1, 3, 5],
            2,
            1,
        );
        verify(
            4,
            &[(0, 1, 1), (0, 1, 3), (1, 2, 2), (2, 3, 4), (3, 3, 1)],
            &[0, 2],
            1,
            3,
        );
        verify(3, &[(0, 1, u128::MAX - 1)], &[0], 1, 1);
    }

    #[test]
    fn rejects_invalid_inputs() {
        assert_eq!(
            partition(2, &[(0, 1, 1)], &[], 1, 1),
            Err(PartitionError::EmptyDesignatedSet)
        );
        assert_eq!(
            partition(2, &[(0, 1, 1)], &[0], 0, 1),
            Err(PartitionError::InvalidParameter)
        );
        assert_eq!(
            partition(2, &[(0, 1, 1)], &[0, 0], 1, 1),
            Err(PartitionError::DuplicateDesignatedVertex { vertex: 0 })
        );
        assert_eq!(
            partition(2, &[(0, 1, 0)], &[0], 1, 1),
            Err(PartitionError::NonPositiveEdge { edge: 0 })
        );
    }
}
