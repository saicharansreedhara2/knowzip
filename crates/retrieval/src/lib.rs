//! Retrieval over a KnowZIP catalog. Currently lexical (FTS5/BM25); vector
//! search, structured retrieval, and fusion are added in later slices.

#![forbid(unsafe_code)]

mod router;
mod structured;
pub use router::{route, Plan, QueryKind};
pub use structured::{competing_facts, entities_in_query, entity_search, summaries_for_query, CompetingFacts, EntityRef};

use knowzip_knowledge::{row_to_chunk, Catalog, CatalogError, Chunk};

#[derive(Debug, Clone)]
pub struct Hit {
    pub chunk: Chunk,
    /// Higher is better (negated BM25). Only comparable within one query.
    pub score: f64,
    /// Matching excerpt with `[` `]` around matched terms.
    pub snippet: String,
    /// Which rankers returned this chunk (`FOUND_*` bits).
    pub found_by: u8,
}

pub const FOUND_KEYWORD: u8 = 1;
pub const FOUND_VECTOR: u8 = 2;
pub const FOUND_PARAGRAPH: u8 = 4;
pub const FOUND_ENTITY: u8 = 8;

#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
}

/// Very common English words dropped from keyword queries: with an OR query
/// they would otherwise dominate BM25 ranking in small archives. Other
/// languages pass through unchanged (the vector side covers them).
const STOPWORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "can", "do", "does", "for", "from", "how", "i",
    "if", "in", "is", "it", "me", "my", "of", "on", "or", "that", "the", "their", "there", "this",
    "to", "was", "we", "were", "what", "when", "where", "which", "who", "why", "will", "with", "you",
];

/// Split a query into word tokens. The tail of a contraction or possessive
/// ("Jerry's" -> "Jerry", "don't" -> "don") is dropped: the lone "s" or "t"
/// matches almost every passage and made unrelated text look relevant.
fn query_tokens(input: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut prev_apostrophe = false;
    for piece in input.split_inclusive(|c: char| !c.is_alphanumeric()) {
        let word = piece.trim_end_matches(|c: char| !c.is_alphanumeric());
        let sep = &piece[word.len()..];
        if !word.is_empty() {
            let lower = word.to_lowercase();
            let tail = prev_apostrophe && matches!(lower.as_str(), "s" | "t" | "d" | "m" | "ll" | "re" | "ve");
            if tail && lower == "t" && out.last().is_some_and(|w: &&str| w.len() <= 6 && w.to_lowercase().ends_with('n')) {
                // "don't": the "don" left behind would match the name Don.
                out.pop();
            }
            if !tail {
                out.push(word);
            }
        }
        prev_apostrophe = matches!(sep, "'" | "\u{2019}");
    }
    out
}

/// Lowercased query terms that carry meaning (stopwords removed unless that
/// would leave nothing).
pub fn content_terms(input: &str) -> Vec<String> {
    let tokens: Vec<String> = query_tokens(input).into_iter().map(str::to_lowercase).collect();
    let content: Vec<String> = tokens.iter().filter(|t| !STOPWORDS.contains(&t.as_str())).cloned().collect();
    let mut chosen = if content.is_empty() { tokens } else { content };
    chosen.sort();
    chosen.dedup();
    chosen
}

/// A readable excerpt of `text` of at most `max` characters, positioned on the
/// densest cluster of the query's words instead of always the start, so what
/// is shown is the part that matched. Whitespace is collapsed; an ellipsis
/// marks a cut.
pub fn excerpt(text: &str, question: &str, max: usize) -> String {
    let flat: Vec<char> = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    if flat.len() <= max {
        return flat.into_iter().collect();
    }
    let terms = content_terms(question);
    // Word start offsets (in chars) of every matching word.
    let mut hits: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < flat.len() {
        if flat[i].is_alphanumeric() {
            let start = i;
            while i < flat.len() && flat[i].is_alphanumeric() {
                i += 1;
            }
            let w: String = flat[start..i].iter().collect::<String>().to_lowercase();
            if terms.contains(&w) {
                hits.push(start);
            }
        } else {
            i += 1;
        }
    }
    // Window start that covers the most matching words.
    let mut best = (0usize, 0usize);
    let mut j = 0;
    for (k, &h) in hits.iter().enumerate() {
        while hits[j] + max < h {
            j += 1;
        }
        if k - j + 1 > best.1 {
            best = (hits[j], k - j + 1);
        }
    }
    let mut start = if best.1 == 0 { 0 } else { best.0.saturating_sub(max / 8) };
    start = start.min(flat.len() - max);
    // Begin at a word boundary, but never walk far or past the first match (text with few spaces).
    let mut steps = 0;
    while start > 0 && start < flat.len() && flat[start - 1] != ' ' && steps < 20 && (best.1 == 0 || start < best.0) {
        start += 1;
        steps += 1;
    }
    let end = (start + max).min(flat.len());
    let body: String = flat[start..end].iter().collect();
    format!("{}{}{}", if start > 0 { "…" } else { "" }, body.trim(), if end < flat.len() { "…" } else { "" })
}

