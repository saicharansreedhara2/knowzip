//! Rule-based enrichment: entities, relationships and extractive summaries.
//! Everything here is deterministic and model-free, so archives stay
//! independent of any generation model. Rules are conservative: a missed
//! entity costs recall, a wrong one pollutes retrieval.

use std::{collections::HashMap, sync::OnceLock};

use regex::Regex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    /// date, money, percent, quantity, email, url, project, organization, name
    pub kind: &'static str,
    /// Text as written.
    pub value: String,
    /// Matching key (lowercase, normalized dates/amounts).
    pub norm: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relation {
    pub subject: Mention,
    pub predicate: String,
    pub object_text: String,
    /// Set when the object is itself a recognized entity.
    pub object: Option<Mention>,
    pub evidence: String,
    /// "table", "keyvalue" or "pattern"
    pub basis: &'static str,
}

// ------------------------------------------------------------------ months

const MONTHS: &[(&str, u32)] = &[
    ("january", 1), ("february", 2), ("march", 3), ("april", 4), ("may", 5), ("june", 6), ("july", 7), ("august", 8),
    ("september", 9), ("october", 10), ("november", 11), ("december", 12),
    ("jan", 1), ("feb", 2), ("mar", 3), ("apr", 4), ("jun", 6), ("jul", 7), ("aug", 8), ("sep", 9), ("sept", 9), ("oct", 10), ("nov", 11), ("dec", 12),
    ("enero", 1), ("febrero", 2), ("marzo", 3), ("abril", 4), ("mayo", 5), ("junio", 6), ("julio", 7), ("agosto", 8), ("septiembre", 9), ("octubre", 10), ("noviembre", 11), ("diciembre", 12),
    ("januar", 1), ("februar", 2), ("märz", 3), ("juni", 6), ("juli", 7), ("oktober", 10), ("dezember", 12),
    ("janvier", 1), ("février", 2), ("mars", 3), ("avril", 4), ("mai", 5), ("juin", 6), ("juillet", 7), ("août", 8), ("septembre", 9), ("octobre", 10), ("novembre", 11), ("décembre", 12),
];

fn month_num(s: &str) -> Option<u32> {
    let l = s.to_lowercase();
    MONTHS.iter().find(|(n, _)| *n == l.trim_end_matches('.')).map(|(_, v)| *v)
}

fn is_month_or_day(w: &str) -> bool {
    month_num(w).is_some()
        || matches!(w.to_lowercase().as_str(), "monday" | "tuesday" | "wednesday" | "thursday" | "friday" | "saturday" | "sunday" | "lunes" | "martes" | "montag" | "dienstag" | "lundi" | "mardi")
}

fn month_alt() -> String {
    let mut names: Vec<&str> = MONTHS.iter().map(|(n, _)| *n).collect();
    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
    names.join("|")
}

// ---------------------------------------------------------------- patterns

struct Patterns {
    email: Regex,
    url: Regex,
    iso: Regex,
    dmy: Regex,
    mdy: Regex,
    month_year: Regex,
    money: Regex,
    percent: Regex,
    quantity: Regex,
    proper: Regex,
    kv_row: Regex,
    kv_line: Regex,
    led_by: Regex,
    leads: Regex,
    located: Regex,
    reports: Regex,
    responsible: Regex,
    owns: Regex,
}

