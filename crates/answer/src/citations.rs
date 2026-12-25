//! Citation validation: every `[S#]` must name a real source, and the claim
//! it is attached to must actually be supported by that source's text.

use std::collections::HashSet;

use knowzip_knowledge::Location;
use knowzip_retrieval::content_terms;

use crate::{
    text::{numbers, sentences, word_set},
    Source,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Support {
    Supported,
    /// The source exists but does not back the claim.
    Unsupported,
    /// No such source number.
    UnknownSource,
}

#[derive(Debug, Clone)]
pub struct Citation {
    pub source: usize,
    pub support: Support,
    pub path: Option<String>,
    pub location: Option<Location>,
    /// Best matching sentence from the source, for display as evidence.
    pub passage: Option<String>,
    /// Attached by verification because the model's own citation was missing
    /// or wrong; the support itself was still checked against the source.
    pub auto: bool,
}

#[derive(Debug, Clone)]
pub struct SentenceCheck {
    /// Sentence text with citation markers removed.
    pub text: String,
    pub is_claim: bool,
    pub citations: Vec<Citation>,
    pub numbers_missing: Vec<String>,
}

impl SentenceCheck {
    pub fn supported(&self) -> bool {
        self.citations.iter().any(|c| c.support == Support::Supported)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Validation {
    pub sentences: Vec<SentenceCheck>,
    pub total_citations: usize,
    pub valid_citations: usize,
    /// Claims with no citation at all.
    pub uncited_claims: usize,
    /// Claims with at least one supported citation.
    pub supported_claims: usize,
    pub claims: usize,
    /// Citations added by verification (not written by the model).
    pub auto_attributed: usize,
}

impl Validation {
    pub fn validity(&self) -> f64 {
        if self.total_citations == 0 { 0.0 } else { self.valid_citations as f64 / self.total_citations as f64 }
    }
}

/// Extract citation numbers from a sentence and return the text without markers.
/// Accepts `[S1]`, `[S1][S2]`, `[S1, S2]`, `[S1; S3]`.
pub fn extract_markers(s: &str) -> (String, Vec<usize>) {
    let mut text = String::new();
    let mut ids = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' {
            if let Some(close) = chars[i + 1..].iter().take(24).position(|&c| c == ']') {
                let inner: String = chars[i + 1..i + 1 + close].iter().collect();
                let parts: Vec<&str> = inner.split([',', ';', '/']).map(str::trim).collect();
                let parsed: Vec<usize> = parts
                    .iter()
                    .filter_map(|p| p.strip_prefix(['S', 's']).and_then(|n| n.parse().ok()))
                    .collect();
                if !parts.is_empty() && parsed.len() == parts.len() {
                    ids.extend(parsed);
                    i += close + 2;
                    continue;
                }
            }
        }
        text.push(chars[i]);
        i += 1;
    }
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let tidy = joined.replace(" .", ".").replace(" ,", ",").replace(" !", "!").replace(" ?", "?").replace(" ;", ";");
    (tidy, ids)
}

fn is_claim(text: &str) -> bool {
    !numbers(text).is_empty() || content_terms(text).len() >= 4
}

/// The source sentence that best matches the claim (by shared terms and numbers).
fn best_passage(claim: &str, source: &Source) -> Option<String> {
    let terms = word_set(claim);
    let nums: HashSet<String> = numbers(claim).into_iter().collect();
    sentences(&source.text)
        .into_iter()
        .map(|s| {
            let w = word_set(&s);
            let overlap = terms.intersection(&w).count() as f64;
            let num_hits = numbers(&s).iter().filter(|n| nums.contains(*n)).count() as f64;
            (overlap + 3.0 * num_hits, s)
        })
        .filter(|(score, _)| *score > 0.0)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, s)| s.chars().take(300).collect())
}

