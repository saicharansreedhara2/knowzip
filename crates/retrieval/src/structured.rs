//! Entity and relationship retrieval over the catalog's knowledge tables:
//! find the entities a question names, find the relations about them whose
//! predicate matches what the question asks, and return the chunks that state
//! those relations.

use std::collections::HashSet;

use knowzip_knowledge::{Catalog, FileSummary};

use crate::{Hit, SearchError, FOUND_ENTITY};

const STOPWORDS: &[&str] = &[
    "a", "an", "the", "of", "in", "on", "at", "to", "for", "is", "are", "was", "were", "do", "does", "did", "what", "who", "whom", "when", "where",
    "which", "how", "why", "and", "or", "with", "by", "from", "about", "me", "my", "i", "it", "its", "this", "that", "there", "their", "much", "many",
];

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// What a question word implies about the relation being asked for.
fn expansions(word: &str) -> &'static [&'static str] {
    match word {
        "charge" | "own" | "owned" | "lead" | "leads" | "led" | "leader" | "responsible" | "manager" | "manages" | "manage" | "owner" | "owns" | "runs" | "head" | "heads" | "oversees" | "accountable" => &["led", "owner", "responsible", "manager", "owns", "lead"],
        "launch" | "launches" | "live" | "ship" | "ships" | "release" | "released" | "start" | "starts" | "begin" => &["launch", "date", "release", "start"],
        "when" | "date" | "deadline" | "due" => &["date", "due", "deadline", "launch", "renewal", "month"],
        "budget" | "cost" | "costs" | "price" | "afford" | "funding" | "money" => &["budget", "cost", "value", "price"],
        "worth" | "contract" | "revenue" | "bring" | "brought" | "earn" | "amount" | "total" => &["value", "revenue", "budget", "contract", "amount"],
        "where" | "city" | "town" | "based" | "located" | "location" | "headquarters" | "address" => &["city", "located", "location", "based", "address", "town"],
        "renew" | "renewed" | "renewal" | "renews" => &["renewal", "month", "renew"],
        "report" | "reports" | "boss" | "supervisor" => &["reports", "manager"],
        _ => &[],
    }
}

/// Do two words refer to the same thing? Equal, or sharing a 5+ letter prefix.
fn related(a: &str, b: &str) -> bool {
    a == b || (a.len() >= 5 && b.len() >= 5 && (a.starts_with(&b[..5.min(b.len())]) || b.starts_with(&a[..5.min(a.len())])))
}

/// How many words of the question point at this predicate.
fn predicate_score(question_words: &[String], predicate: &str) -> usize {
    let pred = words(predicate);
    let mut score = 0;
    for p in &pred {
        let hit = question_words.iter().any(|q| related(q, p) || expansions(q).iter().any(|e| related(e, p)));
        if hit && !STOPWORDS.contains(&p.as_str()) && p != "by" {
            score += 1;
        }
    }
    score
}

#[derive(Debug, Clone)]
pub struct EntityRef {
    pub id: i64,
    pub kind: String,
    pub value: String,
    pub norm: String,
}

/// Known entities named in the question, longest phrase first, never overlapping.
pub fn entities_in_query(catalog: &Catalog, query: &str) -> Result<Vec<EntityRef>, SearchError> {
    let w = words(query);
    let mut covered = vec![false; w.len()];
    let mut found = Vec::new();
    let mut st = catalog.connection().prepare("SELECT id, kind, value FROM entities WHERE norm = ?1")?;
    for n in (1..=4usize).rev() {
        for i in 0..w.len().saturating_sub(n - 1) {
            if covered[i..i + n].iter().any(|c| *c) {
                continue;
            }
            let phrase = &w[i..i + n];
            if phrase.iter().all(|x| STOPWORDS.contains(&x.as_str())) || (n == 1 && phrase[0].len() < 3) {
                continue;
            }
            let norm = phrase.join(" ");
            let mut rows = st.query([&norm])?;
            let mut any = false;
            while let Some(r) = rows.next()? {
                found.push(EntityRef { id: r.get(0)?, kind: r.get(1)?, value: r.get(2)?, norm: norm.clone() });
                any = true;
            }
            if any {
                covered[i..i + n].iter_mut().for_each(|c| *c = true);
            }
        }
    }
    Ok(found)
}