const NAME: &str = r"\p{Lu}[\p{L}\p{M}\p{N}'’-]*(?:\s+\p{Lu}[\p{L}\p{M}\p{N}'’-]*)*";

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| {
        let m = month_alt();
        let re = |s: &str| Regex::new(s).expect("valid pattern");
        Patterns {
            email: re(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}"),
            url: re(r#"https?://[^\s<>"')\]]+"#),
            iso: re(r"\b\d{4}-\d{2}-\d{2}\b"),
            dmy: re(&format!(r"(?i)\b(\d{{1,2}})(?:st|nd|rd|th|er)?\s+(?:de\s+)?({m})\.?,?\s+(?:de\s+)?(\d{{4}})\b")),
            mdy: re(&format!(r"(?i)\b({m})\.?\s+(\d{{1,2}})(?:st|nd|rd|th)?,?\s+(\d{{4}})\b")),
            month_year: re(&format!(r"(?i)\b({m})\s+(\d{{4}})\b")),
            money: re(r"(?i)(?:[$€£¥]\s?\d[\d,. ]*\d(?:\s?(?:million|billion|thousand|bn|m|k)\b)?|\b\d[\d,.]*\d?(?:\s?(?:million|billion|thousand))?\s?(?:dollars?|euros?|usd|eur|gbp|pounds?)\b)"),
            percent: re(r"(?i)\b\d+(?:[.,]\d+)?\s?(?:%|percent\b|per cent\b|por ciento\b|prozent\b|pour cent\b)"),
            quantity: re(r"(?i)\b\d+(?:[.,]\d+)?\s?(?:kg|km|cm|mm|ms|kb|mb|gb|tb|gib|mib|hours?|hrs?|minutes?|mins?|seconds?|days?|weeks?|months?|years?|requests?|items?|d[ií]as|semanas|horas|meses|a[ñn]os|tage|wochen|stunden|jours|semaines|heures)\b"),
            proper: re(NAME),
            kv_row: re(r"^\s*Row \d+:\s*(.+)$"),
            kv_line: re(r"^\s*([A-Za-z][A-Za-z _-]{1,28}):\s+(\S.*)$"),
            led_by: re(&format!(r"({NAME})\s+(?:is|was|are)\s+(?:led|managed|owned|run|headed|overseen)\s+by\s+({NAME})")),
            leads: re(&format!(r"({NAME})\s+(?:leads|manages|runs|heads|oversees|owns)\s+({NAME})")),
            located: re(&format!(r"({NAME})\s+(?:is|are)\s+(?:based|located|headquartered)\s+in\s+({NAME})")),
            reports: re(&format!(r"({NAME})\s+reports\s+to\s+({NAME})")),
            responsible: re(&format!(r"({NAME})\s+(?:is|are)\s+(?:responsible|accountable|in\s+charge)\s+(?:for|of)\s+(?:the\s+)?([^.;\n]{{3,60}})")),
            owns: re(&format!(r"({NAME})\s+owns\s+(?:the\s+)?([a-z][^.;\n]{{3,60}})")),
        }
    })
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn norm_key(s: &str) -> String {
    let l = collapse(&s.to_lowercase());
    l.strip_suffix("'s").or_else(|| l.strip_suffix("’s")).unwrap_or(&l).to_string()
}

/// Parse "2.4 million" style amounts into a plain number string.
fn amount_value(s: &str) -> String {
    let lower = s.to_lowercase();
    let mult = if lower.contains("billion") || lower.ends_with("bn") { 1e9 } else if lower.contains("million") || lower.trim_end().ends_with('m') { 1e6 } else if lower.contains("thousand") || lower.trim_end().ends_with('k') { 1e3 } else { 1.0 };
    let digits: String = {
        let mut num = String::new();
        let mut seen = false;
        for c in lower.chars() {
            if c.is_ascii_digit() || ((c == ',' || c == '.') && seen) {
                num.push(c);
                seen = true;
            } else if c == ' ' && seen && num.chars().last().is_some_and(|l| l.is_ascii_digit()) {
                // a space inside a number only continues it if followed by exactly 3 digits (checked loosely)
                num.push(' ');
            } else if seen {
                break;
            }
        }
        num.trim().to_string()
    };
    let cleaned = if digits.matches(',').count() == 1 && digits.rsplit_once(',').is_some_and(|(_, f)| f.len() <= 2) { digits.replace(',', ".") } else { digits.replace([',', ' '], "") };
    match cleaned.parse::<f64>() {
        Ok(v) => {
            let total = v * mult;
            if (total - total.round()).abs() < 1e-9 { format!("{}", total.round() as i128) } else { format!("{total}") }
        }
        Err(_) => cleaned,
    }
}

