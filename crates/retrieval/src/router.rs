//! Rule-based query classification. Cheap, deterministic, and inspectable:
//! it chooses retrieval parameters and decides whether a language model is
//! worth invoking at all.

use crate::{content_terms, Weights};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QueryKind {
    /// Quoted phrase or identifier-like token (`max_attempts`, `ERR_504`).
    ExactLookup,
    /// A few bare words, no question structure.
    Keyword,
    /// A natural-language question about meaning.
    Semantic,
    /// Asks for a number, date or amount.
    Numerical,
    Comparison,
    Summary,
    EntityRelationship,
    /// Needs facts gathered from several documents.
    MultiDocument,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub kind: QueryKind,
    /// How many chunks to retrieve.
    pub top_k: usize,
    /// How many sources to put in front of the model.
    pub max_sources: usize,
    pub weights: Weights,
    /// False when returning the matching passages is the right answer.
    pub use_llm: bool,
}

const QUESTION_WORDS: &[&str] = &[
    "what", "who", "whom", "whose", "when", "where", "why", "how", "which", "is", "are", "does", "do", "did",
    "can", "could", "should", "will", "was", "were", "explain", "describe", "tell",
];

fn words(q: &str) -> Vec<String> {
    q.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-' && c != '.')
        .map(|w| w.trim_matches(['.', '-']))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn has_phrase(q: &str, phrases: &[&str]) -> bool {
    phrases.iter().any(|p| q.contains(p))
}

/// Looks like an identifier: snake_case, dotted path, CamelCase with digits,
/// or an upper-case code with digits.
fn identifier_like(raw: &str) -> bool {
    raw.split_whitespace().any(|t| {
        let t = t.trim_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != '.');
        let has_digit = t.chars().any(|c| c.is_ascii_digit());
        let has_alpha = t.chars().any(|c| c.is_alphabetic());
        (t.contains('_') && t.len() > 3)
            || (t.contains('.') && has_alpha && !t.ends_with('.') && t.len() > 3 && t.chars().filter(|c| *c == '.').count() >= 1 && !t.chars().all(|c| c.is_ascii_digit() || c == '.'))
            || (has_digit && has_alpha && t.len() >= 4 && t.chars().filter(|c| c.is_uppercase()).count() >= 2)
    })
}

pub fn route(query: &str) -> Plan {
    let q = query.trim();
    let lower = q.to_lowercase();
    let w = words(q);
    let first = w.first().map(String::as_str).unwrap_or("");
    let is_question = q.ends_with('?') || QUESTION_WORDS.contains(&first);
    let quoted = q.matches('"').count() >= 2;

    let base = Weights::default();
    let mk = |kind, top_k, max_sources, weights, use_llm| Plan { kind, top_k, max_sources, weights, use_llm };

    if quoted || (identifier_like(q) && w.len() <= 8 && !lower.starts_with("how do") ) {
        return mk(QueryKind::ExactLookup, 8, 4, Weights { lexical: 2.0, vector: 0.5, paragraph: 0.0, ..base }, !(quoted || w.len() <= 3) && is_question);
    }
    if has_phrase(&lower, &["summarize", "summarise", "summary of", "overview of", "tl;dr", "main points", "key points"]) {
        return mk(QueryKind::Summary, 16, 8, base, true);
    }
    if has_phrase(&lower, &["compare", "difference between", "differences between", " versus ", " vs ", " vs. ", "better than", "similarities between"]) {
        return mk(QueryKind::Comparison, 12, 6, base, true);
    }
    if has_phrase(&lower, &["across all", "in all documents", "in every", "each document", "all files", "all the documents", "list all", "which documents", "which files"]) {
        return mk(QueryKind::MultiDocument, 16, 8, base, true);
    }
    if has_phrase(&lower, &["related to", "relationship between", "relationship of", "connected to", "reports to", "works with", "depends on", "who owns", "who manages", "who is responsible", "in charge of", "who leads"]) {
        return mk(QueryKind::EntityRelationship, 10, 3, Weights { entity: 1.0, ..base }, true);
    }
    if has_phrase(&lower, &["how many", "how much", "how long", "how often", "how far", "how big", "how heavy", "what percentage", "what percent", "what is the total", "what is the number", "what was the revenue", "what date", "which year", "when is", "when was", "when does", "when will", "at what time", "what time"])
        || (w.iter().any(|t| t.chars().any(|c| c.is_ascii_digit())) && is_question)
    {
        return mk(QueryKind::Numerical, 8, 3, base, true);
    }
    if !is_question && content_terms(q).len() <= 4 {
        return mk(QueryKind::Keyword, 8, 4, Weights { lexical: 1.5, paragraph: 0.5, ..base }, false);
    }
    // 3 sources: with qwen3:0.6b, 5 sources gave no accuracy gain, two wrong
    // answers at Moderate evidence, and double the latency.
    mk(QueryKind::Semantic, 8, 3, base, true)
}
