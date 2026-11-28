//! Radial auxiliary metric for owner-coordinate computation.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fmt;

use crate::kintali_owner::OwnerGraph;
use crate::kintali_preprocess::SourceGraph;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AuxiliaryError {
    ArithmeticOverflow,
    DisconnectedAuxiliaryGraph,
    MissingRouteCertificate { original_edge: usize },
    InvalidCoordinateCount { expected: usize, actual: usize },
    MissingOriginalEdge { original_edge: usize },
    InvalidAuxiliaryWeight { original_edge: usize },
}

impl fmt::Display for AuxiliaryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ArithmeticOverflow => f.write_str("auxiliary edge weight overflow"),
            Self::DisconnectedAuxiliaryGraph => f.write_str("auxiliary graph is disconnected"),
            Self::MissingRouteCertificate { original_edge } => {
                write!(f, "missing route certificate for edge {original_edge}")
            }
            Self::InvalidCoordinateCount { expected, actual } => {
                write!(f, "expected {expected} owner coordinates, got {actual}")
            }
            Self::MissingOriginalEdge { original_edge } => {
                write!(f, "missing source edge {original_edge} for radial edge")
            }
            Self::InvalidAuxiliaryWeight { original_edge } => {
                write!(
                    f,
                    "invalid auxiliary weight for source edge {original_edge}"
                )
            }
        }
    }
}

impl std::error::Error for AuxiliaryError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MacroEdge {
    pub(crate) u: usize,
    pub(crate) v: usize,
    pub(crate) weight: u64,
    pub(crate) original_edge: usize,
    pub(crate) dictionary_index: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AuxiliaryEdge {
    pub(crate) u: usize,
    pub(crate) v: usize,
    pub(crate) weight: u128,
    pub(crate) original_edge: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Dyadic {
    pub(crate) origin: u128,
    pub(crate) exponent: i16,
}

fn compare_dyadic_to_integer(value: Dyadic, integer: u128) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    if value.exponent >= 0 {
        let shift = value.exponent as u32;
        if shift >= 128 || value.origin > (u128::MAX >> shift) {
            Ordering::Greater
        } else {
            (value.origin << shift).cmp(&integer)
        }
    } else {
        let shift = (-value.exponent) as u32;
        if shift >= 128 || integer > (u128::MAX >> shift) {
            Ordering::Less
        } else {
            value.origin.cmp(&(integer << shift))
        }
    }
}

fn compare_dyadic(left: Dyadic, right: Dyadic) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    if left.exponent >= right.exponent {
        let shift = (left.exponent - right.exponent) as u32;
        if shift >= 128 || left.origin > (u128::MAX >> shift) {
            Ordering::Greater
        } else {
            (left.origin << shift).cmp(&right.origin)
        }
    } else {
        compare_dyadic(right, left).reverse()
    }
}