/// Chunks that state relations about the entities in `query`, best first.
pub fn entity_search(catalog: &Catalog, query: &str, limit: usize) -> Result<Vec<Hit>, SearchError> {
    let ents = entities_in_query(catalog, query)?;
    if ents.is_empty() {
        return Ok(vec![]);
    }
    let qw: Vec<String> = words(query);
    let conn = catalog.connection();
    // (score, chunk_id, evidence)
    let mut scored: Vec<(usize, i64, String)> = Vec::new();
    for e in &ents {
        let mut st = conn.prepare(
            "SELECT r.predicate, r.chunk_id, r.evidence, r.subject_id = ?1 FROM relations r
             WHERE r.subject_id = ?1 OR r.object_id = ?1 OR lower(r.object_text) = ?2",
        )?;
        let mut rows = st.query(rusqlite::params![e.id, e.norm])?;
        let mut any_pred = false;
        let mut found: Vec<(usize, i64, String)> = Vec::new();
        while let Some(r) = rows.next()? {
            let (pred, chunk, ev, as_subject): (String, i64, String, bool) = (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
            let ps = predicate_score(&qw, &pred);
            any_pred |= ps > 0;
            found.push((ps * 10 + if as_subject { 3 } else { 0 }, chunk, ev));
        }
        // Strict: only relations whose predicate matches what the question asks.
        // Merely mentioning the entity is not evidence (evaluation showed that
        // adding such chunks hurts ranking in crowded archives).
        if any_pred {
            scored.extend(found.into_iter().filter(|(s, _, _)| *s >= 10));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut seen = HashSet::new();
    let mut hits = Vec::new();
    for (score, chunk_id, evidence) in scored {
        if !seen.insert(chunk_id) {
            continue;
        }
        if let Some(chunk) = catalog.get_chunk(chunk_id)? {
            let snippet = if evidence.is_empty() { chunk.text.chars().take(200).collect() } else { evidence };
            hits.push(Hit { chunk, score: score as f64, snippet, found_by: FOUND_ENTITY });
        }
        if hits.len() >= limit {
            break;
        }
    }
    Ok(hits)
}

/// Stored summaries of the files a question refers to ("summarize the
/// incident report"), best match first. Matching uses file names, titles and
/// outline headings against the question's content words.
pub fn summaries_for_query(catalog: &Catalog, query: &str, limit: usize) -> Result<Vec<FileSummary>, SearchError> {
    let qw: Vec<String> = words(query)
        .into_iter()
        .filter(|w| !STOPWORDS.contains(&w.as_str()) && !matches!(w.as_str(), "summarize" | "summarise" | "summary" | "overview" | "points" | "key" | "main" | "give" | "tell" | "show" | "document" | "file" | "report"))
        .collect();
    let mut scored: Vec<(usize, FileSummary)> = catalog
        .summaries()?
        .into_iter()
        .map(|s| {
            let hay = words(&format!("{} {} {}", s.path.replace(['/', '.', '_', '-'], " "), s.title.clone().unwrap_or_default(), s.outline.join(" ")));
            let n = qw.iter().filter(|q| hay.iter().any(|h| related(q, h))).count();
            (n, s)
        })
        .filter(|(n, _)| *n > 0)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.path.cmp(&b.1.path)));
    Ok(scored.into_iter().take(limit).map(|(_, s)| s).collect())
}

/// Predicates that mean the same thing share a class, so "owner: X" in one
/// file and "led by Y" in another are recognized as competing answers.
fn predicate_class(predicate: &str) -> String {
    let classes: &[(&str, &[&str])] = &[
        ("owner", &["led", "lead", "owner", "responsible", "manager", "manages", "head", "runs", "accountable"]),
        ("launch date", &["launch", "release", "live", "ships", "start"]),
        ("due date", &["due", "deadline"]),
        ("budget", &["budget", "cost", "price", "funding"]),
        ("value", &["value", "revenue", "amount", "worth", "total"]),
        ("location", &["city", "located", "location", "based", "address", "town"]),
        ("renewal", &["renewal", "renew"]),
    ];
    let pw = words(predicate);
    for (class, keys) in classes {
        if pw.iter().any(|w| keys.iter().any(|k| related(w, k))) {
            return (*class).to_string();
        }
    }
    predicate.to_string()
}

/// Different values the archive gives for the same (entity, relation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompetingFacts {
    pub subject: String,
    pub predicate: String,
    /// Each distinct value with the files that state it.
    pub values: Vec<(String, Vec<String>)>,
}

impl CompetingFacts {
    pub fn describe(&self) -> String {
        let vals: Vec<String> = self.values.iter().take(4).map(|(v, files)| format!("{v} ({})", files.iter().take(2).cloned().collect::<Vec<_>>().join(", "))).collect();
        format!("the files give different answers for \"{}\" / \"{}\": {}", self.subject, self.predicate, vals.join(" vs "))
    }
}

fn value_key(v: &str) -> String {
    v.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// For the entities a question names and the relation it asks about, report
/// every case where the archive states more than one value. This looks at the
/// whole archive, not just the passages that were retrieved, so a competing
/// document is found even if the model never saw it.
pub fn competing_facts(catalog: &Catalog, query: &str) -> Result<Vec<CompetingFacts>, SearchError> {
    let qw = words(query);
    let mut out = Vec::new();
    for e in entities_in_query(catalog, query)? {
        let mut st = catalog.connection().prepare(
            "SELECT r.predicate, r.object_text, f.path FROM relations r
             JOIN chunks c ON c.id = r.chunk_id JOIN files f ON f.id = c.file_id
             WHERE r.subject_id = ?1",
        )?;
        let mut by_pred: std::collections::BTreeMap<String, Vec<(String, String)>> = Default::default();
        let mut rows = st.query([e.id])?;
        while let Some(r) = rows.next()? {
            let (pred, val, path): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
            if predicate_score(&qw, &pred) > 0 {
                by_pred.entry(predicate_class(&pred)).or_default().push((val, path));
            }
        }
        for (pred, facts) in by_pred {
            let mut groups: Vec<(String, String, Vec<String>)> = Vec::new(); // (key, display, files)
            for (val, path) in facts {
                let k = value_key(&val);
                match groups.iter_mut().find(|g| g.0 == k) {
                    Some(g) => {
                        if !g.2.contains(&path) {
                            g.2.push(path);
                        }
                    }
                    None => groups.push((k, val, vec![path])),
                }
            }
            if groups.len() > 1 {
                out.push(CompetingFacts { subject: e.value.clone(), predicate: pred, values: groups.into_iter().map(|(_, v, f)| (v, f)).collect() });
            }
        }
    }
    Ok(out)
}
