//! Question answering over a KnowZIP archive: routing, retrieval, context
//! assembly, grounded generation, citation validation, and an evidence
//! assessment that can say "insufficient evidence".

#![forbid(unsafe_code)]

mod citations;
mod context;
mod evidence;
mod prompt;
mod text;

use std::time::Instant;

use knowzip_knowledge::{Catalog, CatalogError, GenerateRequest, Generator};
use knowzip_retrieval::{competing_facts, hybrid_search_weighted, route, summaries_for_query, Hit, Plan, QueryKind, VectorSearchError, VectorSearcher, FOUND_ENTITY, FOUND_KEYWORD};

pub use citations::{display_text, extract_markers, validate, Citation, SentenceCheck, Support, Validation};
pub use context::{assemble, Source};
pub use evidence::{assess, assess_retrieval_only, Evidence, Level};
pub use prompt::{build, build_user, neutralize, PromptStyle, INSUFFICIENT, SYSTEM};
pub use text::{estimate_tokens, numbers};

#[derive(Debug, thiserror::Error)]
pub enum AskError {
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    #[error(transparent)]
    Search(#[from] VectorSearchError),
    #[error("generation failed: {0}")]
    Generate(String),
}

#[derive(Debug, Clone)]
pub struct AskOptions {
    pub max_tokens: usize,
    /// Token budget for sources placed in the prompt (keep well under the
    /// model's context window).
    pub context_tokens: usize,
    pub neighbor_radius: u32,
    /// Call the model even for queries the router would answer with passages.
    pub force_llm: bool,
    /// Cap on sources shown to the model (the router's plan may allow more).
    pub max_sources: Option<usize>,
    pub prompt: PromptStyle,
    /// Earlier question in the conversation. For short follow-ups it is added
    /// to the retrieval query only (the model still answers the new question).
    pub retrieval_hint: Option<String>,
}

impl Default for AskOptions {
    fn default() -> Self {
        Self { max_tokens: 300, context_tokens: 1800, neighbor_radius: 1, force_llm: false, max_sources: None, prompt: PromptStyle::default(), retrieval_hint: None }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Timings {
    pub retrieve_ms: f64,
    pub first_token_ms: Option<f64>,
    pub generate_ms: f64,
}

#[derive(Debug)]
pub struct Answer {
    pub question: String,
    pub plan: Plan,
    /// Raw model output.
    pub raw: String,
    /// Output with unverifiable citation markers removed or flagged.
    pub text: String,
    pub abstained: bool,
    pub used_llm: bool,
    pub model: Option<String>,
    pub hits: Vec<Hit>,
    pub sources: Vec<Source>,
    pub validation: Option<Validation>,
    pub evidence: Evidence,
    pub timings: Timings,
}

fn mentions_insufficient(s: &str) -> bool {
    s.to_uppercase().contains(INSUFFICIENT)
}

/// Answer `question` from the archive. `on_token` receives streamed text and
/// may return `false` to cancel generation.
pub fn ask(
    catalog: &Catalog,
    vectors: Option<&VectorSearcher<'_>>,
    generator: Option<&dyn Generator>,
    question: &str,
    opts: &AskOptions,
    on_token: &mut dyn FnMut(&str) -> bool,
) -> Result<Answer, AskError> {
    let plan = route(question);
    let t0 = Instant::now();
    // A short follow-up ("what about Q3?") borrows the previous question's
    // wording for retrieval so it finds the same documents.
    let query = match &opts.retrieval_hint {
        Some(prev) if question.split_whitespace().count() <= 5 => format!("{prev} {question}"),
        _ => question.to_string(),
    };
    let hits = hybrid_search_weighted(catalog, vectors, &query, plan.top_k, plan.weights)?;
    let max_sources = opts.max_sources.map_or(plan.max_sources, |m| m.min(plan.max_sources));
    let mut sources = assemble(catalog, &hits, max_sources, opts.context_tokens, opts.neighbor_radius)?;
    if plan.kind == QueryKind::Summary {
        // "Summarize the incident report": lead with the stored summaries of the files it names.
        // Their sentences are copied from the documents, so citations still verify against them.
        let mut lead: Vec<Source> = Vec::new();
        for sm in summaries_for_query(catalog, question, 2).map_err(|e| AskError::Generate(e.to_string()))? {
            let mut text = sm.summary.clone();
            if !sm.outline.is_empty() {
                text.push_str(&format!("\nSections: {}.", sm.outline.join("; ")));
            }
            lead.push(Source {
                n: 0,
                path: sm.path.clone(),
                location: knowzip_knowledge::Location::Document,
                heading: sm.title.clone().map(|t| format!("summary of {t}")),
                text,
                chunk_ids: vec![],
                found_by: FOUND_KEYWORD | FOUND_ENTITY,
                rank: 0,
            });
        }
        lead.extend(sources);
        lead.truncate(max_sources.max(1));
        for (i, s) in lead.iter_mut().enumerate() {
            s.n = i + 1;
        }
        sources = lead;
    }
    // Competing statements anywhere in the archive about what the question asks.
    let archive_conflicts: Vec<String> = competing_facts(catalog, question).map_err(|e| AskError::Generate(e.to_string()))?.iter().map(|c| c.describe()).collect();
    let timings = Timings { retrieve_ms: t0.elapsed().as_secs_f64() * 1000.0, ..Default::default() };

    let finish = |raw: String, text: String, abstained: bool, used_llm: bool, validation: Option<Validation>, evidence: Evidence, timings: Timings| Answer {
        question: question.to_string(),
        plan: plan.clone(),
        raw,
        text,
        abstained,
        used_llm,
        model: generator.map(|g| g.model_id()).filter(|_| used_llm),
        hits: hits.clone(),
        sources: sources.clone(),
        validation,
        evidence,
        timings,
    };

    if sources.is_empty() {
        let ev = assess_retrieval_only(question, &sources, &archive_conflicts);
        return Ok(finish(String::new(), String::new(), true, false, None, ev, timings));
    }
    let Some(generator) = generator.filter(|_| plan.use_llm || opts.force_llm) else {
        let ev = assess_retrieval_only(question, &sources, &archive_conflicts);
        return Ok(finish(String::new(), String::new(), false, false, None, ev, timings));
    };

    let (system, user) = build(opts.prompt, question, &sources);
    let req = GenerateRequest {
        system,
        user,
        max_tokens: opts.max_tokens,
        ..Default::default()
    };
    let t1 = Instant::now();
    let mut first = None;
    let raw = generator
        .generate(&req, &mut |tok| {
            first.get_or_insert_with(|| t1.elapsed().as_secs_f64() * 1000.0);
            on_token(tok)
        })
        .map_err(|e| AskError::Generate(e.0))?;
    let timings = Timings { first_token_ms: first, generate_ms: t1.elapsed().as_secs_f64() * 1000.0, ..timings };

    let abstained = mentions_insufficient(&raw) || raw.trim().is_empty();
    let validation = validate(&raw, &sources);
    let evidence = assess(question, abstained, &sources, &validation, &archive_conflicts);
    let text = if abstained { String::new() } else { display_text(&raw, &validation) };
    Ok(finish(raw, text, abstained, true, Some(validation), evidence, timings))
}