/// Fraction of `terms` that occur as whole words in `text`.
pub fn term_coverage(terms: &[String], text: &str) -> f64 {
    if terms.is_empty() {
        return 0.0;
    }
    let words: std::collections::HashSet<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_lowercase)
        .collect();
    terms.iter().filter(|t| words.contains(*t)).count() as f64 / terms.len() as f64
}

/// Turn free text into a safe FTS5 query: each alphanumeric token is quoted
/// (so user input can never be parsed as FTS syntax) and OR-ed together.
/// Stopwords are dropped unless the query consists only of stopwords.
/// Split a query into its "quoted phrases" (as lowercase words, split exactly as the index
/// splits text, so "don't stop" is `don`, `t`, `stop`) and the loose text around them.
/// An unclosed quote counts as ordinary words.
fn split_phrases(input: &str) -> (Vec<Vec<String>>, String) {
    let words = |p: &str| -> Vec<String> { p.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).map(str::to_lowercase).collect() };
    let mut phrases: Vec<Vec<String>> = Vec::new();
    let mut loose = String::new();
    let mut open: Option<String> = None;
    for c in input.chars() {
        match (c, &mut open) {
            ('"' | '\u{201c}' | '\u{201d}', None) => open = Some(String::new()),
            ('"' | '\u{201c}' | '\u{201d}', Some(_)) => {
                if let Some(p) = open.take() {
                    let w = words(&p);
                    if !w.is_empty() {
                        phrases.push(w);
                    }
                    loose.push(' ');
                }
            }
            (c, Some(p)) => p.push(c),
            (c, None) => loose.push(c),
        }
    }
    if let Some(p) = open {
        loose.push(' ');
        loose.push_str(&p);
    }
    (phrases, loose)
}

/// The phrases the person put in quotes.
pub fn quoted_phrases(query: &str) -> Vec<Vec<String>> {
    split_phrases(query).0
}

/// Whether `text` has the words of `phrase` next to each other, in order, ignoring case and punctuation.
pub fn contains_phrase(text: &str, phrase: &[String]) -> bool {
    if phrase.is_empty() {
        return true;
    }
    let words: Vec<String> = text.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).map(str::to_lowercase).collect();
    words.windows(phrase.len()).any(|w| w == phrase)
}

/// The last step of every search mode: keep only passages that contain each quoted phrase
/// (the vector and entity searches know nothing about quotes), drop repeats of the same text,
/// and cut to `limit`.
pub fn finish_hits(hits: Vec<Hit>, query: &str, limit: usize) -> Vec<Hit> {
    let phrases = quoted_phrases(query);
    let hits: Vec<Hit> = if phrases.is_empty() { hits } else { hits.into_iter().filter(|h| phrases.iter().all(|p| contains_phrase(&h.chunk.text, p))).collect() };
    let mut out = drop_repeats(hits);
    out.truncate(limit);
    out
}

/// More than `limit` to fetch, so that removing repeats and non-matches still leaves `limit` results.
fn overfetch(limit: usize) -> usize {
    limit + limit / 2 + 2
}

pub fn build_fts_query(input: &str) -> Option<String> {
    let (phrases, loose) = split_phrases(input);
    let phrases: Vec<String> = phrases.iter().map(|w| format!("\"{}\"", w.join(" "))).collect();
    let tokens: Vec<&str> = query_tokens(&loose);
    let content: Vec<&str> =
        tokens.iter().copied().filter(|t| !STOPWORDS.contains(&t.to_lowercase().as_str())).collect();
    // Stopwords are kept only when nothing else (not even a phrase) would be left.
    let chosen = if content.is_empty() && phrases.is_empty() { tokens } else { content };
    let terms: Vec<String> = chosen.iter().map(|t| format!("\"{t}\"")).collect();
    match (phrases.is_empty(), terms.is_empty()) {
        (true, true) => None,
        (true, false) => Some(terms.join(" OR ")),
        (false, true) => Some(phrases.join(" AND ")),
        // The phrases are required; the other words only rank (a passage with the phrase but
        // without the other words still matches, and ranks lower).
        (false, false) => Some(format!("{} AND ({} OR {})", phrases.join(" AND "), terms.join(" OR "), phrases.join(" OR "))),
    }
}

