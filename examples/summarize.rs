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
    "which", "with", "without",
];

/// Similarity below this adds nothing; edges keep the graph connected anyway.
const SIM_SCALE: f64 = 1_000.0;
/// Seed sentences must share a top-frequency keyword.
const SEED_KEYWORDS: usize = 5;
/// Weight of similarity-dedup in MMR against salience.
const MMR_LAMBDA: f64 = 0.7;

/// A filter style rejects text lines that are furniture, not prose. Markdown
/// is line-oriented, so filtering happens per line before sentence scanning;
/// compose styles with [`All`] and pass the result to [`summarize_with`].
trait LineFilter {
    /// `&mut self` lets a style track state (e.g. open code fences).
    fn keep(&mut self, line: &str) -> bool;
}

/// Compose filter styles: a line survives only if every filter keeps it.
struct All<'a>(Vec<&'a mut dyn LineFilter>);

impl LineFilter for All<'_> {
    fn keep(&mut self, line: &str) -> bool {
        // Every filter sees every line: a stateful style must not be skipped
        // just because an earlier one already rejected the line.
        let mut kept = true;
        for f in self.0.iter_mut() {
            kept &= f.keep(line);
        }
        kept
    }
}

/// Markdown furniture: headings, bullets, quotes, tables, thematic breaks,
/// and link-only lines.
struct MarkdownFilter;

impl LineFilter for MarkdownFilter {
    fn keep(&mut self, line: &str) -> bool {
        let line = line.trim();
        line.is_empty()
            || !(line.starts_with(['#', '>', '|', '`', '*'])
                || line.starts_with("--") // --- breaks, kramdown-rfc markers
                || line.starts_with("- ")
                || is_link_only(line))
    }
}

/// Stateful style: drop YAML/TOML front matter at the very top of a file
/// (`---` … `---` or `+++` … `+++`). The block closes at the next line that
/// starts with the opening token — also the kramdown-rfc style `--- abstract`.
/// Any other first line disables the filter for the rest of the document.
struct FrontMatterFilter {
    inside: Option<&'static str>,
    possible: bool,
}

impl Default for FrontMatterFilter {
    fn default() -> Self {
        Self { inside: None, possible: true }
    }
}

impl LineFilter for FrontMatterFilter {
    fn keep(&mut self, line: &str) -> bool {
        let line = line.trim();
        if let Some(tok) = self.inside {
            if line.starts_with(tok) {
                self.inside = None;
            }
            return false;
        }
        if !self.possible {
            return true;
        }
        if line == "---" || line == "+++" {
            self.inside = Some(if line == "---" { "---" } else { "+++" });
            false
        } else {
            self.possible = false;
            true
        }
    }
}

/// Stateful style: drop lines inside ``` fenced code blocks, including the
/// fence lines themselves.
#[derive(Default)]
struct CodeFenceFilter {
    inside: bool,
}

impl LineFilter for CodeFenceFilter {
    fn keep(&mut self, line: &str) -> bool {
        if line.trim_start().starts_with("```") {
            self.inside = !self.inside;
            return false;
        }
        !self.inside
    }
}

/// `<url>`, `[text](url)`, or a bare URL after an optional bullet: navigation.
fn is_link_only(line: &str) -> bool {
    let t = line.trim_start_matches(['-', '*', ' ', '`']);
    t.starts_with("http")
        || (t.starts_with('[') && t.contains("]("))
        || (t.starts_with('<') && t.ends_with('>'))
}

