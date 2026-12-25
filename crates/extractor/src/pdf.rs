use knowzip_knowledge::Location;
use lopdf::Document;

use crate::{ExtractError, Extractor, Segment};

/// PDF: one segment per page via lopdf's text extraction. Scanned/image-only
/// pages yield no text (OCR is not implemented) and are counted in the error
/// if no page has text at all.
pub struct Pdf;

/// "7", "Page 7", "page 7 of 12", "7/12", "- 7 -": a page number, whatever the number.
fn is_page_number(line: &str) -> bool {
    let l: String = line.to_lowercase().chars().filter(|c| !matches!(c, '-' | '–' | '—' | '.' | '[' | ']' | '(' | ')')).collect();
    let l = l.trim();
    let l = l.strip_prefix("page").unwrap_or(l).trim();
    let mut parts = l.splitn(2, |c: char| c == '/' || c == 'o').map(str::trim);
    let first = parts.next().unwrap_or("");
    let rest = parts.next().map(|r| r.trim_start_matches('f').trim());
    !first.is_empty() && first.len() <= 4 && first.chars().all(|c| c.is_ascii_digit()) && rest.is_none_or(|r| r.is_empty() || (r.len() <= 4 && r.chars().all(|c| c.is_ascii_digit())))
}

/// Short lines that appear verbatim on most pages (running headers and
/// footers) are not content and would pollute search and answers. Needs at
/// least three pages to judge and only matches exact repeats, so page-specific
/// lines that merely differ in a number ("Invoice 1001", "Invoice 1002") stay.
fn repeated_lines(pages: &[(u32, Vec<String>)]) -> std::collections::HashSet<String> {
    let mut found = std::collections::HashSet::new();
    if pages.len() < 3 {
        return found;
    }
    let mut counts: std::collections::HashMap<&str, usize> = Default::default();
    for (_, lines) in pages {
        let uniq: std::collections::HashSet<&str> = lines.iter().filter(|l| l.chars().count() <= 80).map(String::as_str).collect();
        for u in uniq {
            *counts.entry(u).or_default() += 1;
        }
    }
    let threshold = (pages.len() * 3).div_ceil(5); // 60% of pages
    for (line, n) in counts {
        if n >= threshold {
            found.insert(line.to_string());
        }
    }
    found
}

impl Extractor for Pdf {
    fn kind(&self) -> &'static str {
        "pdf"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["pdf"]
    }
    fn extract(&self, bytes: &[u8]) -> Result<Vec<Segment>, ExtractError> {
        let doc = Document::load_mem(bytes).map_err(|e| ExtractError(format!("cannot parse PDF: {e}")))?;
        if doc.is_encrypted() {
            return Err(ExtractError("PDF is encrypted".into()));
        }
        let pages = doc.get_pages();
        let mut raw: Vec<(u32, Vec<String>)> = Vec::new();
        for &number in pages.keys() {
            let Ok(text) = doc.extract_text(&[number]) else { continue };
            let lines: Vec<String> = text.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
            raw.push((number, lines));
        }
        let repeated = repeated_lines(&raw);
        let mut out = Vec::new();
        for (number, lines) in raw {
            let text = lines.into_iter().filter(|l| !repeated.contains(l) && !(pages.len() >= 3 && is_page_number(l))).collect::<Vec<_>>().join("\n");
            if !text.is_empty() {
                out.push(Segment { location: Location::Page { number }, heading: None, text });
            }
        }
        if out.is_empty() && !pages.is_empty() {
            return Err(ExtractError(format!(
                "no extractable text on {} page(s); scanned PDFs need OCR, which is not supported yet",
                pages.len()
            )));
        }
        Ok(out)
    }
}