pub fn fts_search(catalog: &Catalog, query: &str, limit: usize) -> Result<Vec<Hit>, SearchError> {
    let Some(q) = build_fts_query(query) else {
        return Ok(vec![]);
    };
    let mut st = catalog.connection().prepare(
        "SELECT c.id, f.path, c.location, c.heading, c.text, c.hash, c.byte_start, c.byte_end,
                bm25(chunks_fts), snippet(chunks_fts, 0, '[', ']', '…', 24)
         FROM chunks_fts
         JOIN chunks c ON c.id = chunks_fts.rowid
         JOIN files f ON f.id = c.file_id
         WHERE chunks_fts MATCH ?1
         ORDER BY bm25(chunks_fts) LIMIT ?2",
    )?;
    let mut rows = st.query(rusqlite::params![q, overfetch(limit) as i64])?;
    let mut hits = Vec::new();
    while let Some(r) = rows.next()? {
        hits.push(Hit {
            chunk: row_to_chunk(r)?,
            score: -r.get::<_, f64>(8)?,
            snippet: r.get(9)?,
            found_by: FOUND_KEYWORD,
        });
    }
    Ok(finish_hits(hits, query, limit))
}

// ---------------------------------------------------------------- vectors

use std::{collections::HashMap, path::Path};

use knowzip_archive::{read_entry, Limits};
use knowzip_knowledge::{Embedder, EmbeddingInfo, Manifest, VectorError, VectorStore, MANIFEST_PATH, VECTORS_PATH};

#[derive(Debug, thiserror::Error)]
pub enum VectorSearchError {
    #[error(transparent)]
    Archive(#[from] knowzip_archive::Error),
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    #[error(transparent)]
    Vector(#[from] VectorError),
    #[error("archive has no embeddings")]
    NoEmbeddings,
    #[error("archive was embedded with {archive} but the active model is {active}; reindex or switch models")]
    ModelMismatch { archive: String, active: String },
    #[error("embedding failed: {0}")]
    Embed(String),
    #[error("manifest error: {0}")]
    Manifest(String),
}

/// Vector search over an archive's stored embeddings, bound to the embedder
/// that must be used for queries (same model and weights).
pub struct VectorSearcher<'e> {
    store: std::sync::Arc<VectorStore>,
    embedder: &'e dyn Embedder,
}

fn describe(i: &EmbeddingInfo) -> String {
    format!("{} ({}, {}d)", i.model, i.revision, i.dimensions)
}

impl<'e> VectorSearcher<'e> {
    pub fn open(archive: &Path, limits: &Limits, embedder: &'e dyn Embedder) -> Result<Self, VectorSearchError> {
        let manifest = Manifest::from_slice(&read_entry(archive, MANIFEST_PATH, &limits.with_max_entry_size(knowzip_knowledge::MAX_MANIFEST_BYTES))?)
            .map_err(|e| VectorSearchError::Manifest(e.to_string()))?;
        let want = manifest.embedding.ok_or(VectorSearchError::NoEmbeddings)?;
        let have = embedder.info();
        if !want.is_compatible_with(&have) {
            return Err(VectorSearchError::ModelMismatch { archive: describe(&want), active: describe(&have) });
        }
        let store = VectorStore::from_bytes(&read_entry(archive, VECTORS_PATH, &limits.with_max_entry_size(knowzip_knowledge::MAX_VECTOR_BYTES))?)?;
        if store.dims() != want.dimensions as usize {
            return Err(VectorSearchError::Vector(VectorError::Dimensions {
                expected: want.dimensions as usize,
                got: store.dims(),
            }));
        }
        Ok(Self { store: std::sync::Arc::new(store), embedder })
    }

    /// Reuse an already loaded vector store (e.g. cached for an open archive).
    pub fn with_store(store: std::sync::Arc<VectorStore>, embedder: &'e dyn Embedder) -> Self {
        Self { store, embedder }
    }

    pub fn store(&self) -> std::sync::Arc<VectorStore> {
        self.store.clone()
    }