/// Capitalized words in the claim other than the first word of the sentence:
/// names, places and other entities that must be present in the evidence.
fn proper_terms(claim: &str) -> Vec<String> {
    claim
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .skip(1)
        .filter(|w| w.chars().next().is_some_and(char::is_uppercase) && w.chars().any(char::is_lowercase))
        .map(str::to_lowercase)
        .collect()
}

/// Split a compound statement into clauses that can be verified separately
/// (", which", ", while", ", and", ";", " - "). Plain "and" is not a split
/// point: it usually joins names, not facts.
fn clauses(claim: &str) -> Vec<String> {
    let mut s = claim.to_string();
    for sep in [", which ", ", while ", ", and ", "; ", " - ", ", but "] {
        s = s.replace(sep, "\0");
    }
    s.split('\0').map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect()
}

/// Is `clause` backed by ONE sentence/row of one of `srcs`? The clause's
/// numbers and names must all occur in that unit (so a number from a
/// different table row or paragraph cannot vouch for it) and its wording
/// must overlap the unit, unless numbers anchor it (answers may be in a
/// different language than the source).
fn clause_supported(clause: &str, srcs: &[&Source]) -> bool {
    let nums = numbers(clause);
    let proper = proper_terms(clause);
    let terms = content_terms(clause);
    if terms.is_empty() && nums.is_empty() {
        return true; // nothing checkable ("Yes.")
    }
    for src in srcs {
        // A sentence under "Project Tern" is about Project Tern even if the name
        // appears only in the heading (the model is shown that heading too).
        let mut context = String::new();
        if let Some(h) = &src.heading {
            context.push_str(h);
        }
        if let knowzip_knowledge::Location::Section { path } = &src.location {
            context.push(' ');
            context.push_str(path);
        }
        let context_words = word_set(&context);
        for unit in sentences(&src.text) {
            let mut words = word_set(&unit);
            words.extend(context_words.iter().cloned());
            let unit_nums: HashSet<String> = numbers(&unit).into_iter().collect();
            if !nums.iter().all(|n| unit_nums.contains(n)) || !proper.iter().all(|p| words.contains(p)) {
                continue;
            }
            let covered = terms.iter().filter(|t| words.contains(*t)).count();
            let coverage = if terms.is_empty() { 1.0 } else { covered as f64 / terms.len() as f64 };
            if coverage >= 0.6 || (!nums.is_empty() && covered >= 1) {
                return true;
            }
        }
    }
    false
}

/// Whole-claim support from the union of `cited`, plus any numbers that
/// appear nowhere in the cited text (reported to the user).
fn claim_supported(claim: &str, cited: &[&Source]) -> (bool, Vec<String>) {
    let all_nums: HashSet<String> = cited.iter().flat_map(|s| numbers(&s.text)).collect();
    let missing: Vec<String> = numbers(claim).into_iter().filter(|n| !all_nums.contains(n)).collect();
    if !missing.is_empty() {
        return (false, missing);
    }
    (clauses(claim).iter().all(|c| clause_supported(c, cited)), vec![])
}

/// Does this one source back at least one clause of the claim?
fn source_backs_some_clause(claim: &str, src: &Source) -> bool {
    clauses(claim).iter().any(|c| (!numbers(c).is_empty() || !content_terms(c).is_empty()) && clause_supported(c, &[src]))
}

/// Sentences of the answer, with marker-only fragments attached to the
/// previous sentence and echoed source headers ("file: x.docx | section ...")
/// dropped: they repeat the prompt, they are not claims.
fn answer_sentences(answer: &str) -> Vec<String> {
    let mut merged: Vec<String> = Vec::new();
    for s in sentences(answer) {
        let (text, _) = extract_markers(&s);
        if text.is_empty() {
            if let Some(last) = merged.last_mut() {
                last.push(' ');
                last.push_str(&s);
                continue;
            }
        }
        let lower = text.to_lowercase();
        let echoes_header = lower.starts_with("file:") || (lower.contains("file: ") && lower.contains(" | "));
        if echoes_header {
            continue;
        }
        merged.push(s);
    }
    merged
}

