//! Evidence confidence. Deliberately NOT derived from vector similarity or
//! model self-reported confidence: it combines how well the cited passages
//! cover the question, whether independent retrievers agree, whether every
//! citation checks out, and whether sources contradict each other.

use std::collections::HashSet;

use knowzip_retrieval::{content_terms, term_coverage, FOUND_ENTITY, FOUND_KEYWORD, FOUND_PARAGRAPH, FOUND_VECTOR};

use crate::{
    citations::{Support, Validation},
    text::{numbers, sentences, stem, stemmed_set},
    Source,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Insufficient,
    Weak,
    Moderate,
    Strong,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Level::Insufficient => "Insufficient evidence",
            Level::Weak => "Weak evidence",
            Level::Moderate => "Moderate evidence",
            Level::Strong => "Strong evidence",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Evidence {
    pub level: Level,
    pub reasons: Vec<String>,
    /// How much of the question's wording the cited passages contain, blended
    /// with how many independent retrievers found them (0..1).
    pub relevance: f64,
    /// Share of the answer's claims that have a supported citation (0..1).
    pub coverage: f64,
    /// Share of citations that name a real source and back their claim (0..1).
    pub citation_validity: f64,
    /// Distinct files behind the supported citations.
    pub sources_agreeing: usize,
    pub conflicts: Vec<String>,
    pub ambiguous: bool,
}

fn rankers(found_by: u8) -> f64 {
    let n = [FOUND_KEYWORD, FOUND_VECTOR, FOUND_PARAGRAPH].iter().filter(|b| found_by & **b != 0).count();
    // Keyword and vector are the two independent signals; paragraph is a refinement of vector.
    let independent = usize::from(found_by & FOUND_KEYWORD != 0) + usize::from(found_by & (FOUND_VECTOR | FOUND_PARAGRAPH) != 0) + usize::from(found_by & FOUND_ENTITY != 0);
    let _ = n;
    (independent as f64 / 2.0).min(1.0)
}

/// Pairs of passages from different sources that talk about the same thing
/// but give different numbers.
fn find_conflicts(cited: &[&Source], all: &[Source]) -> Vec<String> {
    let mut out = Vec::new();
    for a in cited.iter() {
        for b in all.iter() {
            // Compare each cited source with every other retrieved source (cited or not):
            // a competing document that disagrees matters even if the model ignored it.
            if a.path == b.path || a.n == b.n || (cited.iter().any(|c| c.n == b.n) && b.n < a.n) {
                continue;
            }
            for sa in sentences(&a.text) {
                let na = numbers(&sa);
                if na.is_empty() {
                    continue;
                }
                for sb in sentences(&b.text) {
                    let nb = numbers(&sb);
                    if nb.is_empty() || na.iter().any(|n| nb.contains(n)) {
                        continue;
                    }
                    // Same subject, different numbers: the non-numeric content
                    // words of the shorter statement must (almost) all appear in
                    // the other, so different entities never count as a conflict.
                    let ta: HashSet<String> = content_terms(&sa).into_iter().filter(|t| !t.chars().all(|c| c.is_ascii_digit())).collect();
                    let tb: HashSet<String> = content_terms(&sb).into_iter().filter(|t| !t.chars().all(|c| c.is_ascii_digit())).collect();
                    let (short, long) = if ta.len() <= tb.len() { (&ta, &tb) } else { (&tb, &ta) };
                    let containment = short.intersection(long).count() as f64 / short.len().max(1) as f64;
                    if short.len() >= 3 && containment >= 0.75 {
                        out.push(format!(
                            "S{} and S{} disagree: \"{}\" vs \"{}\"",
                            a.n,
                            b.n,
                            sa.chars().take(80).collect::<String>(),
                            sb.chars().take(80).collect::<String>()
                        ));
                    }
                }
            }
        }
    }
    out.truncate(3);
    out
}

/// `archive_conflicts` are competing statements found anywhere in the archive
/// (see `retrieval::competing_facts`), whether or not they were retrieved.
pub fn assess(question: &str, abstained: bool, sources: &[Source], v: &Validation, archive_conflicts: &[String]) -> Evidence {
    let mut reasons = Vec::new();
    let cited_ok: HashSet<usize> = v
        .sentences
        .iter()
        .flat_map(|s| s.citations.iter())
        .filter(|c| c.support == Support::Supported)
        .map(|c| c.source)
        .collect();
    let cited: Vec<&Source> = sources.iter().filter(|s| cited_ok.contains(&s.n)).collect();

    let terms = content_terms(question);
    let relevance = cited
        .iter()
        .map(|s| 0.5 * term_coverage(&terms, &s.text) + 0.5 * rankers(s.found_by))
        .fold(0.0, f64::max);
    let coverage = if v.claims == 0 { 0.0 } else { v.supported_claims as f64 / v.claims as f64 };
    let validity = v.validity();
    let files: HashSet<&str> = cited.iter().map(|s| s.path.as_str()).collect();
    let mut conflicts = find_conflicts(&cited, sources);
    for c in archive_conflicts {
        if !conflicts.contains(c) {
            conflicts.push(c.clone());
        }
    }

    // Ambiguity: several different files each cover most of the question's
    // wording, yet the answer leans on just one of them.
    let strong_files: HashSet<&str> =
        sources.iter().filter(|s| term_coverage(&terms, &s.text) >= 0.6).map(|s| s.path.as_str()).collect();
    let ambiguous = strong_files.len() >= 3 && files.len() == 1;

    let mut level = if abstained {
        reasons.push("the model found no answer in the retrieved sources".to_string());
        Level::Insufficient
    } else if v.valid_citations + v.auto_attributed == 0 {
        reasons.push(if v.total_citations == 0 {
            "the answer cites no sources and no source supports it".to_string()
        } else {
            "no citation is backed by its source".to_string()
        });
        Level::Insufficient
    } else {
        Level::Strong
    };

    if level > Level::Insufficient {
        let mut downgrade = |to: Level, why: String| {
            if to < level {
                level = to;
            }
            reasons.push(why);
        };
        if v.auto_attributed > 0 {
            downgrade(Level::Moderate, format!("{} citation(s) were matched by verification, not written by the model", v.auto_attributed));
        }
        if v.total_citations > 0 && validity < 1.0 {
            let bad = v.total_citations - v.valid_citations;
            downgrade(if validity < 0.6 { Level::Weak } else { Level::Moderate }, format!("{bad} citation(s) could not be verified"));
        }
        if v.uncited_claims > 0 {
            downgrade(Level::Moderate, format!("{} statement(s) have no citation", v.uncited_claims));
        }
        if coverage < 1.0 {
            downgrade(if coverage < 0.5 { Level::Weak } else { Level::Moderate }, format!("only {:.0}% of statements are supported", coverage * 100.0));
        }
        if relevance < 0.4 {
            downgrade(Level::Moderate, "the cited passages share little wording with the question".into());
        }
        // Topicality: a true statement copied from a source is still not an
        // answer if it shares nothing with the question.
        let on_topic = {
            let q: HashSet<String> = terms.iter().map(|t| stem(t)).collect();
            let mut answer_side = String::new();
            for s in v.sentences.iter().filter(|s| s.is_claim && s.supported()) {
                answer_side.push_str(&s.text);
                answer_side.push(' ');
                for c in s.citations.iter().filter(|c| c.support == Support::Supported) {
                    answer_side.push_str(c.passage.as_deref().unwrap_or(""));
                    answer_side.push(' ');
                    // A question may name the document ("the incident report"), so the
                    // cited file's name and title count as part of what the answer is about.
                    if let Some(src) = sources.iter().find(|x| x.n == c.source) {
                        answer_side.push_str(&src.path.replace(['/', '.', '_', '-'], " "));
                        answer_side.push(' ');
                        answer_side.push_str(src.heading.as_deref().unwrap_or(""));
                        answer_side.push(' ');
                    }
                }
            }
            q.is_empty() || !q.is_disjoint(&stemmed_set(&answer_side))
        };
        if !on_topic {
            downgrade(Level::Weak, "the answer shares nothing with the question's wording; it may not answer it".into());
        }
        if !conflicts.is_empty() {
            downgrade(Level::Weak, "another retrieved source gives a different figure for the same statement".into());
        }
        if ambiguous {
            downgrade(Level::Moderate, "the question matches several documents equally well".into());
        }
    }
    if reasons.is_empty() {
        reasons.push(format!("all {} citation(s) verified against {} file(s)", v.valid_citations + v.auto_attributed, files.len()));
    }
    Evidence { level, reasons, relevance, coverage, citation_validity: validity, sources_agreeing: files.len(), conflicts, ambiguous }
}

/// Evidence for results shown without a generated answer (keyword and exact
/// lookups): based only on retrieval, and labelled as such.
pub fn assess_retrieval_only(question: &str, sources: &[Source], archive_conflicts: &[String]) -> Evidence {
    let terms = content_terms(question);
    let best = sources.iter().map(|s| (term_coverage(&terms, &s.text), rankers(s.found_by))).fold((0.0, 0.0), |a, b| (f64::max(a.0, b.0), f64::max(a.1, b.1)));
    let level = if sources.is_empty() {
        Level::Insufficient
    } else if !archive_conflicts.is_empty() {
        Level::Weak
    } else if best.0 >= 0.99 && best.1 >= 0.5 {
        Level::Moderate
    } else {
        Level::Weak
    };
    let mut reasons = vec![if sources.is_empty() {
        "nothing matched".to_string()
    } else {
        format!("passages returned without a generated answer; best passage contains {:.0}% of your search terms", best.0 * 100.0)
    }];
    if !archive_conflicts.is_empty() {
        reasons.push("another retrieved source gives a different figure for the same statement".to_string());
    }
    Evidence { level, reasons, relevance: 0.5 * best.0 + 0.5 * best.1, coverage: 0.0, citation_validity: 0.0, sources_agreeing: sources.iter().map(|s| s.path.as_str()).collect::<HashSet<_>>().len(), conflicts: archive_conflicts.to_vec(), ambiguous: false }
}