    fn to_hits(&self, catalog: &Catalog, query: &str, ranked: Vec<(i64, f32)>, found_by: u8) -> Result<Vec<Hit>, VectorSearchError> {
        let mut hits = Vec::new();
        for (id, score) in ranked {
            // Ids come from untrusted metadata: a dangling id is skipped, never trusted.
            if let Some(chunk) = catalog.get_chunk(id)? {
                // Show the part of the passage that shares words with the query, not always its start.
                let snippet = excerpt(&chunk.text, query, 200);
                hits.push(Hit { chunk, score: score as f64, snippet, found_by });
            }
        }
        Ok(hits)
    }

    /// Whole-chunk ranking and paragraph-level ranking, kept separate so a
    /// caller can fuse them. The second list is empty if the archive has no
    /// paragraph vectors.
    pub fn search_lists(&self, catalog: &Catalog, query: &str, limit: usize) -> Result<(Vec<Hit>, Vec<Hit>), VectorSearchError> {
        if query.trim().is_empty() {
            return Ok((vec![], vec![]));
        }
        let q = self.embedder.embed_query(query).map_err(|e| VectorSearchError::Embed(e.0))?;
        let (whole, para) = self.store.search_split(&q, limit)?;
        Ok((self.to_hits(catalog, query, whole, FOUND_VECTOR)?, self.to_hits(catalog, query, para, FOUND_PARAGRAPH)?))
    }

    /// Best vector match per chunk (whole-chunk or any paragraph vector).
    pub fn search(&self, catalog: &Catalog, query: &str, limit: usize) -> Result<Vec<Hit>, VectorSearchError> {
        if query.trim().is_empty() {
            return Ok(vec![]);
        }
        let q = self.embedder.embed_query(query).map_err(|e| VectorSearchError::Embed(e.0))?;
        let ranked = self.store.search(&q, overfetch(limit))?;
        Ok(finish_hits(self.to_hits(catalog, query, ranked, FOUND_VECTOR)?, query, limit))
    }
}

/// Reciprocal Rank Fusion over ranked lists (rank-based, so BM25 and cosine
/// scores need no calibration). A chunk's fused score is the sum of
/// `weight / (k + rank)` across the lists that returned it.
pub fn weighted_rrf(lists: &[(&[Hit], f64)], k: f64, limit: usize) -> Vec<Hit> {
    let mut fused: HashMap<i64, (f64, Hit)> = HashMap::new();
    for (list, weight) in lists {
        for (rank, hit) in list.iter().enumerate() {
            let add = weight / (k + rank as f64 + 1.0);
            fused
                .entry(hit.chunk.id)
                .and_modify(|(s, existing)| {
                    *s += add;
                    existing.found_by |= hit.found_by;
                    // Prefer the lexical snippet: it highlights matched terms.
                    if hit.snippet.contains('[') && !existing.snippet.contains('[') {
                        existing.snippet = hit.snippet.clone();
                    }
                })
                .or_insert((add, hit.clone()));
        }
    }
    let mut out: Vec<Hit> = fused
        .into_values()
        .map(|(score, mut h)| {
            h.score = score;
            h
        })
        .collect();
    out.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.chunk.id.cmp(&b.chunk.id)));
    out.truncate(limit);
    out
}

/// Equal-weight RRF.
pub fn reciprocal_rank_fusion(lists: &[Vec<Hit>], k: f64, limit: usize) -> Vec<Hit> {
    let weighted: Vec<(&[Hit], f64)> = lists.iter().map(|l| (l.as_slice(), 1.0)).collect();
    weighted_rrf(&weighted, k, limit)
}

/// Fusion weights for [`hybrid_search_weighted`].
#[derive(Debug, Clone, Copy)]
pub struct Weights {
    pub lexical: f64,
    pub vector: f64,
    /// Keyword hits enter the fusion only if they contain at least this
    /// fraction of the query's content terms. Stops one common word from
    /// promoting a chunk (and a whole language) over the semantic match.
    pub min_coverage: f64,
    /// Weight of the paragraph-level vector ranking (0 disables it; it is
    /// empty anyway if the archive has no paragraph vectors).
    pub paragraph: f64,
    /// RRF rank constant: smaller values make the top ranks count for more.
    pub rrf_k: f64,
    /// Weight of entity/relationship retrieval (0 disables it). Off by default;
    /// the router turns it on for relationship questions.
    pub entity: f64,
}

impl Default for Weights {
    fn default() -> Self {
        Self { lexical: 1.0, vector: 1.0, min_coverage: 0.0, paragraph: 0.0, rrf_k: 10.0, entity: 0.0 }
    }
}