fn currency(s: &str) -> &'static str {
    let l = s.to_lowercase();
    if l.contains('$') || l.contains("dollar") || l.contains("usd") { "usd" } else if l.contains('€') || l.contains("euro") || l.contains("eur") { "eur" } else if l.contains('£') || l.contains("pound") || l.contains("gbp") { "gbp" } else if l.contains('¥') { "jpy" } else { "?" }
}

const SENTENCE_STARTERS: &[&str] = &[
    "the", "a", "an", "this", "that", "these", "those", "it", "its", "he", "she", "we", "they", "you", "i", "our", "your", "their", "his", "her",
    "in", "on", "at", "for", "from", "to", "by", "with", "of", "and", "or", "but", "if", "when", "while", "where", "what", "who", "whom", "why", "how",
    "which", "however", "also", "then", "there", "here", "after", "before", "during", "since", "because", "although", "all", "each", "every", "some",
    "any", "no", "not", "yes", "row", "page", "slide", "sheet", "section", "table", "figure", "note", "notes", "see", "please", "attendees", "decisions",
    "action", "risks", "owner", "launch", "budget", "date", "status", "name", "total", "summary", "introduction", "conclusion", "appendix", "chapter",
    "el", "la", "los", "las", "un", "una", "de", "del", "en", "y", "o", "que", "se", "por", "para", "con", "der", "die", "das", "ein", "eine", "und", "oder",
    "le", "les", "des", "du", "et", "ou", "dans", "pour", "sur",
];

/// Titles. Alone they are noise ("Mrs"), but "Mr Hope" keeps its title, so this only applies to single words.
const HONORIFICS: &[&str] = &["mr", "mrs", "ms", "dr", "miss", "sir", "madam"];

/// Interjections and replies that are never a name, wherever they appear ("Yeah", "Hmm").
const INTERJECTIONS: &[&str] = &[
    "well", "yeah", "yes", "yep", "nope", "hey", "hi", "hello", "okay", "ok", "alright", "oh", "ah", "uh", "um", "hmm", "huh", "wow", "nah", "ohh", "ahh", "ooh",
    "mmm", "c'mon", "gee", "please", "sorry", "thanks", "thank", "excuse", 
];

/// Words that open a spoken line ("JERRY: Look, ...") and are grammar there, but are real words,
/// places or names elsewhere ("pray to God", "from Paris to Nice"). Dropped only at the start of
/// a sentence or spoken line. Words that are also common given names (Will, May, Grace) are left out.
const LINE_OPENERS: &[&str] = &[
    "look", "really", "come", "now", "just", "right", "wait", "maybe", "let", "did", "are", "is", "was", "were", "do", "does", "have", "has", "had", "can", "could",
    "would", "should", "shall", "might", "must", "listen", "sure", "so", "why", "no", "not", "never", "ever", "stop", "go", "get", "take", "give", "tell", "see", "say",
    "make", "know", "think", "want", "good", "great", "fine", "nice", "setting", "scene", "god", "hold", "hang", "easy", "nothing", "everything", "something", "anything",
    "everybody", "somebody", "nobody", "anybody", "all", "cut", "fade", "boy", "back", "like", "one", "two", "three", "here", "there", "then", "too", "very", "still",
    "again", "once", "actually", "anyway", "besides", "because", "although",
];

/// Contractions ("I'm", "It's", "Don't") are grammar, not names. A possessive
/// of an actual noun ("Monk's") is kept.
fn is_contraction(w: &str) -> bool {
    let l = w.to_lowercase().replace('\u{2019}', "'");
    let Some((stem, suffix)) = l.split_once('\'') else { return false };
    match suffix {
        "m" | "ll" | "ve" | "re" | "d" | "t" => true,
        "s" => matches!(stem, "it" | "that" | "he" | "she" | "what" | "there" | "here" | "let" | "who" | "where" | "how" | "when" | "why" | "everybody" | "somebody" | "nobody" | "everyone" | "someone" | "one"),
        _ => false,
    }
}

