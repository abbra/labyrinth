# Extractive Summarizer Example

`examples/summarize.rs` is a small prototype that builds an extractive
summary of a text from its own content. It is an example, not a library
feature: it lives under `examples/`, uses only `labyrinth::WeightedGraph`
and the standard library, and is not covered by the release test suite.
The Rust examples do not run with `cargo test`; build and run it directly:

```bash
cargo run --release --example summarize            # embedded demo text
cargo run --release --example summarize README.md  # a file path
cargo run --release --example summarize README.md 5   # keep five sentences
```

The command prints the sentence count and the kept sentences with their
indexes.

## How it works

1. **Sentence splitting.** Text is split into sentences, then filtered.
   Filters are `LineFilter` styles applied per line before sentence scanning,
   composable with `All`. The default chain is `MarkdownFilter` (drops
   headings, bullets, quote lines, tables, thematic breaks, link-only lines
   and backtick lines), `FrontMatterFilter` (drops YAML/TOML front matter
   at the top of the file, closing at the next line starting with the opening
   token) and `CodeFenceFilter` (drops fenced code blocks, fence lines
   included). Dropped furniture interrupts the sentence it trails; a
   fragment opening with a lowercase letter is merged back into the previous
   sentence.
2. **Bags and graph.** Each sentence becomes a word-count bag (words over
   two characters, stopwords removed). Pairwise cosine similarity is
   stored as a distance `(1 - s) * 1_000` on a `WeightedGraph`, so identical
   sentences cost 0.
3. **Seeds and distance salience.** The five most frequent content words
   pick their sentences as seeds; a virtual super-source vertex joins the
   seeds by zero-weight edges. `shortest_paths(super_source)` then gives each
   sentence a distance — nearer to a seed means more salient.
4. **Position prior.** Salience is multiplied by a position-plus-frequency
   prior (in the spirit of SIA): a linear position-decay term keeps the
   opening competitive, and the frequency term is averaged per distinct word
   so dense lines do not dominate by length alone.
5. **Greedy MMR.** Sentences are picked by `MMR_LAMBDA * salience - (1 -
   MMR_LAMBDA) * max_similarity_to_picked` (`MMR_LAMBDA = 0.7`), which favors
   salient sentences that are not near-duplicates of what is already
   selected. Picks are sorted by index.

## Caveats

- The splitter is naive: abbreviations and inline code can split a sentence
  early. It is fine for a prototype and is marked as such.
- The algorithm is deterministic (sorted keyword ranking, stable greedy
  order) but is not a production summarizer; treat its output as a
  sketch of the approach.
- The demo text inside `examples/summarize.rs` documents the expected
  summary in a comment.