/// Lexical + vector retrieval fused with RRF (k = 60) and equal weights.
pub fn hybrid_search(
    catalog: &Catalog,
    vectors: Option<&VectorSearcher<'_>>,
    query: &str,
    limit: usize,
) -> Result<Vec<Hit>, VectorSearchError> {
    hybrid_search_weighted(catalog, vectors, query, limit, Weights::default())
}

/// Drop a hit whose text repeats an earlier hit's in the same file (the same
/// article listed twice in a dataset). The row number in front of a table row
/// is ignored, since that is the only thing that differs.
fn drop_repeats(hits: Vec<Hit>) -> Vec<Hit> {
    let mut seen = std::collections::HashSet::new();
    hits.into_iter()
        .filter(|h| {
            let t = h.chunk.text.as_str();
            let body = t.strip_prefix("Row ").and_then(|r| r.split_once(": ")).filter(|(n, _)| n.bytes().all(|b| b.is_ascii_digit())).map_or(t, |(_, b)| b);
            seen.insert((h.chunk.path.clone(), body.to_string()))
        })
        .collect()
}

pub fn hybrid_search_weighted(
    catalog: &Catalog,
    vectors: Option<&VectorSearcher<'_>>,
    query: &str,
    limit: usize,
    weights: Weights,
) -> Result<Vec<Hit>, VectorSearchError> {
    Ok(finish_hits(hybrid_search_inner(catalog, vectors, query, overfetch(limit), weights)?, query, limit))
}

fn hybrid_search_inner(
    catalog: &Catalog,
    vectors: Option<&VectorSearcher<'_>>,
    query: &str,
    limit: usize,
    weights: Weights,
) -> Result<Vec<Hit>, VectorSearchError> {
    let pool = (limit * 4).max(20);
    let lexical = fts_search(catalog, query, pool).map_err(|e| match e {
        SearchError::Catalog(c) => VectorSearchError::Catalog(c),
        SearchError::Sql(s) => VectorSearchError::Catalog(s.into()),
    })?;
    let entity_hits = if weights.entity > 0.0 {
        entity_search(catalog, query, pool).map_err(|e| match e {
            SearchError::Catalog(c) => VectorSearchError::Catalog(c),
            SearchError::Sql(s) => VectorSearchError::Catalog(s.into()),
        })?
    } else {
        vec![]
    };
    let Some(v) = vectors else {
        if entity_hits.is_empty() {
            return Ok(lexical.into_iter().take(limit).collect());
        }
        return Ok(weighted_rrf(&[(&lexical, weights.lexical), (&entity_hits, weights.entity)], weights.rrf_k, limit));
    };
    let (whole, para) = v.search_lists(catalog, query, pool)?;
    // The vector and paragraph lists know nothing about quotes: keep only what contains each phrase.
    let phrases = quoted_phrases(query);
    let only_phrases = |hits: Vec<Hit>| -> Vec<Hit> { if phrases.is_empty() { hits } else { hits.into_iter().filter(|h| phrases.iter().all(|p| contains_phrase(&h.chunk.text, p))).collect() } };
    let (whole, para) = (only_phrases(whole), only_phrases(para));
    let entity_hits = only_phrases(entity_hits);
    let lexical: Vec<Hit> = if weights.min_coverage > 0.0 {
        let terms = content_terms(query);
        lexical
            .into_iter()
            .filter(|h| term_coverage(&terms, &h.chunk.text) + 1e-9 >= weights.min_coverage)
            .collect()
    } else {
        lexical
    };
    let mut lists: Vec<(&[Hit], f64)> = vec![(&lexical, weights.lexical), (&whole, weights.vector)];
    if weights.paragraph > 0.0 {
        lists.push((&para, weights.paragraph));
    }
    if !entity_hits.is_empty() {
        lists.push((&entity_hits, weights.entity));
    }
    let fused = weighted_rrf(&lists, weights.rrf_k, limit);
    Ok(fused)
}

#[cfg(test)]
mod tests {
    use super::build_fts_query;

