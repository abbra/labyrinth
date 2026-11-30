//! Extractive summarizer prototype: sentences as vertices in a `WeightedGraph`,
//! salience as multi-source distance from keyword seeds via the super-source
//! trick (one virtual vertex joined to seed sentences by zero-weight edges),
//! then greedy MMR selection to avoid redundant picks.
//!
//! Run with no argument for the embedded demo text, or pass a file path.

use std::collections::{HashMap, HashSet};
use std::io::Read;

use labyrinth::WeightedGraph;

const STOPWORDS: [&str; 30] = [
    "a", "an", "and", "are", "as", "at", "be", "but", "by", "for", "from", "has", "have", "in",
    "is", "it", "its", "of", "on", "or", "that", "the", "their", "this", "to", "was", "were",
    "which", "with", "with",
];

/// Similarity below this adds nothing; edges keep the graph connected anyway.
const SIM_SCALE: f64 = 1_000.0;
/// Seed sentences must share a top-frequency keyword.
const SEED_KEYWORDS: usize = 5;
/// Weight of similarity-dedup in MMR against salience.
const MMR_LAMBDA: f64 = 0.7;

fn sentences(text: &str) -> Vec<String> {
    // shortcut: naive splitter, "e.g." and abbreviations split too, fine for a prototype
    let mut out = Vec::new();
    let mut start = 0;
    for (i, c) in text.char_indices() {
        if ".!?".contains(c)
            && text[i + c.len_utf8()..]
                .chars()
                .next()
                .is_none_or(|next| next.is_whitespace())
        {
            let s = text[start..=i].trim();
            if !s.is_empty() {
                out.push(s.to_owned());
            }
            start = i + c.len_utf8();
        }
    }
    let tail = text[start..].trim();
    if !tail.is_empty() {
        out.push(tail.to_owned());
    }
    out
}

fn words(sentence: &str) -> Vec<String> {
    sentence
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2 && !STOPWORDS.contains(w))
        .map(str::to_owned)
        .collect()
}

fn cosine(a: &HashMap<String, u32>, b: &HashMap<String, u32>, norm_a: f64, norm_b: f64) -> f64 {
    if norm_a == 0.0 || norm_b == 0.0 {
        return 0.0;
    }
    let dot: u32 = a
        .iter()
        .filter_map(|(w, n)| b.get(w).map(|m| n * m))
        .sum();
    f64::from(dot) / (norm_a * norm_b)
}