fn is_stopword_cap(w: &str) -> bool {
    SENTENCE_STARTERS.contains(&w.to_lowercase().as_str()) || is_month_or_day(w)
}

/// True when byte offset `i` begins a sentence or list item.
fn at_sentence_start(text: &str, i: usize) -> bool {
    let before = text[..i].trim_end_matches([' ', '\t']);
    match before.chars().last() {
        None => true,
        Some(c) => matches!(c, '.' | '!' | '?' | '\n' | '•' | '-' | '*' | '|') || before.ends_with(':') && false,
    }
}

/// True when `i` begins a sentence or a spoken line (after a speaker label,
/// opening bracket or quote). A comma does not count: "Paris, Nice" is a list.
fn starts_utterance(text: &str, i: usize) -> bool {
    at_sentence_start(text, i) || text[..i].trim_end_matches([' ', '\t']).ends_with([':', '(', '[', '"', '“'])
}

fn classify_proper(phrase: &str) -> &'static str {
    let first = phrase.split_whitespace().next().unwrap_or("");
    let last = phrase.split_whitespace().last().unwrap_or("");
    if first.eq_ignore_ascii_case("project") && phrase.split_whitespace().count() >= 2 {
        "project"
    } else if matches!(last.to_lowercase().as_str(), "inc" | "inc." | "ltd" | "ltd." | "llc" | "gmbh" | "ag" | "corp" | "corp." | "corporation" | "company" | "co." | "group" | "labs" | "university" | "institute" | "foundation" | "bank" | "capital" | "analytics" | "logistics" | "foods" | "media" | "energy" | "health" | "airlines" | "systems" | "technologies") {
        "organization"
    } else {
        "name"
    }
}

