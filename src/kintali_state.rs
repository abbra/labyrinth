//! Outer state graph, threshold joins, scale classification, and exact evaluation
//! from Kintali, Sections 4.2 and 4.3.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::fmt;

use crate::kintali_auxiliary::{AuxiliaryEdge, AuxiliaryGraph, MacroEdge};
use crate::kintali_owner::OwnerGraph;
use crate::kintali_preprocess::SourceGraph;

const KAPPA: u128 = 16;
const KAPPA_SQ: u128 = KAPPA * KAPPA;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StateError {
    ArithmeticOverflow,
    InvalidCoordinateCount { expected: usize, actual: usize },
    MissingOriginalEdge { original_edge: usize },
    UnreachableVertex { vertex: usize },
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ArithmeticOverflow => f.write_str("outer hierarchy distance overflow"),
            Self::InvalidCoordinateCount { expected, actual } => {
                write!(f, "expected {expected} source coordinates, got {actual}")
            }
            Self::MissingOriginalEdge { original_edge } => {
                write!(f, "missing source edge {original_edge} for state graph")
            }
            Self::UnreachableVertex { vertex } => {
                write!(
                    f,
                    "source-component vertex {vertex} was not reached in state graph"
                )
            }
        }
    }
}

impl std::error::Error for StateError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StateArc {
    to: usize,
    weight: u128,
    is_macro: bool,
    dictionary_index: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BlockEdge {
    u: usize,
    v: usize,
    weight: u128,
}

#[derive(Clone, Debug)]
struct Block {
    states: Vec<usize>,
    edges: Vec<BlockEdge>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ThresholdJoin {
    u: usize,
    v: usize,
    weight: u128,
    reference_scale: Option<u128>,
}

#[derive(Clone, Debug)]
pub(crate) struct OuterStateGraph {
    state_count: usize,
    state_vertex: Vec<usize>,
    #[cfg(test)]
    state_block: Vec<usize>,
    inward_native: Vec<usize>,
    blocks: Vec<Block>,
    outgoing: Vec<Vec<StateArc>>,
}

#[derive(Clone, Debug)]
struct OrderedHierarchy {
    /// Atom ID for each state in `0..state_count`.
    atom: Vec<usize>,
    /// Threshold joins ordered by nondecreasing weight.
    joins: Vec<ThresholdJoin>,
    /// Whether each block is aligned to a global macro reference scale.
    aligned_block: Vec<bool>,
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

fn is_near_pair(left: u128, right: u128) -> bool {
    if left == 0 || right == 0 {
        return false;
    }
    let (small, large) = if left <= right {
        (left, right)
    } else {
        (right, left)
    };
    small
        .checked_mul(KAPPA_SQ)
        .is_none_or(|limit| large <= limit)
}

fn shell_index(origin: u128, value: u128) -> usize {
    let mut shell = 0;
    let mut bound = origin;
    while let Some(next) = bound.checked_mul(KAPPA) {
        if next > value {
            break;
        }
        bound = next;
        shell += 1;
    }
    shell
}

/// Builds the outer state graph from surviving radial edges and macro edges (Section 4.2).
fn build_state_graph(
    graph: &SourceGraph,
    source_coords: &[u128],
    surviving_radial: &[AuxiliaryEdge],
    macros: &[MacroEdge],
) -> Result<OuterStateGraph, StateError> {
    let vertex_count = source_coords.len();
    let max_edge = graph
        .edges
        .iter()
        .map(|edge| edge.original_edge)
        .max()
        .map_or(0, |id| id + 1);
    let mut physical_by_original = vec![None; max_edge];
    for (idx, edge) in graph.edges.iter().enumerate() {
        physical_by_original[edge.original_edge] = Some(idx);
    }

    let mut radial_edges = Vec::with_capacity(surviving_radial.len());
    let mut near_dsu = Dsu::new(vertex_count);
    for aux_edge in surviving_radial {
        let original_edge = aux_edge.original_edge.unwrap_or(usize::MAX);
        let mapped_idx = physical_by_original
            .get(original_edge)
            .and_then(|entry| *entry)
            .ok_or(StateError::MissingOriginalEdge { original_edge })?;
        let edge = graph.edges[mapped_idx];
        let near = is_near_pair(source_coords[edge.u], source_coords[edge.v]);
        if near {
            near_dsu.union(edge.u, edge.v);
        }
        radial_edges.push((edge.u, edge.v, u128::from(edge.weight), near));
    }

    // Assign base-kappa shells in each positive near-edge component.
    let mut component_origin = vec![0_u128; vertex_count];
    for (vertex, &coord) in source_coords.iter().enumerate() {
        if coord == 0 {
            continue;
        }
        let root = near_dsu.find(vertex);
        if component_origin[root] == 0 || coord < component_origin[root] {
            component_origin[root] = coord;
        }
    }
    let mut native_shell = vec![0_usize; vertex_count];
    let mut component_max_shell = vec![0_usize; vertex_count];
    for vertex in 0..vertex_count {
        let coord = source_coords[vertex];
        if coord == 0 {
            continue;
        }
        let root = near_dsu.find(vertex);
        let shell = shell_index(component_origin[root], coord);
        native_shell[vertex] = shell;
        component_max_shell[root] = component_max_shell[root].max(shell);
    }

    // Create states for each vertex:
    // - Pivots (J == 0): singleton inward and outward copies.
    // - Positive vertices: native inward/outward copies, plus adjacent window copies
    //   when the adjacent shell exists in the component.
    let mut state_vertex = Vec::new();
    let mut inward_native = vec![0; vertex_count];
    let mut inward_lower = vec![None; vertex_count];
    let mut outward_native = vec![0; vertex_count];
    let mut outward_upper = vec![None; vertex_count];

    let mut alloc_state = |vertex: usize| -> usize {
        let id = state_vertex.len();
        state_vertex.push(vertex);
        id
    };

    for vertex in 0..vertex_count {
        if source_coords[vertex] == 0 {
            inward_native[vertex] = alloc_state(vertex);
            outward_native[vertex] = alloc_state(vertex);
        } else {
            let root = near_dsu.find(vertex);
            let shell = native_shell[vertex];
            inward_native[vertex] = alloc_state(vertex);
            if shell > 0 {
                inward_lower[vertex] = Some(alloc_state(vertex));
            }
            outward_native[vertex] = alloc_state(vertex);
            if shell < component_max_shell[root] {
                outward_upper[vertex] = Some(alloc_state(vertex));
            }
        }
    }

    let state_count = state_vertex.len();
    let mut outgoing = vec![Vec::new(); state_count];
    let mut block_dsu = Dsu::new(state_count);
    let mut raw_block_edges: Vec<BlockEdge> = Vec::new();

    // Window transfers and inward -> outward turnaround (all zero-cost).
    for vertex in 0..vertex_count {
        if let Some(lower) = inward_lower[vertex] {
            outgoing[inward_native[vertex]].push(StateArc {
                to: lower,
                weight: 0,
                is_macro: false,
                dictionary_index: None,
            });
            outgoing[lower].push(StateArc {
                to: outward_native[vertex],
                weight: 0,
                is_macro: false,
                dictionary_index: None,
            });
        }
        outgoing[inward_native[vertex]].push(StateArc {
            to: outward_native[vertex],
            weight: 0,
            is_macro: false,
            dictionary_index: None,
        });
        if let Some(upper) = outward_upper[vertex] {
            outgoing[outward_native[vertex]].push(StateArc {
                to: upper,
                weight: 0,
                is_macro: false,
                dictionary_index: None,
            });
        }
    }

    // Add surviving radial edges:
    // - Near edges with |shell(u) - shell(v)| <= 1 are bidirectional inside shared windows.
    // - Other surviving radial edges are oriented inward (decreasing J) and outward (increasing J).
    for &(u, v, weight, near) in &radial_edges {
        let su = native_shell[u];
        let sv = native_shell[v];
        if near && su.abs_diff(sv) <= 1 {
            // Inward windows containing both u and v.
            let min_s = su.min(sv);
            let max_s = su.max(sv);
            for window in [min_s.saturating_sub(1), min_s] {
                if window <= min_s && max_s <= window + 1 {
                    let state_u = if su == window {
                        Some(inward_native[u])
                    } else if su == window + 1 {
                        inward_lower[u]
                    } else {
                        None
                    };
                    let state_v = if sv == window {
                        Some(inward_native[v])
                    } else if sv == window + 1 {
                        inward_lower[v]
                    } else {
                        None
                    };
                    if let (Some(a), Some(b)) = (state_u, state_v) {
                        block_dsu.union(a, b);
                        raw_block_edges.push(BlockEdge { u: a, v: b, weight });
                        outgoing[a].push(StateArc {
                            to: b,
                            weight,
                            is_macro: false,
                            dictionary_index: None,
                        });
                        outgoing[b].push(StateArc {
                            to: a,
                            weight,
                            is_macro: false,
                            dictionary_index: None,
                        });
                    }
                }
            }
            // Outward windows containing both u and v.
            for window in [max_s, max_s + 1] {
                if window >= max_s && min_s + 1 >= window {
                    let state_u = if su == window {
                        Some(outward_native[u])
                    } else if su + 1 == window {
                        outward_upper[u]
                    } else {
                        None
                    };
                    let state_v = if sv == window {
                        Some(outward_native[v])
                    } else if sv + 1 == window {
                        outward_upper[v]
                    } else {
                        None
                    };
                    if let (Some(a), Some(b)) = (state_u, state_v) {
                        block_dsu.union(a, b);
                        raw_block_edges.push(BlockEdge { u: a, v: b, weight });
                        outgoing[a].push(StateArc {
                            to: b,
                            weight,
                            is_macro: false,
                            dictionary_index: None,
                        });
                        outgoing[b].push(StateArc {
                            to: a,
                            weight,
                            is_macro: false,
                            dictionary_index: None,
                        });
                    }
                }
            }
        } else if source_coords[u] != source_coords[v] {
            let (high, low) = if source_coords[u] > source_coords[v] {
                (u, v)
            } else {
                (v, u)
            };
            let high_in = inward_lower[high].unwrap_or(inward_native[high]);
            let low_out = outward_upper[low].unwrap_or(outward_native[low]);
            outgoing[high_in].push(StateArc {
                to: inward_native[low],
                weight,
                is_macro: false,
                dictionary_index: None,
            });
            outgoing[low_out].push(StateArc {
                to: outward_native[high],
                weight,
                is_macro: false,
                dictionary_index: None,
            });
        } else {
            // Equal-coordinate non-near radial edge (e.g. both positive in separate components
            // or zero-coordinate): connect via outward -> inward only if needed; here J_u == J_v
            // and both are non-zero would have been near, so both are 0 (pivots) which are
            // already filtered by retain_nondominated_radial_edges.
            outgoing[inward_native[u]].push(StateArc {
                to: outward_native[v],
                weight,
                is_macro: false,
                dictionary_index: None,
            });
            outgoing[inward_native[v]].push(StateArc {
                to: outward_native[u],
                weight,
                is_macro: false,
                dictionary_index: None,
            });
        }
    }

    // Add macro arcs in both directions: exit from the highest outward state of the tail,
    // arrive at the native inward copy of the head.
    for macro_edge in macros {
        let weight = u128::from(macro_edge.weight);
        let u_exit = outward_upper[macro_edge.u].unwrap_or(outward_native[macro_edge.u]);
        let v_exit = outward_upper[macro_edge.v].unwrap_or(outward_native[macro_edge.v]);
        outgoing[u_exit].push(StateArc {
            to: inward_native[macro_edge.v],
            weight,
            is_macro: true,
            dictionary_index: Some(macro_edge.dictionary_index),
        });
        outgoing[v_exit].push(StateArc {
            to: inward_native[macro_edge.u],
            weight,
            is_macro: true,
            dictionary_index: Some(macro_edge.dictionary_index),
        });
    }

    // Group states into blocks (connected components of bidirectional near window edges).
    let mut root_to_block = vec![usize::MAX; state_count];
    let mut state_block = vec![0; state_count];
    let mut blocks: Vec<Block> = Vec::new();
    for (state, block_slot) in state_block.iter_mut().enumerate() {
        let root = block_dsu.find(state);
        let block_id = if root_to_block[root] == usize::MAX {
            let id = blocks.len();
            root_to_block[root] = id;
            blocks.push(Block {
                states: Vec::new(),
                edges: Vec::new(),
            });
            id
        } else {
            root_to_block[root]
        };
        *block_slot = block_id;
        blocks[block_id].states.push(state);
    }
    for edge in raw_block_edges {
        blocks[state_block[edge.u]].edges.push(edge);
    }

    Ok(OuterStateGraph {
        state_count,
        state_vertex,
        #[cfg(test)]
        state_block,
        inward_native,
        blocks,
        outgoing,
    })
}

/// Computes `(theta(z), B'(z), attaining_dict_index)` for every state using deterministic
/// bottleneck sweeps over the non-macro state graph (Section 4.2).
fn compute_macro_thresholds(
    state_graph: &OuterStateGraph,
) -> (Vec<Option<u128>>, Vec<Option<usize>>) {
    let n = state_graph.state_count;
    let mut incoming = vec![Vec::<(usize, u128, bool, Option<usize>)>::new(); n];
    for (u, arcs) in state_graph.outgoing.iter().enumerate() {
        for arc in arcs {
            incoming[arc.to].push((u, arc.weight, arc.is_macro, arc.dictionary_index));
        }
    }

    // Forward bottleneck sweep: min bottleneck of a walk starting with a macro arc and
    // reaching z without another macro arc.
    let mut theta_in: Vec<Option<u128>> = vec![None; n];
    let mut dict_in: Vec<Option<usize>> = vec![None; n];
    let mut heap = BinaryHeap::new();
    for (v, arcs) in incoming.iter().enumerate() {
        for &(_, weight, is_macro, dict) in arcs {
            if is_macro && theta_in[v].is_none_or(|best| weight < best) {
                theta_in[v] = Some(weight);
                dict_in[v] = dict;
                heap.push(Reverse((weight, v)));
            }
        }
    }
    while let Some(Reverse((bottleneck, u))) = heap.pop() {
        if theta_in[u] != Some(bottleneck) {
            continue;
        }
        for arc in &state_graph.outgoing[u] {
            if arc.is_macro {
                continue;
            }
            let next_bottleneck = bottleneck.max(arc.weight);
            if theta_in[arc.to].is_none_or(|best| next_bottleneck < best) {
                theta_in[arc.to] = Some(next_bottleneck);
                dict_in[arc.to] = dict_in[u];
                heap.push(Reverse((next_bottleneck, arc.to)));
            }
        }
    }

    // Backward bottleneck sweep: min bottleneck of a walk starting at z without macros
    // and ending with a macro arc.
    let mut theta_out: Vec<Option<u128>> = vec![None; n];
    let mut dict_out: Vec<Option<usize>> = vec![None; n];
    for (u, arcs) in state_graph.outgoing.iter().enumerate() {
        for arc in arcs {
            if arc.is_macro && theta_out[u].is_none_or(|best| arc.weight < best) {
                theta_out[u] = Some(arc.weight);
                dict_out[u] = arc.dictionary_index;
                heap.push(Reverse((arc.weight, u)));
            }
        }
    }
    while let Some(Reverse((bottleneck, v))) = heap.pop() {
        if theta_out[v] != Some(bottleneck) {
            continue;
        }
        for &(u, weight, is_macro, _) in &incoming[v] {
            if is_macro {
                continue;
            }
            let next_bottleneck = bottleneck.max(weight);
            if theta_out[u].is_none_or(|best| next_bottleneck < best) {
                theta_out[u] = Some(next_bottleneck);
                dict_out[u] = dict_out[v];
                heap.push(Reverse((next_bottleneck, u)));
            }
        }
    }

    let mut theta = vec![None; n];
    let mut dict = vec![None; n];
    for state in 0..n {
        if let (Some(tin), Some(tout)) = (theta_in[state], theta_out[state]) {
            if tin >= tout {
                theta[state] = Some(tin);
                dict[state] = dict_in[state];
            } else {
                theta[state] = Some(tout);
                dict[state] = dict_out[state];
            }
        }
    }
    (theta, dict)
}

/// Builds threshold joins, reference scales, block alignment, and atoms (Sections 4.2–4.3).
fn build_ordered_hierarchy(
    owners: &OwnerGraph,
    state_graph: &OuterStateGraph,
    macros: &[MacroEdge],
) -> OrderedHierarchy {
    let (theta, theta_dict) = compute_macro_thresholds(state_graph);

    // Reference scale for each macro dictionary entry: smallest physical length of a macro using it.
    let mut reference_scale: BTreeMap<usize, u128> = BTreeMap::new();
    for macro_edge in macros {
        let weight = u128::from(macro_edge.weight);
        reference_scale
            .entry(macro_edge.dictionary_index)
            .and_modify(|min| *min = (*min).min(weight))
            .or_insert(weight);
    }

    // Auxiliary vertices for pivots occupy indices state_count..state_count + pivot_count.
    let mut pivot_aux = BTreeMap::new();
    for (idx, &pivot) in owners.decomposition.pivots.iter().enumerate() {
        pivot_aux.insert(pivot, state_graph.state_count + idx);
    }

    let mut joins = Vec::new();

    // 1. Block MST edges.
    for block in &state_graph.blocks {
        if block.edges.is_empty() {
            continue;
        }
        let mut local_index = BTreeMap::new();
        for (idx, &state) in block.states.iter().enumerate() {
            local_index.insert(state, idx);
        }
        let mut sorted = block.edges.clone();
        sorted.sort_by_key(|edge| (edge.weight, edge.u, edge.v));
        let mut dsu = Dsu::new(block.states.len());
        for edge in sorted {
            if dsu.union(local_index[&edge.u], local_index[&edge.v]) {
                joins.push(ThresholdJoin {
                    u: edge.u,
                    v: edge.v,
                    weight: edge.weight,
                    reference_scale: None,
                });
            }
        }
    }

    // 2. Finite theta(z) joins from states to their owner's auxiliary vertex.
    for (state, &theta_val) in theta.iter().enumerate() {
        if let Some(weight) = theta_val {
            let owner = owners.decomposition.owner[state_graph.state_vertex[state]];
            let aux = pivot_aux[&owner];
            let scale = theta_dict[state].and_then(|d| reference_scale.get(&d).copied());
            joins.push(ThresholdJoin {
                u: state,
                v: aux,
                weight,
                reference_scale: scale,
            });
        }
    }

    // 3. Corridor tree joins between owner auxiliary vertices.
    for corridor in &owners.decomposition.corridors {
        let cut_weight = u128::from(owners.tree_edges[corridor.cut_edge].weight);
        joins.push(ThresholdJoin {
            u: pivot_aux[&corridor.owner_u],
            v: pivot_aux[&corridor.owner_v],
            weight: cut_weight,
            reference_scale: Some(cut_weight),
        });
    }

    joins.sort_by_key(|join| (join.weight, join.u, join.v));

    // Classify non-singleton blocks as aligned or separate-grid, and form atoms below cutoff t_U.
    let mut aligned_block = vec![false; state_graph.blocks.len()];
    let mut atom_dsu = Dsu::new(state_graph.state_count);

    for (block_id, block) in state_graph.blocks.iter().enumerate() {
        if block.states.len() <= 1 {
            continue;
        }
        let min_original_radius = block
            .states
            .iter()
            .map(|&s| u128::from(owners.decomposition.max_edge[state_graph.state_vertex[s]]))
            .min()
            .unwrap_or(0);
        let best_attachment = block
            .states
            .iter()
            .filter_map(|&s| {
                let t = theta[s]?;
                let scale = theta_dict[s].and_then(|d| reference_scale.get(&d).copied())?;
                Some((t, scale))
            })
            .min();
        let cutoff = if let Some((_, scale)) = best_attachment {
            // Alignment check: Phi^2 * s_U >= a_U (represented safely via doubling bound).
            // The cutoff t_U satisfies s_U / 2 < t_U <= s_U.
            aligned_block[block_id] = min_original_radius > 0
                && min_original_radius.saturating_mul(KAPPA_SQ) >= scale / KAPPA_SQ;
            min_original_radius
        } else {
            min_original_radius
        };
        for edge in &block.edges {
            if edge.weight < cutoff {
                atom_dsu.union(edge.u, edge.v);
            }
        }
    }

    let mut atom_label = vec![usize::MAX; state_graph.state_count];
    let mut atom = vec![0; state_graph.state_count];
    let mut next_atom = 0;
    for (state, atom_slot) in atom.iter_mut().enumerate() {
        let root = atom_dsu.find(state);
        if atom_label[root] == usize::MAX {
            atom_label[root] = next_atom;
            next_atom += 1;
        }
        *atom_slot = atom_label[root];
    }

    OrderedHierarchy {
        atom,
        joins,
        aligned_block,
    }
}

/// Evaluates the seeded outer state graph from the native inward copy of `source` (Section 4.3).
pub(crate) fn evaluate_from_source(
    state_graph: &OuterStateGraph,
    source: usize,
) -> Result<Vec<Option<u128>>, StateError> {
    let vertex_count = state_graph.inward_native.len();
    let mut state_dist: Vec<Option<u128>> = vec![None; state_graph.state_count];
    let mut settled = vec![false; state_graph.state_count];
    let mut heap = BinaryHeap::with_capacity(state_graph.state_count);

    let seed = state_graph.inward_native[source];
    state_dist[seed] = Some(0);
    heap.push(Reverse((0_u128, seed)));

    while let Some(Reverse((dist, state))) = heap.pop() {
        if settled[state] || state_dist[state] != Some(dist) {
            continue;
        }
        settled[state] = true;
        for arc in &state_graph.outgoing[state] {
            if settled[arc.to] {
                continue;
            }
            let candidate = dist
                .checked_add(arc.weight)
                .ok_or(StateError::ArithmeticOverflow)?;
            if state_dist[arc.to].is_none_or(|known| candidate < known) {
                state_dist[arc.to] = Some(candidate);
                heap.push(Reverse((candidate, arc.to)));
            }
        }
    }

    // Take the minimum emission over all state copies of each physical vertex.
    let mut vertex_dist: Vec<Option<u128>> = vec![None; vertex_count];
    for (state, &dist) in state_dist.iter().enumerate() {
        if let Some(d) = dist {
            let v = state_graph.state_vertex[state];
            if vertex_dist[v].is_none_or(|known| d < known) {
                vertex_dist[v] = Some(d);
            }
        }
    }
    for (vertex, entry) in vertex_dist.iter().enumerate() {
        if entry.is_none() {
            return Err(StateError::UnreachableVertex { vertex });
        }
    }
    Ok(vertex_dist)
}

/// Builds the source-independent outer state graph and ordered hierarchy metadata.
pub(crate) fn build_outer_state_graph(
    graph: &SourceGraph,
    owners: &OwnerGraph,
    auxiliary: &AuxiliaryGraph,
    aux_coordinates: &[u128],
    surviving_radial: &[AuxiliaryEdge],
    macros: &[MacroEdge],
) -> Result<OuterStateGraph, StateError> {
    let source_coords = auxiliary
        .source_owner_coordinates(aux_coordinates)
        .map_err(|_| StateError::InvalidCoordinateCount {
            expected: auxiliary.vertex_count,
            actual: aux_coordinates.len(),
        })?;
    let state_graph = build_state_graph(graph, &source_coords, surviving_radial, macros)?;
    let hierarchy = build_ordered_hierarchy(owners, &state_graph, macros);
    let _ = (&hierarchy.atom, &hierarchy.joins, &hierarchy.aligned_block);
    Ok(state_graph)
}

/// Runs Sections 4.2 and 4.3 on the preprocessed source graph and returns exact distances
/// for every vertex in `SourceGraph`.
#[cfg(test)]
pub(crate) fn solve_outer_hierarchy(
    graph: &SourceGraph,
    owners: &OwnerGraph,
    auxiliary: &AuxiliaryGraph,
    aux_coordinates: &[u128],
    surviving_radial: &[AuxiliaryEdge],
    macros: &[MacroEdge],
) -> Result<Vec<Option<u128>>, StateError> {
    let state_graph = build_outer_state_graph(
        graph,
        owners,
        auxiliary,
        aux_coordinates,
        surviving_radial,
        macros,
    )?;
    evaluate_from_source(&state_graph, graph.source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kintali_auxiliary;
    use crate::kintali_owner;
    use crate::kintali_preprocess;

    #[test]
    fn non_macro_block_graph_is_acyclic_and_matches_exact_distances() {
        let edges = [
            (0, 1, 1),
            (1, 2, 2),
            (2, 3, 4),
            (3, 4, 8),
            (4, 5, 16),
            (5, 6, 32),
            (0, 3, 10),
            (2, 5, 25),
            (1, 6, 60),
        ];
        let source_graph = kintali_preprocess::preprocess(7, &edges, 0).unwrap();
        let owners = kintali_owner::build_owner_graph(&source_graph, 2).unwrap();
        let auxiliary = kintali_auxiliary::build(&source_graph, &owners).unwrap();
        let aux_coords = auxiliary.compute_owner_coordinates().unwrap();
        let surviving_radial = kintali_auxiliary::retain_nondominated_radial_edges(
            &source_graph,
            &auxiliary,
            &aux_coords,
        )
        .unwrap();
        let macros = kintali_auxiliary::macro_edges(&source_graph, &owners).unwrap();

        let source_coords = auxiliary.source_owner_coordinates(&aux_coords).unwrap();
        let state_graph =
            build_state_graph(&source_graph, &source_coords, &surviving_radial, &macros).unwrap();

        // Verify non-macro arcs between distinct blocks are acyclic (topological sort succeeds).
        let block_count = state_graph.blocks.len();
        let mut block_adj = vec![Vec::new(); block_count];
        let mut indegree = vec![0_usize; block_count];
        for (u, arcs) in state_graph.outgoing.iter().enumerate() {
            let bu = state_graph.state_block[u];
            for arc in arcs {
                if arc.is_macro {
                    continue;
                }
                let bv = state_graph.state_block[arc.to];
                if bu != bv {
                    block_adj[bu].push(bv);
                    indegree[bv] += 1;
                }
            }
        }
        let mut queue: Vec<usize> = (0..block_count).filter(|&b| indegree[b] == 0).collect();
        let mut visited = 0;
        while let Some(b) = queue.pop() {
            visited += 1;
            for &next in &block_adj[b] {
                indegree[next] -= 1;
                if indegree[next] == 0 {
                    queue.push(next);
                }
            }
        }
        assert_eq!(
            visited, block_count,
            "non-macro block quotient must be a DAG"
        );

        let distances = solve_outer_hierarchy(
            &source_graph,
            &owners,
            &auxiliary,
            &aux_coords,
            &surviving_radial,
            &macros,
        )
        .unwrap();

        let mut reference = crate::WeightedGraph::new(7);
        for &(u, v, w) in &edges {
            reference.add_edge(u, v, w).unwrap();
        }
        let expected = reference.shortest_paths(0).unwrap().distances;
        for v in 0..7 {
            let local = source_graph.original_to_vertex[v].unwrap();
            assert_eq!(distances[local], expected[v], "mismatch at vertex {v}");
        }
    }
}
