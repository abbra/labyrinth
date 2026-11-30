//! Lemma 7 quotient bands for positive-weight undirected multigraphs.

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum QuotientError {
    InvalidEndpoint { edge: usize, vertex: usize },
    NonPositiveWeight { edge: usize },
    ArithmeticOverflow,
}

impl fmt::Display for QuotientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidEndpoint { edge, vertex } => {
                write!(f, "edge {edge} has invalid endpoint {vertex}")
            }
            Self::NonPositiveWeight { edge } => write!(f, "edge {edge} has nonpositive weight"),
            Self::ArithmeticOverflow => f.write_str("quotient scaling arithmetic overflow"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QuotientEdge {
    pub(crate) u: usize,
    pub(crate) v: usize,
    pub(crate) weight: u128,
    pub(crate) edge_id: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QuotientBand {
    pub(crate) anchor: u128,
    pub(crate) vertices: usize,
    pub(crate) edges: Vec<QuotientEdge>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PairProjection {
    Identity,
    Disconnected,
    Projected { band: usize, u: usize, v: usize },
}

#[cfg(test)]
#[derive(Clone, Debug)]
pub(crate) struct QuotientBands {
    pub(crate) bands: Vec<QuotientBand>,
    pub(crate) projections: Vec<PairProjection>,
}

pub(crate) struct QuotientIndex {
    vertex_count: usize,
    component: Vec<usize>,
    lca: MergeLca,
    merge_weight: Vec<u128>,
    anchors: Vec<u128>,
    pub(crate) bands: Vec<QuotientBand>,
    band_local: Vec<Vec<usize>>,
}

impl QuotientIndex {
    pub(crate) fn project(
        &self,
        x: usize,
        y: usize,
        pair_index: usize,
    ) -> Result<PairProjection, QuotientError> {
        if x >= self.vertex_count {
            return Err(QuotientError::InvalidEndpoint {
                edge: pair_index,
                vertex: x,
            });
        }
        if y >= self.vertex_count {
            return Err(QuotientError::InvalidEndpoint {
                edge: pair_index,
                vertex: y,
            });
        }
        if x == y {
            return Ok(PairProjection::Identity);
        }
        if self.component[x] != self.component[y] {
            return Ok(PairProjection::Disconnected);
        }
        let w = self.merge_weight[self.lca.lca(x, y)];
        let band = self.anchors.partition_point(|&a| a <= w).saturating_sub(1);
        let u = self.band_local[band][x];
        let v = self.band_local[band][y];
        if u != usize::MAX && v != usize::MAX {
            Ok(PairProjection::Projected { band, u, v })
        } else {
            Ok(PairProjection::Disconnected)
        }
    }
}

#[derive(Clone, Copy)]
struct Edge {
    u: usize,
    v: usize,
    weight: u128,
    id: usize,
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

pub(super) struct MergeLca {
    first: Vec<usize>,
    euler: Vec<usize>,
    depth: Vec<usize>,
    logs: Vec<usize>,
    sparse: Vec<Vec<usize>>,
}
impl MergeLca {
    pub(super) fn new(children: &[Vec<usize>], roots: &[usize], leaves: usize) -> Self {
        let mut this = Self {
            first: vec![usize::MAX; children.len()],
            euler: Vec::new(),
            depth: Vec::new(),
            logs: Vec::new(),
            sparse: Vec::new(),
        };
        let mut stack = Vec::new();
        for &root in roots.iter().rev() {
            stack.push((root, 0usize, 0usize));
            while let Some((node, level, next)) = stack.pop() {
                if next == 0 {
                    if this.first[node] == usize::MAX {
                        this.first[node] = this.euler.len();
                    }
                    this.euler.push(node);
                    this.depth.push(level);
                }
                if next < children[node].len() {
                    if next != 0 {
                        this.euler.push(node);
                        this.depth.push(level);
                    }
                    stack.push((node, level, next + 1));
                    stack.push((children[node][next], level + 1, 0));
                } else if next != 0 {
                    this.euler.push(node);
                    this.depth.push(level);
                }
            }
        }
        this.logs = vec![0; this.euler.len() + 1];
        for i in 2..this.logs.len() {
            this.logs[i] = this.logs[i / 2] + 1;
        }
        if !this.euler.is_empty() {
            this.sparse.push((0..this.euler.len()).collect());
            let mut span = 2;
            while span <= this.euler.len() {
                let half = span / 2;
                let prev = this.sparse.last().expect("first sparse level exists");
                let mut row = Vec::with_capacity(this.euler.len() - span + 1);
                for i in 0..=this.euler.len() - span {
                    let a = prev[i];
                    let b = prev[i + half];
                    row.push(if this.depth[a] <= this.depth[b] { a } else { b });
                }
                this.sparse.push(row);
                span *= 2;
            }
        }
        let _ = leaves;
        this
    }
    pub(super) fn lca(&self, a: usize, b: usize) -> usize {
        let (left, right) = if self.first[a] <= self.first[b] {
            (self.first[a], self.first[b])
        } else {
            (self.first[b], self.first[a])
        };
        let len = right - left + 1;
        let k = self.logs[len];
        let x = self.sparse[k][left];
        let y = self.sparse[k][right + 1 - (1 << k)];
        if self.depth[x] <= self.depth[y] {
            self.euler[x]
        } else {
            self.euler[y]
        }
    }
}

/// Builds minimum-spanning-forest bottleneck bands as a reusable projection index.
pub(crate) fn build_quotient_index(
    vertex_count: usize,
    edges: &[(usize, usize, u128)],
) -> Result<QuotientIndex, QuotientError> {
    let mut sorted = Vec::with_capacity(edges.len());
    for (id, &(u, v, weight)) in edges.iter().enumerate() {
        if u >= vertex_count {
            return Err(QuotientError::InvalidEndpoint {
                edge: id,
                vertex: u,
            });
        }
        if v >= vertex_count {
            return Err(QuotientError::InvalidEndpoint {
                edge: id,
                vertex: v,
            });
        }
        if weight == 0 {
            return Err(QuotientError::NonPositiveWeight { edge: id });
        }
        sorted.push(Edge { u, v, weight, id });
    }
    sorted.sort_by_key(|e| (e.weight, e.id));
    let scale = (4usize.saturating_mul(vertex_count.max(1)))
        .checked_next_power_of_two()
        .ok_or(QuotientError::ArithmeticOverflow)? as u128;
    let lower_scale = scale
        .checked_mul(scale)
        .ok_or(QuotientError::ArithmeticOverflow)?;
    let mut dsu = Dsu::new(vertex_count);
    let mut children = vec![Vec::new(); vertex_count.saturating_mul(2)];
    let mut label = (0..vertex_count).collect::<Vec<_>>();
    let mut forest = Vec::with_capacity(vertex_count.saturating_sub(1));
    let mut merge_weight = vec![0u128; vertex_count.saturating_mul(2)];
    let mut next_node = vertex_count;
    for edge in &sorted {
        let ru = dsu.find(edge.u);
        let rv = dsu.find(edge.v);
        if ru != rv {
            let (a, b) = (label[ru], label[rv]);
            children[next_node].extend([a, b]);
            merge_weight[next_node] = edge.weight;
            let merged = next_node;
            next_node += 1;
            dsu.union(ru, rv);
            let root = dsu.find(ru);
            label[root] = merged;
            forest.push(*edge);
        }
    }
    children.truncate(next_node);
    merge_weight.truncate(next_node);
    let mut roots = Vec::new();
    let mut component = vec![0; vertex_count];
    for (v, slot) in component.iter_mut().enumerate() {
        let r = dsu.find(v);
        *slot = r;
        if label[r] != usize::MAX {
            roots.push(label[r]);
            label[r] = usize::MAX;
        }
    }
    roots.sort_unstable();
    let lca = MergeLca::new(&children, &roots, vertex_count);
    let mut anchors = Vec::new();
    let mut at = 0;
    while at < forest.len() {
        let anchor = forest[at].weight;
        anchors.push(anchor);
        let upper = anchor
            .checked_mul(scale)
            .ok_or(QuotientError::ArithmeticOverflow)?;
        while at < forest.len() && forest[at].weight < upper {
            at += 1;
        }
    }
    let mut bands = Vec::with_capacity(anchors.len());
    let mut band_local = Vec::with_capacity(anchors.len());
    let mut forest_cursor = 0;
    let mut connected = Dsu::new(vertex_count);
    for &anchor in &anchors {
        let cutoff = anchor / lower_scale;
        while forest_cursor < forest.len() && forest[forest_cursor].weight < cutoff {
            connected.union(forest[forest_cursor].u, forest[forest_cursor].v);
            forest_cursor += 1;
        }
        let upper = anchor
            .checked_mul(lower_scale)
            .ok_or(QuotientError::ArithmeticOverflow)?;
        let low = sorted.partition_point(|e| e.weight < cutoff);
        let mut edge_cursor = low;
        let mut local = vec![usize::MAX; vertex_count];
        let mut component_roots = Vec::new();
        let mut output_edges = Vec::new();
        while edge_cursor < sorted.len() && sorted[edge_cursor].weight <= upper {
            let edge = sorted[edge_cursor];
            edge_cursor += 1;
            let ru = connected.find(edge.u);
            let rv = connected.find(edge.v);
            if ru != rv {
                let u = if local[ru] == usize::MAX {
                    let id = component_roots.len();
                    local[ru] = id;
                    component_roots.push(ru);
                    id
                } else {
                    local[ru]
                };
                let v = if local[rv] == usize::MAX {
                    let id = component_roots.len();
                    local[rv] = id;
                    component_roots.push(rv);
                    id
                } else {
                    local[rv]
                };
                output_edges.push(QuotientEdge {
                    u,
                    v,
                    weight: edge.weight,
                    edge_id: edge.id,
                });
            }
        }
        let mut vertex_to_local = vec![usize::MAX; vertex_count];
        for (v, slot) in vertex_to_local.iter_mut().enumerate() {
            *slot = local[connected.find(v)];
        }
        band_local.push(vertex_to_local);
        bands.push(QuotientBand {
            anchor,
            vertices: component_roots.len(),
            edges: output_edges,
        });
    }
    Ok(QuotientIndex {
        vertex_count,
        component,
        lca,
        merge_weight,
        anchors,
        bands,
        band_local,
    })
}

/// Builds minimum-spanning-forest bottleneck bands and projects endpoint pairs.
#[cfg(test)]
pub(crate) fn build_quotients(
    vertex_count: usize,
    edges: &[(usize, usize, u128)],
    pairs: &[(usize, usize)],
) -> Result<QuotientBands, QuotientError> {
    let index = build_quotient_index(vertex_count, edges)?;
    let mut projections = Vec::with_capacity(pairs.len());
    for (i, &(x, y)) in pairs.iter().enumerate() {
        projections.push(index.project(x, y, i)?);
    }
    Ok(QuotientBands {
        bands: index.bands,
        projections,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merge_lca_returns_the_first_shared_merge() {
        let children = vec![
            vec![],
            vec![],
            vec![],
            vec![],
            vec![0, 1],
            vec![4, 2],
            vec![5, 3],
        ];
        let lca = MergeLca::new(&children, &[6], 4);
        assert_eq!(lca.lca(0, 1), 4);
        assert_eq!(lca.lca(0, 2), 5);
        assert_eq!(lca.lca(2, 3), 6);
    }
    fn distances(n: usize, edges: &[(usize, usize, u128)], source: usize) -> Vec<u128> {
        let mut d = vec![u128::MAX; n];
        d[source] = 0;
        for _ in 0..n {
            let mut changed = false;
            for &(u, v, w) in edges {
                for (a, b) in [(u, v), (v, u)] {
                    if d[a] != u128::MAX && d[a] + w < d[b] {
                        d[b] = d[a] + w;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        d
    }
    #[test]
    fn projects_and_lifts_parallel_edge_pairs() {
        let e = [(0, 1, 1), (0, 1, 2), (1, 2, 3), (2, 3, 4), (0, 3, 20)];
        let q = build_quotients(4, &e, &[(0, 3), (0, 2), (1, 1)]).expect("valid graph");
        for (i, &(s, t)) in [(0, 3), (0, 2)].iter().enumerate() {
            let PairProjection::Projected { band, u, v } = q.projections[i] else {
                panic!("connected pair must project");
            };
            let band = &q.bands[band];
            let qe: Vec<_> = band.edges.iter().map(|e| (e.u, e.v, e.weight)).collect();
            let da = distances(band.vertices, &qe, u)[v];
            let d = distances(4, &e, s)[t];
            assert!(da != u128::MAX && band.anchor.checked_mul(da).unwrap() <= d);
            assert!(d <= da + band.anchor);
            assert!(da < band.anchor * 16 * 16);
        }
        assert_eq!(q.projections[2], PairProjection::Identity);
    }
    #[test]
    fn distinguishes_disconnection_and_validates() {
        assert_eq!(
            build_quotients(3, &[(0, 1, 2)], &[(0, 2)])
                .expect("valid graph")
                .projections,
            [PairProjection::Disconnected]
        );
        assert!(matches!(
            build_quotients(2, &[(0, 1, 0)], &[]),
            Err(QuotientError::NonPositiveWeight { .. })
        ));
    }
}