/// All entity mentions in `text`, with byte offsets into it.
pub fn extract_mentions(text: &str) -> Vec<Mention> {
    let p = patterns();
    let mut cands: Vec<(usize, Mention)> = Vec::new(); // (priority, mention)
    let push = |cands: &mut Vec<(usize, Mention)>, prio: usize, kind: &'static str, m: regex::Match<'_>, norm: String| {
        cands.push((prio, Mention { kind, value: m.as_str().trim().to_string(), norm, start: m.start(), end: m.end() }));
    };
    for m in p.email.find_iter(text) {
        push(&mut cands, 0, "email", m, m.as_str().to_lowercase());
    }
    for m in p.url.find_iter(text) {
        let trimmed = m.as_str().trim_end_matches(['.', ',', ';', ':']);
        cands.push((0, Mention { kind: "url", value: trimmed.to_string(), norm: trimmed.to_lowercase(), start: m.start(), end: m.start() + trimmed.len() }));
    }
    for m in p.iso.find_iter(text) {
        push(&mut cands, 1, "date", m, m.as_str().to_string());
    }
    for c in p.dmy.captures_iter(text) {
        let (d, mo, y) = (c[1].parse::<u32>().unwrap_or(0), month_num(&c[2]).unwrap_or(0), &c[3]);
        if (1..=31).contains(&d) && mo > 0 {
            push(&mut cands, 1, "date", c.get(0).unwrap(), format!("{y}-{mo:02}-{d:02}"));
        }
    }
    for c in p.mdy.captures_iter(text) {
        let (d, mo, y) = (c[2].parse::<u32>().unwrap_or(0), month_num(&c[1]).unwrap_or(0), &c[3]);
        if (1..=31).contains(&d) && mo > 0 {
            push(&mut cands, 1, "date", c.get(0).unwrap(), format!("{y}-{mo:02}-{d:02}"));
        }
    }
    for c in p.month_year.captures_iter(text) {
        if let Some(mo) = month_num(&c[1]) {
            push(&mut cands, 2, "date", c.get(0).unwrap(), format!("{}-{mo:02}", &c[2]));
        }
    }
    for m in p.money.find_iter(text) {
        let n = format!("{} {}", amount_value(m.as_str()), currency(m.as_str()));
        push(&mut cands, 1, "money", m, n);
    }
    for m in p.percent.find_iter(text) {
        push(&mut cands, 1, "percent", m, format!("{}%", amount_value(m.as_str())));
    }
    for m in p.quantity.find_iter(text) {
        let unit: String = m.as_str().chars().filter(|c| c.is_alphabetic()).collect::<String>().to_lowercase();
        push(&mut cands, 3, "quantity", m, format!("{} {}", amount_value(m.as_str()), unit.trim_end_matches('s')));
    }
    for m in p.proper.find_iter(text) {
        let mut toks: Vec<(usize, &str)> = Vec::new();
        let mut off = m.start();
        for t in m.as_str().split_whitespace() {
            let pos = text[off..].find(t).map_or(off, |i| off + i);
            toks.push((pos, t));
            off = pos + t.len();
        }
        // Drop leading function words ("The Aurora X1" -> "Aurora X1").
        while toks.first().is_some_and(|(_, t)| is_stopword_cap(t)) && toks.len() > 1 {
            toks.remove(0);
        }
        // Contractions ("It's Kramer") and, where a spoken line begins ("JERRY: Well Kramer"),
        // interjections are grammar too.
        while toks.len() > 1 && toks.first().is_some_and(|(pos, t)| is_contraction(t) || (INTERJECTIONS.contains(&t.to_lowercase().as_str()) || (LINE_OPENERS.contains(&t.to_lowercase().as_str()) && starts_utterance(text, *pos)))) {
            toks.remove(0);
        }
        // Drop trailing month/day names and function words.
        while toks.len() > 1 && toks.last().is_some_and(|(_, t)| is_stopword_cap(t)) {
            toks.pop();
        }
        // "Puddy's" and "Puddy" are the same person: drop a trailing possessive.
        let mut stopword_possessive = false;
        if let Some((pos, t)) = toks.last_mut() {
            let stem = t.strip_suffix("'s").or_else(|| t.strip_suffix("\u{2019}s"));
            stopword_possessive = stem.is_some_and(is_stopword_cap);
            if let Some(stem) = stem.filter(|s| !s.is_empty() && !is_stopword_cap(s)) {
                *t = &text[*pos..*pos + stem.len()];
            }
        }
        let (start, end) = (toks[0].0, toks.last().map(|(p, t)| p + t.len()).unwrap());
        let phrase = &text[start..end];
        let single = toks.len() == 1;
        let t0 = toks[0].1;
        if single {
            if is_stopword_cap(t0) || t0.chars().count() < 3 && !t0.chars().any(|c| c.is_ascii_digit()) {
                continue;
            }
            let lower = t0.to_lowercase();
            // "Monday's" is a day, not a name; "God" is only grammar when it opens a line.
            if stopword_possessive || HONORIFICS.contains(&lower.as_str()) || is_contraction(t0) || INTERJECTIONS.contains(&lower.as_str()) || (LINE_OPENERS.contains(&lower.as_str()) && starts_utterance(text, start)) {
                continue;
            }
            // A lone capitalized word at the start of a sentence is usually just grammar.
            if at_sentence_start(text, start) && !t0.chars().any(|c| c.is_ascii_digit()) {
                continue;
            }
            // Quarter labels and similar tokens are not entities.
            if t0.len() <= 3 && t0.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) {
                continue;
            }
        }
        let kind = classify_proper(phrase);
        cands.push((4, Mention { kind, value: phrase.to_string(), norm: norm_key(phrase), start, end }));
    }
    // Accept in priority order, never overlapping an accepted span.
    cands.sort_by_key(|(prio, m)| (*prio, m.start, std::cmp::Reverse(m.end - m.start)));
    let mut accepted: Vec<Mention> = Vec::new();
    for (_, m) in cands {
        if !accepted.iter().any(|a| m.start < a.end && a.start < m.end) {
            accepted.push(m);
        }
    }
    accepted.sort_by_key(|m| m.start);
    accepted
}

