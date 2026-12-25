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

/// Lowercased query terms that carry meaning (stopwords removed unless that
/// would leave nothing).
pub fn content_terms(input: &str) -> Vec<String> {
    let tokens: Vec<String> = input
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_lowercase)
        .collect();
    let content: Vec<String> = tokens.iter().filter(|t| !STOPWORDS.contains(&t.as_str())).cloned().collect();
    let mut chosen = if content.is_empty() { tokens } else { content };
    chosen.sort();
    chosen.dedup();
    chosen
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
pub fn build_fts_query(input: &str) -> Option<String> {
    let tokens: Vec<&str> = input.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).collect();
    let content: Vec<&str> =
        tokens.iter().copied().filter(|t| !STOPWORDS.contains(&t.to_lowercase().as_str())).collect();
    let chosen = if content.is_empty() { tokens } else { content };
    let terms: Vec<String> = chosen.iter().map(|t| format!("\"{t}\"")).collect();
    (!terms.is_empty()).then(|| terms.join(" OR "))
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
    let mut rows = st.query(rusqlite::params![q, limit as i64])?;
    let mut hits = Vec::new();
    while let Some(r) = rows.next()? {
        hits.push(Hit {
            chunk: row_to_chunk(r)?,
            score: -r.get::<_, f64>(8)?,
            snippet: r.get(9)?,
            found_by: FOUND_KEYWORD,
        });
    }
    Ok(hits)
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

    fn to_hits(&self, catalog: &Catalog, ranked: Vec<(i64, f32)>, found_by: u8) -> Result<Vec<Hit>, VectorSearchError> {
        let mut hits = Vec::new();
        for (id, score) in ranked {
            // Ids come from untrusted metadata: a dangling id is skipped, never trusted.
            if let Some(chunk) = catalog.get_chunk(id)? {
                let snippet: String = chunk.text.chars().take(200).collect();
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
        Ok((self.to_hits(catalog, whole, FOUND_VECTOR)?, self.to_hits(catalog, para, FOUND_PARAGRAPH)?))
    }

    /// Best vector match per chunk (whole-chunk or any paragraph vector).
    pub fn search(&self, catalog: &Catalog, query: &str, limit: usize) -> Result<Vec<Hit>, VectorSearchError> {
        if query.trim().is_empty() {
            return Ok(vec![]);
        }
        let q = self.embedder.embed_query(query).map_err(|e| VectorSearchError::Embed(e.0))?;
        let ranked = self.store.search(&q, limit)?;
        self.to_hits(catalog, ranked, FOUND_VECTOR)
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

pub fn hybrid_search_weighted(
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