fn sentences(text: &str, filter: &mut dyn LineFilter) -> Vec<String> {
    // shortcut: naive splitter, "e.g." and abbreviations split too, fine for a prototype
    let mut out = Vec::new();
    let mut buf = String::new();
    for line in text.lines() {
        if !filter.keep(line) {
            // dropped furniture interrupts the sentence it trails
            flush(&mut buf, &mut out);
            continue;
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut rest = line;
        let mut from = 0;
        while let Some(rel) = rest[from..].find(['.', '!', '?']) {
            let end = from + rel;
            if rest[end + 1..]
                .chars()
                .next()
                .is_none_or(|next| next.is_whitespace())
            {
                buf.push_str(&rest[..=end]);
                flush(&mut buf, &mut out);
                rest = rest[end + 1..].trim_start();
                from = 0;
            } else {
                from = end + 1;
            }
        }
        if !rest.is_empty() {
            if !buf.is_empty() {
                buf.push(' ');
            }
            buf.push_str(rest);
        }
    }
    flush(&mut buf, &mut out);
    // A fragment opening with a lowercase letter is a continuation of the
    // preceding sentence: the splitter cut at a period inside inline code,
    // or furniture flushed the buffer mid-paragraph.
    let mut merged: Vec<String> = Vec::with_capacity(out.len());
    for s in out {
        let continuation =
            merged.last().is_some() && s.chars().next().is_some_and(char::is_lowercase);
        if continuation {
            let prev = merged.last_mut().unwrap();
            prev.push(' ');
            prev.push_str(&s);
        } else {
            merged.push(s);
        }
    }
    merged
}

fn flush(buf: &mut String, out: &mut Vec<String>) {
    let s = buf.trim();
    if !s.is_empty() {
        out.push(s.to_owned());
    }
    buf.clear();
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

/// Default filter chain: markdown furniture plus fenced code blocks.
fn summarize(text: &str, keep: usize) -> Vec<usize> {
    let mut front = FrontMatterFilter::default();
    let mut markdown = MarkdownFilter;
    let mut fences = CodeFenceFilter::default();
    let mut all = All(vec![
        &mut front as &mut dyn LineFilter,
        &mut markdown,
        &mut fences,
    ]);
    summarize_with(text, keep, &mut all)
}

fn summarize_with(text: &str, keep: usize, filter: &mut dyn LineFilter) -> Vec<usize> {
    let sents = sentences(text, filter);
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
    let mut front = FrontMatterFilter::default();
    let mut markdown = MarkdownFilter;
    let mut fences = CodeFenceFilter::default();
    let mut all = All(vec![
        &mut front as &mut dyn LineFilter,
        &mut markdown,
        &mut fences,
    ]);
    let sents = sentences(&text, &mut all);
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
        assert_eq!(summarize(text, 100).len(), sentences(text, &mut MarkdownFilter).len());
        assert!(summarize(text, 1).starts_with(&[0]));
    }

    #[test]
    fn position_weighting_prefers_the_lead_on_ties() {
        // Both sentences hold top keywords (equal distance salience); only
        // the position term breaks the tie toward the document opening.
        assert_eq!(summarize("Maze alpha. Maze beta.", 1), vec![0]);
    }

    #[test]
    fn filters_compose_over_markdown() {
        let text = "# Title\nProse with a period.\n- Docs: <https://example.com/>\n| a | b |\nMore prose here.";
        assert_eq!(
            sentences(text, &mut MarkdownFilter),
            vec!["Prose with a period.", "More prose here."]
        );
        // Stateful style alone: fenced blocks vanish including their content.
        let fenced = "Before.\n```bash\ncargo run --release\n```\nAfter.";
        assert_eq!(
            sentences(fenced, &mut CodeFenceFilter::default()),
            vec!["Before.", "After."]
        );
        // Front matter at the top: dropped up to the closing kramdown-rfc
        // style marker; a later --- section marker is furniture, not content.
        let rfc = "---\ntitle: Draft\nabbrev: X\n--- abstract\nThe mechanism MUST work.\n--- middle\nBody prose here.";
        let mut front = FrontMatterFilter::default();
        let mut markdown = MarkdownFilter;
        let mut all = All(vec![&mut front as &mut dyn LineFilter, &mut markdown]);
        assert_eq!(
            sentences(rfc, &mut all),
            vec!["The mechanism MUST work.", "Body prose here."]
        );
        // A --- thematic break after real content: no front matter, breaks kept
        // out by MarkdownFilter alone, document unaffected.
        let breaks = "Real prose.\n---\nMore prose.";
        assert_eq!(
            sentences(breaks, &mut MarkdownFilter),
            vec!["Real prose.", "More prose."]
        );
        // MarkdownFilter alone rejects the ``` fence lines, but composing
        // must still feed them to the stateful fence style: the code inside
        // the block has to vanish too.
        let fenced = "Before.\n```bash\ncargo run --release\n```\nAfter.";
        let mut markdown = MarkdownFilter;
        let mut fences = CodeFenceFilter::default();
        let mut all = All(vec![&mut markdown as &mut dyn LineFilter, &mut fences]);
        assert_eq!(sentences(fenced, &mut all), vec!["Before.", "After."]);
        // A custom style composed with the defaults: all must keep a line.
        struct Ban(&'static str);
        impl LineFilter for Ban {
            fn keep(&mut self, line: &str) -> bool {
                !line.contains(self.0)
            }
        }
        let mut markdown = MarkdownFilter;
        let mut ban = Ban("More");
        let mut all = All(vec![&mut markdown as &mut dyn LineFilter, &mut ban]);
        assert_eq!(
            sentences(text, &mut all),
            vec!["Prose with a period."]
        );
    }

    #[test]
    fn merges_lowercase_fragments() {
        let text = "Key derivation uses HKDF. derivation rules apply here.";
        assert_eq!(
            sentences(text, &mut MarkdownFilter),
            vec!["Key derivation uses HKDF. derivation rules apply here."]
        );
        // The first fragment has no predecessor: it stays as-is.
        let lead = "lowercase start is still a sentence.";
        assert_eq!(sentences(lead, &mut MarkdownFilter), vec![lead]);
    }

    #[test]
    fn empty_and_single_sentence_edge_cases() {
        assert!(summarize("", 3).is_empty());
        assert_eq!(summarize("Only one sentence here.", 3), vec![0]);
    }
}
