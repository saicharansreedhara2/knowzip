//! Small text helpers shared by validation and evidence assessment.

use std::collections::HashSet;

pub fn estimate_tokens(s: &str) -> usize {
    (s.split_whitespace().count() * 4).div_ceil(3)
}

pub fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

pub fn word_set(s: &str) -> HashSet<String> {
    words(s).into_iter().collect()
}

/// Numbers found in `s`, normalized so "40,000", "40 000" and "40000" agree
/// and a decimal comma ("0,30") equals a decimal point ("0.30").
pub fn numbers(s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let mut raw = String::new();
        while i < chars.len() {
            let c = chars[i];
            let next_digit = chars.get(i + 1).is_some_and(|n| n.is_ascii_digit());
            if c.is_ascii_digit() || ((c == ',' || c == '.' || c == ' ' || c == '\u{a0}' || c == '\u{202f}') && next_digit && !raw.is_empty()) {
                raw.push(c);
                i += 1;
            } else {
                break;
            }
        }
        out.push(normalize_number(&raw));
    }
    out
}

fn normalize_number(raw: &str) -> String {
    // A separator followed by exactly three digits (and more groups or the
    // end) is a thousands separator; otherwise ',' is a decimal mark.
    let parts: Vec<&str> = raw.split([',', '.', ' ', '\u{a0}', '\u{202f}']).collect();
    if parts.len() == 1 {
        return trim_zeros(raw);
    }
    let all_groups = parts[1..].iter().all(|p| p.len() == 3);
    let sep_is_space = raw.contains(' ') || raw.contains('\u{a0}') || raw.contains('\u{202f}');
    if all_groups && (parts.len() > 2 || sep_is_space || raw.contains(',')) {
        return trim_zeros(&parts.concat());
    }
    let (int, frac) = raw.rsplit_once([',', '.']).unwrap_or((raw, ""));
    let int: String = int.chars().filter(char::is_ascii_digit).collect();
    trim_zeros(&format!("{int}.{frac}"))
}

fn trim_zeros(s: &str) -> String {
    let s = s.trim_start_matches('0');
    let s = if s.is_empty() || s.starts_with('.') { format!("0{s}") } else { s.to_string() };
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

/// Split into sentences at `.`, `!`, `?` followed by whitespace, and at
/// newlines. Decimal points and abbreviations without a following space are
/// left intact.
pub fn sentences(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = s.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c == '\n' {
            if !cur.trim().is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            cur.clear();
            continue;
        }
        cur.push(c);
        if matches!(c, '.' | '!' | '?') && chars.get(i + 1).is_none_or(|n| n.is_whitespace()) {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out.into_iter().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
}

/// Crude suffix stripping so "connection" matches "connect" and "weeks"
/// matches "week". Deliberately simple and language-agnostic: it only ever
/// trims, so unrelated words do not collide.
pub fn stem(w: &str) -> String {
    let w = w.to_lowercase();
    for suf in ["ations", "ation", "ings", "ing", "ions", "ion", "ies", "es", "ed", "ly", "s"] {
        if let Some(base) = w.strip_suffix(suf) {
            if base.chars().count() >= 4 {
                return base.to_string();
            }
        }
    }
    w
}

pub fn stemmed_set(s: &str) -> HashSet<String> {
    words(s).iter().map(|w| stem(w)).collect()
}
