//! Deterministic pivot-route certificates from Kintali, Section 2.

use std::collections::BTreeMap;
use std::fmt;

use crate::kintali::{EstimatorError, StaticEstimator};

/// The common certificate stretch, represented exactly as a power of two.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CommonFactor {
    /// The factor is `2^exponent`; keeping the exponent avoids overflow.
    pub(crate) exponent: u32,
}

/// A sorted dictionary, support witness, and certificate index for each request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CertifiedSupportEdge {
    pub(crate) u: usize,
    pub(crate) v: usize,
    pub(crate) weight: u128,
    pub(crate) request_index: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RouteCertificates {
    pub(crate) dictionary: Vec<u128>,
    pub(crate) request_indices: Vec<usize>,
    pub(crate) support_edges: Vec<CertifiedSupportEdge>,
    pub(crate) common_factor: CommonFactor,
}

/// Errors raised while constructing route certificates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RouteError {
    VertexOutOfRange { vertex: usize, vertex_count: usize },
    InvalidEndpoints { request: usize },
    ZeroRequestWeight { request: usize },
    DisconnectedSupport,
    ArithmeticOverflow,
    Estimator(EstimatorError),
}

impl fmt::Display for RouteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::VertexOutOfRange {
                vertex,
                vertex_count,
            } => write!(f, "vertex {vertex} is outside 0..{vertex_count}"),
            Self::InvalidEndpoints { request } => {
                write!(f, "request {request} has identical endpoints")
            }
            Self::ZeroRequestWeight { request } => write!(f, "request {request} has zero weight"),
            Self::DisconnectedSupport => {
                f.write_str("request endpoints are disconnected in support")
            }
            Self::ArithmeticOverflow => f.write_str("route arithmetic overflow"),
            Self::Estimator(error) => write!(f, "distance estimation failed: {error}"),
        }
    }
}

impl std::error::Error for RouteError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Estimator(error) => Some(error),
            _ => None,
        }
    }
}

impl From<EstimatorError> for RouteError {
    fn from(error: EstimatorError) -> Self {
        Self::Estimator(error)
    }
}

#[derive(Clone, Copy, Debug)]
struct Request {
    u: usize,
    v: usize,
    weight: u128,
    input: usize,
}

#[derive(Clone, Copy, Debug)]
struct SupportEdge {
    u: usize,
    v: usize,
    weight: u128,
    request: usize,
}

struct RouteParameters {
    scale: u128,
    slots: usize,
    p1: u128,
    common_factor: CommonFactor,
}

impl RouteParameters {
    fn derive(vertex_count: usize, rep_count: usize) -> Result<Self, RouteError> {
        let log_vertices = ceil_log2(
            vertex_count
                .checked_add(2)
                .ok_or(RouteError::ArithmeticOverflow)?,
        )
        .max(1);
        let scale = checked_pow2(ceil_log2(
            vertex_count
                .checked_mul(4)
                .ok_or(RouteError::ArithmeticOverflow)?
                .max(1),
        ))?;
        let slot_exp = next_power_exponent(
            u128::from(log_vertices)
                .checked_pow(4)
                .ok_or(RouteError::ArithmeticOverflow)?,
        );
        let slot_count = checked_pow2(slot_exp)?;
        let slots = usize::try_from(slot_count).map_err(|_| RouteError::ArithmeticOverflow)?;
        let batches = slots
            .checked_mul(slots)
            .ok_or(RouteError::ArithmeticOverflow)?;
        let query_bound = u128::from(log_vertices)
            .checked_mul(6)
            .and_then(|x| x.checked_add(4))
            .ok_or(RouteError::ArithmeticOverflow)?;
        let gap_bound = slot_count
            .checked_mul(u128::from(log_vertices + 1))
            .and_then(|x| x.checked_mul(8))
            .and_then(|x| x.checked_add(4))
            .ok_or(RouteError::ArithmeticOverflow)?;
        let max_support = vertex_count
            .checked_add(
                rep_count
                    .checked_mul(batches)
                    .ok_or(RouteError::ArithmeticOverflow)?,
            )
            .ok_or(RouteError::ArithmeticOverflow)?;
        let ell = ceil_log2(
            max_support
                .checked_add(3)
                .ok_or(RouteError::ArithmeticOverflow)?,
        );
        let approx_factor = 2048_u128
            .checked_mul(u128::from(ell + 1).pow(2))
            .ok_or(RouteError::ArithmeticOverflow)?;
        let p1_min = 4_u128
            .checked_mul(approx_factor)
            .and_then(|x| x.checked_mul(gap_bound + 1))
            .and_then(|x| x.checked_mul(query_bound + 1))
            .ok_or(RouteError::ArithmeticOverflow)?;
        let p1_exp = next_power_exponent(p1_min);
        let p1 = checked_pow2(p1_exp)?;
        let common_exp = p1_exp
            .checked_add(next_power_exponent(approx_factor))
            .ok_or(RouteError::ArithmeticOverflow)?;
        Ok(Self {
            scale,
            slots,
            p1,
            common_factor: CommonFactor {
                exponent: common_exp,
            },
        })
    }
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