fn summarize(text: &str, keep: usize) -> Vec<usize> {
    let sents = sentences(text);
    if sents.is_empty() {
        return Vec::new();
    }
    let bags: Vec<HashMap<String, u32>> = sents
        .iter()
        .map(|s| {
            let mut bag = HashMap::new();
            for w in words(s) {
                *bag.entry(w).or_insert(0) += 1;
            }
            bag
        })
        .collect();
    let norms: Vec<f64> = bags
        .iter()
        .map(|bag| (bag.values().map(|n| n * n).sum::<u32>() as f64).sqrt())
        .collect();

    // Pairwise similarity as inverse distance: identical sentences cost 0.
    let n = sents.len();
    let mut sim = vec![vec![0.0; n]; n];
    let mut graph = WeightedGraph::new(n + 1);
    for i in 0..n {
        for j in (i + 1)..n {
            let s = cosine(&bags[i], &bags[j], norms[i], norms[j]);
            sim[i][j] = s;
            sim[j][i] = s;
            let weight = ((1.0 - s) * SIM_SCALE) as u64;
            graph.add_edge(i, j, weight).expect("in-range vertices");
        }
    }

    // Keyword seeds: the most frequent content words pick their sentences.
    let mut freq: HashMap<&str, u32> = HashMap::new();
    for bag in &bags {
        for (w, c) in bag {
            *freq.entry(w.as_str()).or_insert(0) += c;
        }
    }
    let mut ranked: Vec<(&str, u32)> = freq.iter().map(|(w, c)| (*w, *c)).collect();
    ranked.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let keywords: HashSet<&str> =
        ranked.iter().take(SEED_KEYWORDS).map(|(w, _)| *w).collect();
    let super_source = n;
    for (i, bag) in bags.iter().enumerate() {
        if bag.keys().any(|w| keywords.contains(w.as_str())) {
            graph
                .add_edge(super_source, i, 0)
                .expect("in-range vertices");
        }
    }

    let paths = graph
        .shortest_paths(super_source)
        .expect("distance fits u128 for document-sized graphs");

    // Position+frequency prior in the spirit of SIA (Barrios et al. 2016):
    // linear position decay keeps the lead sentence competitive, and the
    // frequency term is averaged per distinct word so dense pseudo-sentences
    // (markdown tables) cannot dominate by length alone.
    let n_f = n as f64;
    let mean_freq = freq.values().map(|c| u64::from(*c)).sum::<u64>() as f64
        / freq.len().max(1) as f64;
    let max_freq = freq.values().copied().max().unwrap_or(0) as f64;
    let freq_scale = (mean_freq * max_freq).max(1.0);
    let sia: Vec<f64> = bags
        .iter()
        .enumerate()
        .map(|(i, bag)| {
            let position = (n - i) as f64 / n_f;
            let word_freq: f64 = bag
                .keys()
                .filter_map(|w| freq.get(w.as_str()))
                .map(|c| f64::from(*c))
                .sum();
            let avg_freq = word_freq / bag.len().max(1) as f64;
            position + 1.0 + avg_freq / freq_scale
        })
        .collect();
    let sia_max = sia.iter().copied().fold(0.0, f64::max).max(1e-9);
    let salience: Vec<f64> = (0..n)
        .map(|i| {
            let distance = paths.distances[i]
                .map_or(0.0, |d| 1.0 / (1.0 + d as f64 / SIM_SCALE));
            distance * (sia[i] / sia_max)
        })
        .collect();

    // Greedy MMR: pick the most salient sentence that is not a near-duplicate
    // of what is already selected.
    let mut picked: Vec<usize> = Vec::new();
    let mut score: Vec<f64> = salience.clone();
    let mut max_sim = vec![0.0_f64; n];
    for _ in 0..keep.min(n) {
        let (best, _) = score
            .iter()
            .enumerate()
            .filter(|(i, _)| !picked.contains(i))
            .max_by(|a, b| a.1.total_cmp(b.1))
            .expect("at least one unpicked candidate remains");
        picked.push(best);
        for i in 0..n {
            max_sim[i] = max_sim[i].max(sim[i][best]);
            score[i] = MMR_LAMBDA * salience[i] - (1.0 - MMR_LAMBDA) * max_sim[i];
        }
        for &p in &picked {
            score[p] = f64::NEG_INFINITY;
        }
    }
    picked.sort_unstable();
    picked
}

fn demo_text() -> &'static str {
    // Expected summary: the opening sentence, the wavefront/multi-goal sentence,
    // and the no-training claim.
    "Wavefront maze solving treats a maze as a graph and floods distance outward \
from the start until every goal is reached. The labyrinth crate implements this \
idea with a fixed-rule model whose update rules never change between mazes. \
Each cell of the maze holds one of a small set of states that encode how the \
search wave reached it. Because the rules are fixed, the solver is fully \
deterministic and needs no training data whatsoever. The crate also provides a \
transformer whose attention heads were assigned by hand rather than learned. \
Experiments show the transformer reproduces the model's shortest paths exactly \
on backtrackers and open squares up to 1024 by 1024 cells. Benchmarks compare \
eight methods including a queue BFS reference and a deterministic Kintali SSSP. \
The transformer runs about five times faster than the traditional search on \
large backtrackers. Future work plans to certify the routes with deterministic \
pivot certificates instead of random sampling."
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut text = String::new();
    match std::env::args().nth(1) {
        Some(path) => {
            std::fs::File::open(path)?.read_to_string(&mut text)?;
        }
        None => text.push_str(demo_text()),
    }
    let keep = std::env::args()
        .nth(2)
        .and_then(|k| k.parse().ok())
        .unwrap_or(3);
    let sents = sentences(&text);
    println!("sentences: {}", sents.len());
    for i in summarize(&text, keep) {
        println!("  [{i}] {}", sents[i]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_sorted_unique_with_opening_lead() {
        let text = demo_text();
        let picked = summarize(text, 3);
        assert_eq!(picked.len(), 3);
        assert!(picked.windows(2).all(|w| w[0] < w[1]), "sorted and unique");
        assert_eq!(picked[0], 0, "opening sentence leads the summary");
        assert_eq!(summarize(text, 100).len(), sentences(text).len());
        assert!(summarize(text, 1).starts_with(&[0]));
    }

    #[test]
    fn position_weighting_prefers_the_lead_on_ties() {
        // Both sentences hold top keywords (equal distance salience); only
        // the position term breaks the tie toward the document opening.
        assert_eq!(summarize("Maze alpha. Maze beta.", 1), vec![0]);
    }

    #[test]
    fn empty_and_single_sentence_edge_cases() {
        assert!(summarize("", 3).is_empty());
        assert_eq!(summarize("Only one sentence here.", 3), vec![0]);
    }
}