fn grid_floor_exponent(origin: u128, value: u128) -> i16 {
    let mut exponent = 0;
    while compare_dyadic_to_integer(
        Dyadic {
            origin,
            exponent: exponent + 1,
        },
        value,
    ) != std::cmp::Ordering::Greater
    {
        exponent += 1;
    }
    exponent
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AuxiliaryGraph {
    /// All pivots are represented by vertex zero.
    pub(crate) vertex_count: usize,
    /// Auxiliary IDs for source-graph vertices; all pivots map to zero.
    pub(crate) vertex_map: Vec<usize>,
    pub(crate) radial_edges: Vec<AuxiliaryEdge>,
    /// MST of radial edges, including the retained owner-forest edges.
    pub(crate) tree_edges: Vec<AuxiliaryEdge>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OwnerTreeProfile {
    pub(crate) parent: Vec<usize>,
    pub(crate) bottleneck: Vec<u128>,
    pub(crate) distance: Vec<u128>,
    pub(crate) tree_piece: Vec<usize>,
    pub(crate) graph_piece: Vec<usize>,
    pub(crate) width: Vec<Dyadic>,
    pub(crate) upper_marker: Vec<Dyadic>,
    pub(crate) atom: Vec<usize>,
}

impl AuxiliaryGraph {
    /// Computes root bottlenecks and path lengths in the auxiliary MST.
    pub(crate) fn tree_profile(&self) -> Result<OwnerTreeProfile, AuxiliaryError> {
        if self.vertex_count == 0 {
            return Ok(OwnerTreeProfile {
                parent: Vec::new(),
                bottleneck: Vec::new(),
                distance: Vec::new(),
                tree_piece: Vec::new(),
                graph_piece: Vec::new(),
                width: Vec::new(),
                upper_marker: Vec::new(),
                atom: Vec::new(),
            });
        }
        let mut adjacency = vec![Vec::new(); self.vertex_count];
        for edge in &self.tree_edges {
            adjacency[edge.u].push((edge.v, edge.weight));
            adjacency[edge.v].push((edge.u, edge.weight));
        }
        let mut bottleneck = vec![0_u128; self.vertex_count];
        let mut distance = vec![0_u128; self.vertex_count];
        let mut parent = vec![usize::MAX; self.vertex_count];
        let mut stack = vec![0];
        parent[0] = 0;
        while let Some(vertex) = stack.pop() {
            for &(next, weight) in &adjacency[vertex] {
                if parent[next] != usize::MAX {
                    continue;
                }
                parent[next] = vertex;
                bottleneck[next] = bottleneck[vertex].max(weight);
                distance[next] = distance[vertex]
                    .checked_add(weight)
                    .ok_or(AuxiliaryError::ArithmeticOverflow)?;
                stack.push(next);
            }
        }
        if parent.contains(&usize::MAX) {
            return Err(AuxiliaryError::DisconnectedAuxiliaryGraph);
        }
        let tree_piece =
            overlapping_pieces(self.vertex_count, &self.tree_edges, &bottleneck, &distance);
        let graph_piece = overlapping_pieces(
            self.vertex_count,
            &self.radial_edges,
            &bottleneck,
            &distance,
        );
        let mut origins = vec![0; self.vertex_count];
        for vertex in 1..self.vertex_count {
            let piece = graph_piece[vertex];
            let radius = bottleneck[vertex];
            if origins[piece] == 0 || radius < origins[piece] {
                origins[piece] = radius;
            }
        }
        let mut width = vec![
            Dyadic {
                origin: 0,
                exponent: 0
            };
            self.vertex_count
        ];
        let mut upper_marker = width.clone();
        for vertex in 1..self.vertex_count {
            let origin = origins[graph_piece[vertex]];
            let floor = grid_floor_exponent(origin, bottleneck[vertex]);
            width[vertex] = Dyadic {
                origin,
                exponent: floor - 5,
            };
            upper_marker[vertex] = Dyadic {
                origin,
                exponent: grid_floor_exponent(origin, distance[vertex]) + 1,
            };
        }
        let atom = auxiliary_atoms(self.vertex_count, &self.radial_edges, &width);
        Ok(OwnerTreeProfile {
            parent,
            bottleneck,
            distance,
            tree_piece,
            graph_piece,
            width,
            upper_marker,
            atom,
        })
    }

    /// Computes exact distances `J_v` from the identified pivot root `0` in the auxiliary graph.
    pub(crate) fn compute_owner_coordinates(&self) -> Result<Vec<u128>, AuxiliaryError> {
        if self.vertex_count == 0 {
            return Ok(Vec::new());
        }
        let mut adjacency = vec![Vec::new(); self.vertex_count];
        for edge in &self.radial_edges {
            adjacency[edge.u].push((edge.v, edge.weight));
            adjacency[edge.v].push((edge.u, edge.weight));
        }
        let mut distance = vec![None; self.vertex_count];
        let mut settled = vec![false; self.vertex_count];
        let mut heap = BinaryHeap::new();
        distance[0] = Some(0);
        heap.push(Reverse((0_u128, 0_usize)));
        while let Some(Reverse((dist, vertex))) = heap.pop() {
            if settled[vertex] || distance[vertex] != Some(dist) {
                continue;
            }
            settled[vertex] = true;
            for &(next, weight) in &adjacency[vertex] {
                if settled[next] {
                    continue;
                }
                let candidate = dist
                    .checked_add(weight)
                    .ok_or(AuxiliaryError::ArithmeticOverflow)?;
                if distance[next].is_none_or(|known| candidate < known) {
                    distance[next] = Some(candidate);
                    heap.push(Reverse((candidate, next)));
                }
            }
        }
        distance
            .into_iter()
            .map(|entry| entry.ok_or(AuxiliaryError::DisconnectedAuxiliaryGraph))
            .collect()
    }

    /// Projects auxiliary owner coordinates back to `SourceGraph` vertices (0 for every pivot).
    pub(crate) fn source_owner_coordinates(
        &self,
        owner_coordinate: &[u128],
    ) -> Result<Vec<u128>, AuxiliaryError> {
        if owner_coordinate.len() != self.vertex_count {
            return Err(AuxiliaryError::InvalidCoordinateCount {
                expected: self.vertex_count,
                actual: owner_coordinate.len(),
            });
        }
        Ok(self
            .vertex_map
            .iter()
            .map(|&aux_vertex| owner_coordinate[aux_vertex])
            .collect())
    }
}

struct Dsu {
    parent: Vec<usize>,
    size: Vec<usize>,
}

impl Dsu {
    fn new(count: usize) -> Self {
        Self {
            parent: (0..count).collect(),
            size: vec![1; count],
        }
    }

    fn find(&mut self, mut vertex: usize) -> usize {
        while self.parent[vertex] != vertex {
            self.parent[vertex] = self.parent[self.parent[vertex]];
            vertex = self.parent[vertex];
        }
        vertex
    }

    fn union(&mut self, u: usize, v: usize) -> bool {
        let (mut u, mut v) = (self.find(u), self.find(v));
        if u == v {
            return false;
        }
        if self.size[u] < self.size[v] {
            std::mem::swap(&mut u, &mut v);
        }
        self.parent[v] = u;
        self.size[u] += self.size[v];
        true
    }
}

fn at_most_sixteen_times(value: u128, other: u128) -> bool {
    match other.checked_mul(16) {
        Some(limit) => value <= limit,
        None => true,
    }
}

fn overlapping_pieces(
    vertex_count: usize,
    edges: &[AuxiliaryEdge],
    bottleneck: &[u128],
    distance: &[u128],
) -> Vec<usize> {
    let mut dsu = Dsu::new(vertex_count);
    for edge in edges {
        if edge.u != 0
            && edge.v != 0
            && at_most_sixteen_times(bottleneck[edge.u], distance[edge.v])
            && at_most_sixteen_times(bottleneck[edge.v], distance[edge.u])
        {
            dsu.union(edge.u, edge.v);
        }
    }

    let mut component = vec![0; vertex_count];
    let mut labels = vec![usize::MAX; vertex_count];
    let mut next_label = 1;
    for (vertex, entry) in component.iter_mut().enumerate().skip(1) {
        let root = dsu.find(vertex);
        if labels[root] == usize::MAX {
            labels[root] = next_label;
            next_label += 1;
        }
        *entry = labels[root];
    }
    component
}

fn auxiliary_atoms(vertex_count: usize, edges: &[AuxiliaryEdge], width: &[Dyadic]) -> Vec<usize> {
    let mut dsu = Dsu::new(vertex_count);
    for edge in edges {
        if edge.u == 0 || edge.v == 0 {
            continue;
        }
        let larger = if compare_dyadic(width[edge.u], width[edge.v]).is_lt() {
            width[edge.v]
        } else {
            width[edge.u]
        };
        if compare_dyadic_to_integer(
            Dyadic {
                exponent: larger.exponent + 1,
                ..larger
            },
            edge.weight,
        )
        .is_gt()
        {
            dsu.union(edge.u, edge.v);
        }
    }

    let mut atom = vec![0; vertex_count];
    let mut labels = vec![usize::MAX; vertex_count];
    let mut next_label = 1;
    for (vertex, entry) in atom.iter_mut().enumerate().skip(1) {
        let root = dsu.find(vertex);
        if labels[root] == usize::MAX {
            labels[root] = next_label;
            next_label += 1;
        }
        *entry = labels[root];
    }
    atom
}

/// Identifies owner pivots, classifies radial edges, and builds the auxiliary MST.
pub(crate) fn build(
    graph: &SourceGraph,
    owners: &OwnerGraph,
) -> Result<AuxiliaryGraph, AuxiliaryError> {
    let vertex_count = owners.decomposition.owner.len();
    let mut vertex_map = vec![0; vertex_count];
    let mut next_id = 1;
    for (vertex, mapped) in vertex_map.iter_mut().enumerate() {
        if owners.decomposition.owner[vertex] != vertex {
            *mapped = next_id;
            next_id += 1;
        }
    }

    let mut request_by_original_edge = vec![
        None;
        graph
            .edges
            .iter()
            .map(|edge| edge.original_edge)
            .max()
            .map_or(0, |id| id + 1)
    ];
    for (request_index, request) in owners.requests.iter().enumerate() {
        request_by_original_edge[request.original_edge] = Some(request_index);
    }

    let mut radial_edges = Vec::with_capacity(graph.edges.len());
    for edge in &graph.edges {
        let owner_u = owners.decomposition.owner[edge.u];
        let owner_v = owners.decomposition.owner[edge.v];
        let detour = if owner_u == owner_v {
            0
        } else {
            let request_index = request_by_original_edge
                .get(edge.original_edge)
                .and_then(|index| *index)
                .ok_or(AuxiliaryError::MissingRouteCertificate {
                    original_edge: edge.original_edge,
                })?;
            let dictionary_index = *owners
                .route_certificates
                .request_indices
                .get(request_index)
                .ok_or(AuxiliaryError::MissingRouteCertificate {
                    original_edge: edge.original_edge,
                })?;
            let name = *owners
                .route_certificates
                .dictionary
                .get(dictionary_index)
                .ok_or(AuxiliaryError::MissingRouteCertificate {
                    original_edge: edge.original_edge,
                })?;
            let Some(factor) = 1_u128.checked_shl(owners.route_certificates.common_factor.exponent)
            else {
                continue;
            };
            let Some(detour) = name.checked_mul(factor) else {
                continue;
            };
            detour
        };
        if detour.saturating_mul(2) > u128::from(edge.weight) {
            continue;
        }
        let weight = u128::from(edge.weight)
            .checked_add(detour)
            .ok_or(AuxiliaryError::ArithmeticOverflow)?;
        let u = vertex_map[edge.u];
        let v = vertex_map[edge.v];
        if u != v {
            radial_edges.push(AuxiliaryEdge {
                u,
                v,
                weight,
                original_edge: Some(edge.original_edge),
            });
        }
    }

    let mut candidates = radial_edges.clone();
    candidates.sort_by_key(|edge| (edge.weight, edge.original_edge, edge.u, edge.v));
    let mut dsu = Dsu::new(next_id);
    let mut tree_edges = Vec::with_capacity(next_id.saturating_sub(1));
    for edge in candidates {
        if dsu.union(edge.u, edge.v) {
            tree_edges.push(edge);
        }
    }
    if tree_edges.len() != next_id.saturating_sub(1) {
        return Err(AuxiliaryError::DisconnectedAuxiliaryGraph);
    }
    Ok(AuxiliaryGraph {
        vertex_count: next_id,
        vertex_map,
        radial_edges,
        tree_edges,
    })
}
/// Removes radial edges strictly dominated by the route through their endpoints' pivots.
pub(crate) fn retain_nondominated_radial_edges(
    graph: &SourceGraph,
    auxiliary: &AuxiliaryGraph,
    owner_coordinate: &[u128],
) -> Result<Vec<AuxiliaryEdge>, AuxiliaryError> {
    if owner_coordinate.len() != auxiliary.vertex_count {
        return Err(AuxiliaryError::InvalidCoordinateCount {
            expected: auxiliary.vertex_count,
            actual: owner_coordinate.len(),
        });
    }
    let max_edge = graph.edges.iter().map(|edge| edge.original_edge).max();
    let mut physical_weight = vec![None; max_edge.map_or(0, |id| id + 1)];
    for edge in &graph.edges {
        physical_weight[edge.original_edge] = Some(u128::from(edge.weight));
    }
    let mut retained = Vec::with_capacity(auxiliary.radial_edges.len());
    for edge in &auxiliary.radial_edges {
        let original_edge = edge.original_edge.unwrap_or(usize::MAX);
        let physical = physical_weight
            .get(original_edge)
            .and_then(|weight| *weight)
            .ok_or(AuxiliaryError::MissingOriginalEdge { original_edge })?;
        let detour = edge
            .weight
            .checked_sub(physical)
            .ok_or(AuxiliaryError::InvalidAuxiliaryWeight { original_edge })?;
        let via_pivots = owner_coordinate[edge.u]
            .checked_add(owner_coordinate[edge.v])
            .and_then(|sum| sum.checked_add(detour))
            .ok_or(AuxiliaryError::ArithmeticOverflow)?;
        if physical <= via_pivots {
            retained.push(*edge);
        }
    }
    Ok(retained)
}

/// Returns all inter-owner macro edges (`2 * d_e > w(e)`) with their certificate dictionary indices.
pub(crate) fn macro_edges(
    graph: &SourceGraph,
    owners: &OwnerGraph,
) -> Result<Vec<MacroEdge>, AuxiliaryError> {
    let max_edge = graph
        .edges
        .iter()
        .map(|edge| edge.original_edge)
        .max()
        .map_or(0, |id| id + 1);
    let mut request_by_original_edge = vec![None; max_edge];
    for (request_index, request) in owners.requests.iter().enumerate() {
        request_by_original_edge[request.original_edge] = Some(request_index);
    }

    let factor = 1_u128.checked_shl(owners.route_certificates.common_factor.exponent);
    let mut macros = Vec::new();
    for edge in &graph.edges {
        if owners.decomposition.owner[edge.u] == owners.decomposition.owner[edge.v] {
            continue;
        }
        let request_index = request_by_original_edge
            .get(edge.original_edge)
            .and_then(|index| *index)
            .ok_or(AuxiliaryError::MissingRouteCertificate {
                original_edge: edge.original_edge,
            })?;
        let dictionary_index = *owners
            .route_certificates
            .request_indices
            .get(request_index)
            .ok_or(AuxiliaryError::MissingRouteCertificate {
                original_edge: edge.original_edge,
            })?;
        let name = *owners
            .route_certificates
            .dictionary
            .get(dictionary_index)
            .ok_or(AuxiliaryError::MissingRouteCertificate {
                original_edge: edge.original_edge,
            })?;
        let is_macro = match factor.and_then(|f| name.checked_mul(f)) {
            Some(detour) => detour.saturating_mul(2) > u128::from(edge.weight),
            None => true,
        };
        if is_macro {
            macros.push(MacroEdge {
                u: edge.u,
                v: edge.v,
                weight: edge.weight,
                original_edge: edge.original_edge,
                dictionary_index,
            });
        }
    }
    Ok(macros)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_intraowner_edges_and_contracts_pivots_to_root() {
        let graph =
            crate::kintali_preprocess::preprocess(3, &[(0, 1, 2), (1, 2, 3), (0, 2, 10)], 0)
                .unwrap();
        let owners = crate::kintali_owner::build_owner_graph(&graph, 3).unwrap();
        let auxiliary = build(&graph, &owners).unwrap();

        assert_eq!(auxiliary.vertex_map[owners.decomposition.pivots[0]], 0);
        assert_eq!(auxiliary.vertex_count, 3);
        assert!(
            auxiliary
                .radial_edges
                .iter()
                .any(|edge| edge.original_edge == Some(0) && edge.weight == 2)
        );
        assert_eq!(auxiliary.tree_edges.len(), auxiliary.vertex_count - 1);
        let profile = auxiliary.tree_profile().unwrap();
        assert_eq!(profile.parent[0], 0);
        assert_eq!(profile.distance[0], 0);
        assert_eq!(profile.bottleneck[0], 0);
        assert!(
            profile
                .bottleneck
                .iter()
                .zip(&profile.distance)
                .all(|(bottleneck, distance)| bottleneck <= distance)
        );
        for vertex in 1..auxiliary.vertex_count {
            let width = profile.width[vertex];
            assert!(width.origin > 0);
            assert!(
                !compare_dyadic_to_integer(
                    Dyadic {
                        exponent: width.exponent + 5,
                        ..width
                    },
                    profile.bottleneck[vertex],
                )
                .is_gt()
            );
            assert!(
                compare_dyadic_to_integer(
                    Dyadic {
                        exponent: width.exponent + 6,
                        ..width
                    },
                    profile.bottleneck[vertex],
                )
                .is_gt()
            );
            assert!(
                compare_dyadic(
                    profile.upper_marker[vertex],
                    Dyadic {
                        origin: width.origin,
                        exponent: grid_floor_exponent(width.origin, profile.distance[vertex]) + 1,
                    },
                )
                .is_eq()
            );
        }
    }

    #[test]
    fn filters_an_interowner_edge_when_its_certified_detour_is_too_large() {
        let graph =
            crate::kintali_preprocess::preprocess(3, &[(0, 1, 1), (1, 2, 1), (0, 2, 100)], 0)
                .unwrap();
        let owners = crate::kintali_owner::build_owner_graph(&graph, 1).unwrap();
        let auxiliary = build(&graph, &owners).unwrap();

        assert!(
            !auxiliary
                .radial_edges
                .iter()
                .any(|edge| edge.original_edge == Some(2))
        );
        assert_eq!(auxiliary.tree_edges.len(), auxiliary.vertex_count - 1);
    }
    #[test]
    fn interval_overlap_uses_inclusive_sixteen_to_one_bound() {
        let edge = AuxiliaryEdge {
            u: 1,
            v: 2,
            weight: 1,
            original_edge: None,
        };
        let at_limit = overlapping_pieces(3, &[edge], &[0, 1, 16], &[0, 1, 16]);
        assert_eq!(at_limit[1], at_limit[2]);

        let beyond_limit = overlapping_pieces(3, &[edge], &[0, 1, 17], &[0, 1, 17]);
        assert_ne!(beyond_limit[1], beyond_limit[2]);
    }
    #[test]
    fn dyadic_widths_and_atoms_follow_strict_thresholds() {
        let origin = 5;
        let radius = 159;
        let floor = grid_floor_exponent(origin, radius);
        let width = Dyadic {
            origin,
            exponent: floor - 5,
        };
        assert!(
            !compare_dyadic_to_integer(
                Dyadic {
                    exponent: width.exponent + 5,
                    ..width
                },
                radius,
            )
            .is_gt()
        );
        assert!(
            compare_dyadic_to_integer(
                Dyadic {
                    exponent: width.exponent + 6,
                    ..width
                },
                radius,
            )
            .is_gt()
        );

        let unit = Dyadic {
            origin: 1,
            exponent: 0,
        };
        let atoms = auxiliary_atoms(
            4,
            &[
                AuxiliaryEdge {
                    u: 1,
                    v: 2,
                    weight: 1,
                    original_edge: None,
                },
                AuxiliaryEdge {
                    u: 2,
                    v: 3,
                    weight: 2,
                    original_edge: None,
                },
            ],
            &[
                Dyadic {
                    origin: 0,
                    exponent: 0,
                },
                unit,
                unit,
                unit,
            ],
        );
        assert_eq!(atoms[1], atoms[2]);
        assert_ne!(atoms[2], atoms[3]);
    }

    #[test]
    fn removes_radial_edges_dominated_by_endpoint_pivot_route() {
        let graph =
            crate::kintali_preprocess::preprocess(3, &[(0, 1, 10), (0, 2, 10), (1, 2, 21)], 0)
                .unwrap();
        let auxiliary = AuxiliaryGraph {
            vertex_count: 3,
            vertex_map: vec![0, 1, 2],
            radial_edges: vec![
                AuxiliaryEdge {
                    u: 0,
                    v: 1,
                    weight: 10,
                    original_edge: Some(0),
                },
                AuxiliaryEdge {
                    u: 0,
                    v: 2,
                    weight: 10,
                    original_edge: Some(1),
                },
                AuxiliaryEdge {
                    u: 1,
                    v: 2,
                    weight: 21,
                    original_edge: Some(2),
                },
            ],
            tree_edges: Vec::new(),
        };
        let retained = retain_nondominated_radial_edges(&graph, &auxiliary, &[0, 10, 10]).unwrap();
        assert_eq!(
            retained
                .iter()
                .filter_map(|edge| edge.original_edge)
                .collect::<Vec<_>>(),
            vec![0, 1]
        );
    }
}