pub fn validate(answer: &str, sources: &[Source]) -> Validation {
    let mut v = Validation::default();
    let merged = answer_sentences(answer);
    for s in merged {
        let (text, ids) = extract_markers(&s);
        let claim = is_claim(&text);
        let mut seen = HashSet::new();
        let ids: Vec<usize> = ids.into_iter().filter(|i| seen.insert(*i)).collect();
        let known: Vec<&Source> = ids.iter().filter_map(|&i| sources.iter().find(|s| s.n == i)).collect();
        let (union_ok, missing) = if known.is_empty() { (false, vec![]) } else { claim_supported(&text, &known) };
        let mut citations: Vec<Citation> = ids
            .iter()
            .map(|&i| match sources.iter().find(|s| s.n == i) {
                None => Citation { source: i, support: Support::UnknownSource, path: None, location: None, passage: None, auto: false },
                Some(src) => {
                    // A single citation is supported if it backs the claim alone,
                    // or if the claim is backed by the union and this source adds to it.
                    let backs = union_ok && source_backs_some_clause(&text, src);
                    Citation {
                        source: i,
                        support: if backs { Support::Supported } else { Support::Unsupported },
                        path: Some(src.path.clone()),
                        location: Some(src.location.clone()),
                        passage: best_passage(&text, src),
                        auto: false,
                    }
                }
            })
            .collect();
        v.total_citations += citations.len();
        v.valid_citations += citations.iter().filter(|c| c.support == Support::Supported).count();
        // No verified citation from the model: look for the evidence ourselves.
        if claim && !citations.iter().any(|c| c.support == Support::Supported) {
            let all: Vec<&Source> = sources.iter().collect();
            let single = sources.iter().find(|src| claim_supported(&text, &[src]).0);
            let backing: Vec<&Source> = match single {
                Some(src) => vec![src],
                None if claim_supported(&text, &all).0 => sources.iter().filter(|src| source_backs_some_clause(&text, src)).collect(),
                None => vec![],
            };
            for src in backing {
                if !citations.iter().any(|c| c.source == src.n && c.support == Support::Supported) {
                    citations.push(Citation {
                        source: src.n,
                        support: Support::Supported,
                        path: Some(src.path.clone()),
                        location: Some(src.location.clone()),
                        passage: best_passage(&text, src),
                        auto: true,
                    });
                    v.auto_attributed += 1;
                }
            }
        }
        let check = SentenceCheck { text, is_claim: claim, citations, numbers_missing: missing };
        if claim {
            v.claims += 1;
            if check.citations.is_empty() {
                v.uncited_claims += 1;
            }
            if check.supported() {
                v.supported_claims += 1;
            }
        }
        v.sentences.push(check);
    }
    v
}

/// The answer text with citation markers made trustworthy: markers to
/// unknown sources are removed and unsupported ones are marked `[S2?]`.
pub fn display_text(answer: &str, v: &Validation) -> String {
    let mut out = String::new();
    let merged = answer_sentences(answer);
    for (sentence_ix, s) in merged.into_iter().enumerate() {
        let (text, _) = extract_markers(&s);
        let check = v.sentences.get(sentence_ix);
        let (body, punct) = match text.chars().last() {
            Some(c) if matches!(c, '.' | '!' | '?') => (&text[..text.len() - c.len_utf8()], Some(c)),
            _ => (text.as_str(), None),
        };
        out.push_str(body);
        if let Some(c) = check {
            for cit in &c.citations {
                match cit.support {
                    Support::Supported => out.push_str(&format!(" [S{}]", cit.source)),
                    Support::Unsupported => out.push_str(&format!(" [S{}?]", cit.source)),
                    Support::UnknownSource => {}
                }
            }
        }
        if let Some(p) = punct {
            out.push(p);
        }
        out.push('\n');
    }
    out.trim_end().to_string()
}