    fn find(&mut self, x: usize) -> usize {
        if self.parent[x] != x {
            self.parent[x] = self.find(self.parent[x]);
        }
        self.parent[x]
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

fn ceil_log2(value: usize) -> u32 {
    if value <= 1 {
        0
    } else {
        (value - 1).bit_width()
    }
}

fn next_power_exponent(value: u128) -> u32 {
    if value <= 1 {
        0
    } else {
        (value - 1).bit_width()
    }
}

fn checked_pow2(exponent: u32) -> Result<u128, RouteError> {
    1_u128
        .checked_shl(exponent)
        .ok_or(RouteError::ArithmeticOverflow)
}

fn is_set_aside(weight: u128, anchor: u128, scale: u128) -> Result<bool, RouteError> {
    let limit = anchor
        .checked_mul(scale)
        .and_then(|limit| limit.checked_mul(scale))
        .ok_or(RouteError::ArithmeticOverflow)?;
    Ok(weight >= limit)
}

fn estimate_with_cache(
    vertex_count: usize,
    support: &[SupportEdge],
    pairs: &[(usize, usize)],
    cache: &mut Option<StaticEstimator>,
) -> Result<Vec<u128>, RouteError> {
    if cache.is_none() {
        let edges: Vec<_> = support.iter().map(|e| (e.u, e.v, e.weight)).collect();
        *cache = Some(StaticEstimator::new(vertex_count, &edges)?);
    }
    let estimator = cache
        .as_mut()
        .expect("static estimator cache was just initialized");
    estimator
        .query_values(pairs)?
        .into_iter()
        .map(|value| value.ok_or(RouteError::DisconnectedSupport))
        .collect()
}

#[cfg(test)]
fn estimate(
    vertex_count: usize,
    support: &[SupportEdge],
    pairs: &[(usize, usize)],
) -> Result<Vec<u128>, RouteError> {
    let mut cache = None;
    estimate_with_cache(vertex_count, support, pairs, &mut cache)
}

fn augment_failed(
    quotient_count: usize,
    failed: &[(usize, usize, usize)],
    reps: &[Request],
    support: &mut Vec<SupportEdge>,
) {
    let mut ordered = failed.to_vec();
    ordered.sort_by_key(|&(request, _, _)| (reps[request].weight, request));
    let mut start = 0;
    while start < ordered.len() {
        let first_weight = reps[ordered[start].0].weight;
        let octave_end = first_weight.checked_mul(2);
        let mut end = start + 1;
        while end < ordered.len()
            && octave_end.is_none_or(|limit| reps[ordered[end].0].weight < limit)
        {
            end += 1;
        }

        let mut adjacency = vec![Vec::<(usize, usize)>::new(); quotient_count];
        for &(request, u, v) in &ordered[start..end] {
            adjacency[u].push((v, request));
            adjacency[v].push((u, request));
        }
        let mut remaining = vec![true; quotient_count];
        let mut visited = vec![false; quotient_count];
        let mut parent = vec![(usize::MAX, usize::MAX); quotient_count];
        for center in 0..quotient_count {
            if !remaining[center] || adjacency[center].is_empty() {
                remaining[center] = false;
                continue;
            }
            let mut ball = vec![center];
            let mut layer = vec![center];
            visited[center] = true;
            let boundary = loop {
                let mut next = Vec::new();
                for &u in &layer {
                    for &(v, request) in &adjacency[u] {
                        if remaining[v] && !visited[v] {
                            visited[v] = true;
                            parent[v] = (u, request);
                            next.push(v);
                        }
                    }
                }
                if next.len() <= ball.len() {
                    break next;
                }
                ball.extend_from_slice(&next);
                layer = next;
            };
            for &v in &ball {
                if v != center {
                    support.push(SupportEdge {
                        u: reps[parent[v].1].u,
                        v: reps[parent[v].1].v,
                        weight: reps[parent[v].1].weight,
                        request: parent[v].1,
                    });
                }
            }
            for v in boundary {
                support.push(SupportEdge {
                    u: reps[parent[v].1].u,
                    v: reps[parent[v].1].v,
                    weight: reps[parent[v].1].weight,
                    request: parent[v].1,
                });
                visited[v] = false;
            }
            for &v in &ball {
                remaining[v] = false;
                visited[v] = false;
            }
        }
        start = end;
    }
}

fn dedup_requests(
    vertex_count: usize,
    requests: &[(usize, usize, u128)],
) -> Result<(Vec<Request>, Vec<usize>), RouteError> {
    let mut input_to_rep = vec![0; requests.len()];
    let mut ordered: Vec<Request> = Vec::with_capacity(requests.len());
    for (input, &(u, v, weight)) in requests.iter().enumerate() {
        for vertex in [u, v] {
            if vertex >= vertex_count {
                return Err(RouteError::VertexOutOfRange {
                    vertex,
                    vertex_count,
                });
            }
        }
        if u == v {
            return Err(RouteError::InvalidEndpoints { request: input });
        }
        if weight == 0 {
            return Err(RouteError::ZeroRequestWeight { request: input });
        }
        let (u, v) = if u <= v { (u, v) } else { (v, u) };
        ordered.push(Request {
            u,
            v,
            weight,
            input,
        });
    }
    ordered.sort_by_key(|e| (e.u, e.v, e.weight, e.input));
    let mut reps: Vec<Request> = Vec::new();
    for request in ordered {
        let id = match reps.last() {
            Some(previous) if (previous.u, previous.v) == (request.u, request.v) => reps.len() - 1,
            _ => {
                reps.push(request);
                reps.len() - 1
            }
        };
        input_to_rep[request.input] = id;
    }
    Ok((reps, input_to_rep))
}

/// Runs Kruskal to produce the initial support forest and exact bottleneck weights.
fn build_kruskal_bottlenecks(
    vertex_count: usize,
    reps: &[Request],
) -> Result<(Vec<SupportEdge>, Vec<u128>), RouteError> {
    let mut by_weight: Vec<usize> = (0..reps.len()).collect();
    by_weight.sort_by_key(|&i| (reps[i].weight, i));
    let mut forest_dsu = Dsu::new(vertex_count);
    let mut forest = Vec::new();
    let tree_capacity = vertex_count
        .checked_mul(2)
        .ok_or(RouteError::ArithmeticOverflow)?;
    let mut children = vec![Vec::new(); tree_capacity];
    let mut merge_weight = vec![0_u128; tree_capacity];
    let mut label: Vec<usize> = (0..vertex_count).collect();
    let mut merge_count = vertex_count;
    for &i in &by_weight {
        let e = reps[i];
        let ru = forest_dsu.find(e.u);
        let rv = forest_dsu.find(e.v);
        if ru != rv {
            children[merge_count].extend([label[ru], label[rv]]);
            merge_weight[merge_count] = e.weight;
            let merged = merge_count;
            merge_count += 1;
            forest_dsu.union(ru, rv);
            label[forest_dsu.find(ru)] = merged;
            forest.push(SupportEdge {
                u: e.u,
                v: e.v,
                weight: e.weight,
                request: i,
            });
        }
    }
    children.truncate(merge_count);
    merge_weight.truncate(merge_count);
    let mut roots = Vec::new();
    for vertex in 0..vertex_count {
        let root = forest_dsu.find(vertex);
        if label[root] != usize::MAX {
            roots.push(label[root]);
            label[root] = usize::MAX;
        }
    }
    let lca = crate::kintali_quotient::MergeLca::new(&children, &roots, vertex_count);
    let bottleneck: Vec<u128> = reps
        .iter()
        .map(|edge| merge_weight[lca.lca(edge.u, edge.v)])
        .collect();
    Ok((forest, bottleneck))
}

fn partition_bands(
    reps: &[Request],
    forest: &[SupportEdge],
    bottleneck: &[u128],
    scale: u128,
) -> Result<Vec<(u128, Vec<usize>)>, RouteError> {
    let mut bands: Vec<(u128, Vec<usize>)> = Vec::new();
    let mut forest_weights: Vec<u128> = forest.iter().map(|e| e.weight).collect();
    forest_weights.sort_unstable();
    forest_weights.dedup();
    let mut cursor = 0;
    while cursor < forest_weights.len() {
        let anchor = forest_weights[cursor];
        bands.push((anchor, Vec::new()));
        let mut next = cursor + 1;
        let limit = anchor.saturating_mul(scale);
        while next < forest_weights.len() && forest_weights[next] < limit {
            next += 1;
        }
        cursor = next;
    }
    for (i, request) in reps.iter().enumerate() {
        let band = bands
            .partition_point(|&(lower, _)| lower <= bottleneck[i])
            .checked_sub(1)
            .expect("every request bottleneck is at least the minimum forest edge weight");
        if !is_set_aside(request.weight, bands[band].0, scale)? {
            bands[band].1.push(i);
        }
    }
    Ok(bands)
}

fn certify_bands(
    vertex_count: usize,
    reps: &[Request],
    forest: &[SupportEdge],
    bands: &[(u128, Vec<usize>)],
    params: &RouteParameters,
    support: &mut Vec<SupportEdge>,
    estimator_cache: &mut Option<StaticEstimator>,
) -> Result<(), RouteError> {
    let mut contracted = Dsu::new(vertex_count);
    let mut forest_cursor = 0;
    let mut root_to_label = vec![(usize::MAX, usize::MAX); vertex_count];
    let mut clone_slot = vec![(0_usize, 0_usize); reps.len()];
    let mut quotient_endpoints = vec![(0_usize, 0_usize); reps.len()];

    for (band_id, (anchor, band)) in bands.iter().enumerate() {
        if band.is_empty() {
            continue;
        }
        let cutoff = anchor / params.scale;
        while forest_cursor < forest.len() && forest[forest_cursor].weight < cutoff {
            contracted.union(forest[forest_cursor].u, forest[forest_cursor].v);
            forest_cursor += 1;
        }
        let mut labels = Vec::new();
        for &i in band {
            let mut component = [contracted.find(reps[i].u), contracted.find(reps[i].v)];
            for root in &mut component {
                if root_to_label[*root].0 != band_id {
                    root_to_label[*root] = (band_id, labels.len());
                    labels.push(*root);
                }
                *root = root_to_label[*root].1;
            }
            quotient_endpoints[i] = (component[0], component[1]);
        }
        let mut incidences = vec![(Vec::<usize>::new(), Vec::<usize>::new()); labels.len()];
        for &i in band {
            incidences[quotient_endpoints[i].0].0.push(i);
            incidences[quotient_endpoints[i].1].1.push(i);
        }
        for (outgoing, incoming) in &mut incidences {
            outgoing.sort_unstable();
            incoming.sort_unstable();
            for (direction, list) in [outgoing, incoming].into_iter().enumerate() {
                for group in list.chunks(params.slots) {
                    for (slot, &request) in group.iter().enumerate() {
                        if direction == 0 {
                            clone_slot[request].0 = slot;
                        } else {
                            clone_slot[request].1 = slot;
                        }
                    }
                }
            }
        }
        let mut batch_requests: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &i in band {
            let batch = clone_slot[i].0 * params.slots + clone_slot[i].1;
            batch_requests.entry(batch).or_default().push(i);
        }
        for ids in batch_requests.values() {
            let pairs: Vec<_> = ids.iter().map(|&i| (reps[i].u, reps[i].v)).collect();
            let values = estimate_with_cache(vertex_count, support, &pairs, estimator_cache)?;
            let mut failed = Vec::new();
            for (&i, value) in ids.iter().zip(values) {
                let threshold = params
                    .p1
                    .checked_mul(reps[i].weight)
                    .ok_or(RouteError::ArithmeticOverflow)?;
                if value > threshold {
                    failed.push((i, quotient_endpoints[i].0, quotient_endpoints[i].1));
                }
            }
            if !failed.is_empty() {
                let prev_len = support.len();
                augment_failed(labels.len(), &failed, reps, support);
                if support.len() != prev_len {
                    *estimator_cache = None;
                }
            }
        }
    }
    Ok(())
}

fn build_certificates(
    vertex_count: usize,
    reps: &[Request],
    input_to_rep: &[usize],
    support: &[SupportEdge],
    common_factor: CommonFactor,
    estimator_cache: &mut Option<StaticEstimator>,
) -> Result<RouteCertificates, RouteError> {
    // The final table groups requests by one common upper bound. Its minimum request
    // weight certifies every member, as all equal-table entries share an estimate.
    let pairs: Vec<_> = reps.iter().map(|e| (e.u, e.v)).collect();
    let estimates = estimate_with_cache(vertex_count, support, &pairs, estimator_cache)?;
    let mut groups = BTreeMap::<u128, u128>::new();
    for (i, &z) in estimates.iter().enumerate() {
        let min = groups.entry(z).or_insert(reps[i].weight);
        *min = (*min).min(reps[i].weight);
    }
    let mut dictionary: Vec<u128> = groups.values().copied().collect();
    dictionary.sort_unstable();
    dictionary.dedup();
    let mut estimate_to_index = BTreeMap::new();
    for (&estimate_val, &weight) in &groups {
        let index = dictionary
            .binary_search(&weight)
            .expect("dictionary was constructed from groups.values()");
        estimate_to_index.insert(estimate_val, index);
    }
    let rep_indices: Vec<usize> = estimates.iter().map(|z| estimate_to_index[z]).collect();
    let request_indices = input_to_rep.iter().map(|&i| rep_indices[i]).collect();
    let support_edges = support
        .iter()
        .map(|edge| CertifiedSupportEdge {
            u: edge.u,
            v: edge.v,
            weight: edge.weight,
            request_index: reps[edge.request].input,
        })
        .collect();
    Ok(RouteCertificates {
        dictionary,
        request_indices,
        support_edges,
        common_factor,
    })
}

/// Builds deterministic route certificates for positive-weight undirected requests.
///
/// Zero-weight physical edges must already have been contracted. Parallel requests are
/// retained as separate outputs; only the lightest request for an unordered pair participates.
pub(crate) fn certify_routes(
    vertex_count: usize,
    requests: &[(usize, usize, u128)],
) -> Result<RouteCertificates, RouteError> {
    let (reps, input_to_rep) = dedup_requests(vertex_count, requests)?;
    if reps.is_empty() {
        return Ok(RouteCertificates {
            dictionary: Vec::new(),
            request_indices: Vec::new(),
            support_edges: Vec::new(),
            common_factor: CommonFactor { exponent: 0 },
        });
    }

    let (forest, bottleneck) = build_kruskal_bottlenecks(vertex_count, &reps)?;
    let mut support = forest.clone();
    let params = RouteParameters::derive(vertex_count, reps.len())?;
    let bands = partition_bands(&reps, &forest, &bottleneck, params.scale)?;
    let mut estimator_cache = None;
    certify_bands(
        vertex_count,
        &reps,
        &forest,
        &bands,
        &params,
        &mut support,
        &mut estimator_cache,
    )?;
    build_certificates(
        vertex_count,
        &reps,
        &input_to_rep,
        &support,
        params.common_factor,
        &mut estimator_cache,
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::error::Error as _;

    use super::*;

    #[test]
    fn rejects_zero_requests_and_bad_vertices() {
        assert_eq!(
            certify_routes(2, &[(0, 1, 0)]),
            Err(RouteError::ZeroRequestWeight { request: 0 })
        );
        assert_eq!(
            certify_routes(2, &[(0, 2, 1)]),
            Err(RouteError::VertexOutOfRange {
                vertex: 2,
                vertex_count: 2
            })
        );
    }

    #[test]
    fn rejects_weight_arithmetic_overflow() {
        let result = certify_routes(2, &[(0, 1, u128::MAX), (0, 1, u128::MAX - 1)]);
        assert!(matches!(
            result,
            Err(RouteError::ArithmeticOverflow
                | RouteError::Estimator(EstimatorError::Quotient(
                    crate::kintali_quotient::QuotientError::ArithmeticOverflow
                )))
        ));
        if let Err(err @ RouteError::Estimator(_)) = result {
            assert!(err.source().is_some());
        }
    }

    #[test]
    fn set_aside_uses_the_inclusive_squared_scale_threshold() {
        assert!(!is_set_aside(15, 1, 4).unwrap());
        assert!(is_set_aside(16, 1, 4).unwrap());
        assert!(is_set_aside(17, 1, 4).unwrap());
        assert_eq!(
            is_set_aside(0, u128::MAX, 2),
            Err(RouteError::ArithmeticOverflow)
        );
    }

    #[test]
    fn sparse_augmentation_connects_failed_requests() {
        let reps = [
            Request {
                u: 0,
                v: 1,
                weight: 4,
                input: 0,
            },
            Request {
                u: 1,
                v: 2,
                weight: 5,
                input: 1,
            },
            Request {
                u: 2,
                v: 3,
                weight: 4,
                input: 2,
            },
            Request {
                u: 3,
                v: 0,
                weight: 5,
                input: 3,
            },
        ];
        let failed = [(0, 0, 1), (1, 1, 2), (2, 2, 3), (3, 3, 0)];
        let mut support = Vec::new();
        augment_failed(4, &failed, &reps, &mut support);

        assert_eq!(support.len(), 3);
        let unique_requests: BTreeSet<_> = support.iter().map(|edge| edge.request).collect();
        assert_eq!(unique_requests.len(), support.len());

        let mut connected = Dsu::new(4);
        for edge in support {
            connected.union(edge.u, edge.v);
        }
        for &(_, u, v) in &failed {
            assert_eq!(connected.find(u), connected.find(v));
        }
    }

    #[test]
    fn certificates_bound_every_request_route() {
        let requests = [(0, 1, 1), (1, 2, 2), (0, 2, 5), (0, 2, 8), (2, 3, 4)];
        let certificates = certify_routes(4, &requests).unwrap();
        let mut support = crate::WeightedGraph::new(4);
        for edge in &certificates.support_edges {
            support
                .add_edge(edge.u, edge.v, u64::try_from(edge.weight).unwrap())
                .unwrap();
        }
        let factor = 1_u128
            .checked_shl(certificates.common_factor.exponent)
            .unwrap();
        for (i, &(u, v, weight)) in requests.iter().enumerate() {
            let certificate = certificates.dictionary[certificates.request_indices[i]];
            assert!(certificate <= weight);
            let distance = support.shortest_paths(u).unwrap().distances[v].unwrap();
            assert!(distance <= factor * certificate);
        }
    }

    #[test]
    fn certifies_requests_across_bottleneck_bands() {
        let requests = [
            (0, 1, 1),
            (1, 2, 3),
            (0, 2, 100),
            (3, 4, 1_000),
            (4, 5, 3_000),
            (3, 5, 100_000),
        ];
        let forest = [
            SupportEdge {
                u: 0,
                v: 1,
                weight: 1,
                request: 0,
            },
            SupportEdge {
                u: 1,
                v: 2,
                weight: 3,
                request: 1,
            },
            SupportEdge {
                u: 3,
                v: 4,
                weight: 1_000,
                request: 3,
            },
            SupportEdge {
                u: 4,
                v: 5,
                weight: 3_000,
                request: 4,
            },
        ];
        estimate(6, &forest, &[(0, 2), (3, 5)]).unwrap();
        let certificates = certify_routes(6, &requests).unwrap();
        let mut support = crate::WeightedGraph::new(6);
        for edge in &certificates.support_edges {
            support
                .add_edge(edge.u, edge.v, u64::try_from(edge.weight).unwrap())
                .unwrap();
        }
        let factor = 1_u128
            .checked_shl(certificates.common_factor.exponent)
            .unwrap();
        for (i, &(u, v, weight)) in requests.iter().enumerate() {
            let certificate = certificates.dictionary[certificates.request_indices[i]];
            assert!(certificate <= weight);
            let distance = support.shortest_paths(u).unwrap().distances[v].unwrap();
            assert!(distance <= factor * certificate);
        }
    }

    #[test]
    fn handles_moderate_vertex_count_without_dense_batch_allocation() {
        let vertex_count = 64;
        let mut requests = Vec::new();
        for u in 0..vertex_count - 1 {
            requests.push((u, u + 1, (u as u128) + 1));
        }
        requests.push((0, vertex_count - 1, 500));
        let certificates = certify_routes(vertex_count, &requests).unwrap();
        assert_eq!(certificates.request_indices.len(), requests.len());
    }
}