    #[test]
    fn stopwords_dropped_unless_query_is_only_stopwords() {
        assert_eq!(build_fts_query("What is the budget?").unwrap(), "\"budget\"");
        assert_eq!(build_fts_query("to be or not to be").unwrap(), "\"not\"");
        assert_eq!(build_fts_query("the who").unwrap(), "\"the\" OR \"who\"");
        assert_eq!(build_fts_query("Wie hoch ist das Budget").unwrap(), "\"Wie\" OR \"hoch\" OR \"ist\" OR \"das\" OR \"Budget\"");
        assert!(build_fts_query("  ?! ").is_none());
        assert_eq!(super::content_terms("The Budget, the budget!"), ["budget"]);
        let t = super::content_terms("annual leave days");
        assert_eq!(super::term_coverage(&t, "27 days of annual leave"), 1.0);
        assert!((super::term_coverage(&t, "Annual vacation days") - 2.0 / 3.0).abs() < 1e-9);
        assert_eq!(super::term_coverage(&[], "x"), 0.0);
        // hostile FTS syntax: operators are stopwords or end up quoted, never parsed
        assert_eq!(build_fts_query("a\" OR NEAR(").unwrap(), "\"NEAR\"");
    }
}

#[cfg(test)]
mod query_token_tests {
    use super::*;

    #[test]
    fn possessive_and_contraction_tails_are_dropped() {
        assert_eq!(content_terms("What is the name of Jerry's dog?"), vec!["dog", "jerry", "name"]);
        assert_eq!(query_tokens("don't stop"), vec!["stop"]);
        assert_eq!(query_tokens("Don Draper"), vec!["Don", "Draper"]);
        assert_eq!(query_tokens("Jerry\u{2019}s"), vec!["Jerry"]);
        // A single letter that is not after an apostrophe is kept (vitamin C, X-ray).
        assert_eq!(query_tokens("vitamin C"), vec!["vitamin", "C"]);
        assert_eq!(query_tokens("it's 's"), vec!["it"]);
    }
}

#[cfg(test)]
mod phrase_tests {
    use super::*;

    #[test]
    fn quoted_text_becomes_a_phrase() {
        assert_eq!(build_fts_query("soup nazi").unwrap(), "\"soup\" OR \"nazi\"");
        assert_eq!(build_fts_query("\"no soup for you\"").unwrap(), "\"no soup for you\"");
        assert_eq!(build_fts_query("\u{201c}no soup\u{201d} nazi").unwrap(), "\"no soup\" AND (\"nazi\" OR \"no soup\")");
        assert_eq!(build_fts_query("\"don't stop\"").unwrap(), "\"don t stop\"");
        // unclosed quote, empty quotes, only quotes
        assert_eq!(build_fts_query("\"soup nazi").unwrap(), "\"soup\" OR \"nazi\"");
        assert_eq!(build_fts_query("\"\" soup").unwrap(), "\"soup\"");
        assert_eq!(build_fts_query("\"\""), None);
        // FTS syntax inside a phrase is neutralised
        assert_eq!(build_fts_query("\"a NEAR( b)\"").unwrap(), "\"a near b\"");
    }

    #[test]
    fn phrases_are_matched_in_order_and_filter_every_search_mode() {
        let p = quoted_phrases("find \"No soup for you\" please");
        assert_eq!(p, vec![vec!["no", "soup", "for", "you"]]);
        assert!(contains_phrase("SOUP NAZI: No soup, for you! Next.", &p[0]));
        assert!(!contains_phrase("no for soup you", &p[0]) && !contains_phrase("you soup", &p[0]));
        assert!(contains_phrase("anything", &[]));
        assert_eq!(build_fts_query("\"a b\" c").unwrap(), "\"a b\" AND (\"c\" OR \"a b\")");
    }
}

#[cfg(test)]
mod excerpt_tests {
    use super::*;

    #[test]
    fn excerpt_centers_on_the_match() {
        let text = format!("{} Bob Sacamano is Kramer's friend. {}", "filler ".repeat(100), "more ".repeat(100));
        let e = excerpt(&text, "Who is Bob Sacamano?", 120);
        assert!(e.contains("Sacamano"), "{e}");
        assert!(e.starts_with('…') && e.ends_with('…'));
        assert!(e.chars().count() <= 124);
        assert_eq!(excerpt("short text", "x", 50), "short text");
        // text joined by punctuation, with a match deep inside: the match is still shown
        let joined = format!("{}needle{}", "ab-".repeat(300), "-cd".repeat(300));
        assert!(excerpt(&joined, "needle", 80).contains("needle"));
        assert!(!excerpt(&"x;".repeat(500), "zzz", 40).is_empty());
        // No term found: falls back to the start.
        assert!(excerpt(&"abc ".repeat(100), "zzz", 40).starts_with("abc"));
    }
}