// --------------------------------------------------------------- relations

/// Sentence byte ranges: split after `.`, `!` or `?` that is followed by
/// whitespace or the end (so "6.6 million" stays whole), and at newlines.
fn sentence_spans(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    for (i, c) in text.char_indices() {
        let end = i + c.len_utf8();
        let boundary = c == '\n' || (matches!(c, '.' | '!' | '?') && bytes.get(end).is_none_or(|b| b.is_ascii_whitespace()));
        if boundary {
            out.push((start, end));
            start = end;
        }
    }
    if start < text.len() {
        out.push((start, text.len()));
    }
    out
}

fn predicate_key(k: &str) -> String {
    collapse(&k.to_lowercase().replace(['_', '-'], " "))
}

fn name_mention(_text: &str, start: usize, end: usize, v: &str) -> Mention {
    let v = v.trim();
    Mention { kind: classify_proper(v), value: v.to_string(), norm: norm_key(v), start, end }
}

/// Relationships stated in a chunk. `heading` is the section/slide title the
/// chunk belongs to (used as the subject of "Key: Value" lines).
pub fn extract_relations(text: &str, heading: Option<&str>, mentions: &[Mention]) -> Vec<Relation> {
    let p = patterns();
    let mut out = Vec::new();

    // Table rows: "Row 3: company: Bramble Logistics | city: Cork | ..."
    for line in text.lines() {
        if let Some(c) = p.kv_row.captures(line) {
            let pairs: Vec<(String, String)> = c[1]
                .split(" | ")
                .filter_map(|kv| kv.split_once(": "))
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                .filter(|(_, v)| !v.is_empty())
                .collect();
            if let Some((_, subject)) = pairs.first() {
                let at = text.find(line).unwrap_or(0);
                let s = Mention { kind: classify_proper(subject), value: subject.clone(), norm: norm_key(subject), start: at, end: at + line.len() };
                for (k, v) in pairs.iter().skip(1) {
                    out.push(Relation { subject: s.clone(), predicate: predicate_key(k), object_text: v.clone(), object: None, evidence: collapse(line), basis: "table" });
                }
            }
        }
    }

    // "Key: Value" lines under a heading that looks like a name
    if let Some(h) = heading.map(str::trim).filter(|h| !h.is_empty() && h.split_whitespace().count() <= 6 && h.chars().next().is_some_and(char::is_uppercase)) {
        let hs = Mention { kind: classify_proper(h), value: h.to_string(), norm: norm_key(h), start: 0, end: 0 };
        for line in text.lines() {
            if line.trim_start().starts_with("Row ") {
                continue;
            }
            if let Some(c) = p.kv_line.captures(line) {
                out.push(Relation { subject: hs.clone(), predicate: predicate_key(&c[1]), object_text: c[2].trim().to_string(), object: None, evidence: collapse(line), basis: "keyvalue" });
            }
        }
    }

    // Sentence patterns
    for (s_off, s_end) in sentence_spans(text) {
        let sentence = &text[s_off..s_end];
        let ev = collapse(sentence);
        if ev.len() < 8 {
            continue;
        }
        let at = |m: &regex::Match<'_>| (s_off + m.start(), s_off + m.end());
        let mk = |m: regex::Match<'_>| { let (a, b) = at(&m); name_mention(text, a, b, m.as_str()) };
        for c in p.led_by.captures_iter(sentence) {
            let (s, o) = (mk(c.get(1).unwrap()), mk(c.get(2).unwrap()));
            out.push(Relation { predicate: "led by".into(), object_text: o.value.clone(), object: Some(o), subject: s, evidence: ev.clone(), basis: "pattern" });
        }
        for c in p.leads.captures_iter(sentence) {
            let (leader, thing) = (mk(c.get(1).unwrap()), mk(c.get(2).unwrap()));
            out.push(Relation { predicate: "led by".into(), object_text: leader.value.clone(), object: Some(leader), subject: thing, evidence: ev.clone(), basis: "pattern" });
        }
        for c in p.located.captures_iter(sentence) {
            let (s, o) = (mk(c.get(1).unwrap()), mk(c.get(2).unwrap()));
            out.push(Relation { predicate: "located in".into(), object_text: o.value.clone(), object: Some(o), subject: s, evidence: ev.clone(), basis: "pattern" });
        }
        for c in p.reports.captures_iter(sentence) {
            let (s, o) = (mk(c.get(1).unwrap()), mk(c.get(2).unwrap()));
            out.push(Relation { predicate: "reports to".into(), object_text: o.value.clone(), object: Some(o), subject: s, evidence: ev.clone(), basis: "pattern" });
        }
        for c in p.responsible.captures_iter(sentence) {
            let s = mk(c.get(1).unwrap());
            out.push(Relation { predicate: "responsible for".into(), object_text: collapse(&c[2]), object: None, subject: s, evidence: ev.clone(), basis: "pattern" });
        }
        for c in p.owns.captures_iter(sentence) {
            let s = mk(c.get(1).unwrap());
            out.push(Relation { predicate: "owns".into(), object_text: collapse(&c[2]), object: None, subject: s, evidence: ev.clone(), basis: "pattern" });
        }
        // budget / dates attached to the nearest preceding name in the sentence
        let in_sentence: Vec<&Mention> = mentions.iter().filter(|m| m.start >= s_off && m.end <= s_end).collect();
        let lower = sentence.to_lowercase();
        for m in &in_sentence {
            let pred = match m.kind {
                "money" if lower.contains("budget") => Some("budget"),
                "date" if ["launch", "planned for", "goes live", "go live", "ships", "due", "deadline", "release"].iter().any(|k| lower.contains(k)) => Some(if lower.contains("deadline") || lower.contains(" due") { "due date" } else { "launch date" }),
                _ => None,
            };
            if let Some(pred) = pred {
                // The sentence's topic: its first project or organization, else the nearest preceding name.
                let topic = in_sentence.iter().find(|x| matches!(x.kind, "project" | "organization") && x.end <= m.start).or_else(|| in_sentence.iter().rev().find(|x| x.kind == "name" && x.end <= m.start));
                if let Some(subj) = topic {
                    out.push(Relation { subject: (*subj).clone(), predicate: pred.into(), object_text: m.value.clone(), object: Some((*m).clone()), evidence: ev.clone(), basis: "pattern" });
                }
            }
        }
    }
    out
}

// --------------------------------------------------------------- summaries

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub title: Option<String>,
    pub summary: String,
    pub outline: Vec<String>,
    pub words: usize,
}

const STOP: &[&str] = &["the", "a", "an", "and", "or", "of", "to", "in", "on", "for", "is", "are", "was", "were", "be", "by", "with", "as", "at", "it", "this", "that", "from", "will", "may", "can", "has", "have", "had", "not", "but", "if", "their", "they", "we", "our", "you", "your"];

fn sentences_of(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut cur = String::new();
        let chars: Vec<char> = line.chars().collect();
        for (i, &c) in chars.iter().enumerate() {
            cur.push(c);
            if matches!(c, '.' | '!' | '?') && chars.get(i + 1).is_none_or(|n| n.is_whitespace()) {
                out.push(std::mem::take(&mut cur));
            }
        }
        if !cur.trim().is_empty() {
            out.push(cur);
        }
    }
    out.into_iter().map(|s| collapse(&s)).filter(|s| s.split_whitespace().count() >= 4).collect()
}

/// Extractive summary of a document. `segments` are (heading, text) pairs in
/// order; `kind` is the extractor kind (tables get a structural description).
pub fn summarize(path: &str, kind: &str, segments: &[(Option<String>, String)]) -> Summary {
    let full: String = segments.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join("\n");
    let words = full.split_whitespace().count();
    let mut outline: Vec<String> = Vec::new();
    for (h, _) in segments {
        if let Some(h) = h {
            if !outline.contains(h) {
                outline.push(h.clone());
            }
        }
    }
    outline.truncate(20);
    let title = outline.first().cloned().or_else(|| {
        full.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("Row ")).map(|l| l.chars().take(100).collect())
    }).or_else(|| path.rsplit('/').next().map(str::to_string));

    if matches!(kind, "csv" | "spreadsheet") {
        let first = full.lines().find(|l| l.starts_with("Row ")).unwrap_or("");
        let cols: Vec<String> = first.split_once(": ").map(|(_, r)| r).unwrap_or("").split(" | ").filter_map(|kv| kv.split_once(": ").map(|(k, _)| k.to_string())).collect();
        let rows = full.lines().filter(|l| l.starts_with("Row ")).count();
        let sheet = if kind == "spreadsheet" { format!(" in {} sheet(s)", outline.len().max(1)) } else { String::new() };
        let summary = format!("Table with {rows} data row(s){sheet}. Columns: {}.", cols.join(", "));
        return Summary { title, summary, outline, words };
    }
    if matches!(kind, "json" | "xml") {
        let keys: Vec<&str> = outline.iter().map(String::as_str).take(12).collect();
        let summary = format!("Structured {kind} data with {} top-level group(s){}", segments.len(), if keys.is_empty() { ".".into() } else { format!(": {}.", keys.join(", ")) });
        return Summary { title, summary, outline, words };
    }

    let sents = sentences_of(&full);
    if sents.is_empty() {
        let head: String = full.split_whitespace().take(40).collect::<Vec<_>>().join(" ");
        return Summary { title, summary: head, outline, words };
    }
    // Term frequencies over the document (stopwords removed).
    let mut tf: HashMap<String, f64> = HashMap::new();
    for w in full.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 2) {
        let w = w.to_lowercase();
        if !STOP.contains(&w.as_str()) {
            *tf.entry(w).or_default() += 1.0;
        }
    }
    let maxf = tf.values().cloned().fold(1.0, f64::max);
    let mut scored: Vec<(usize, f64)> = sents
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let ws: Vec<String> = s.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 2).map(str::to_lowercase).filter(|w| !STOP.contains(&w.as_str())).collect();
            // Count each distinct word once, and penalize repetition, so a line like
            // "Jerry, Jerry, Jerry, Jerry" cannot win just by repeating a frequent name.
            let distinct: std::collections::HashSet<&String> = ws.iter().collect();
            let variety = distinct.len() as f64 / ws.len().max(1) as f64;
            let score = distinct.iter().map(|w| tf.get(*w).copied().unwrap_or(0.0) / maxf).sum::<f64>() / (distinct.len().max(1) as f64).sqrt() * variety;
            let position = 1.0 / (1.0 + i as f64 * 0.35);
            let has_fact = if s.chars().any(|c| c.is_ascii_digit()) { 0.15 } else { 0.0 };
            let too_long = if s.len() > 300 { 0.5 } else { 1.0 };
            (i, (score + position + has_fact) * too_long)
        })
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut chosen: Vec<usize> = Vec::new();
    let mut len = 0;
    for (i, _) in scored {
        if chosen.len() >= 3 || len + sents[i].len() > 480 && !chosen.is_empty() {
            continue;
        }
        len += sents[i].len();
        chosen.push(i);
    }
    chosen.sort_unstable();
    Summary { title, summary: chosen.iter().map(|&i| sents[i].as_str()).collect::<Vec<_>>().join(" "), outline, words }
}
