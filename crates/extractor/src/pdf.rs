use knowzip_knowledge::Location;
use lopdf::Document;

use crate::{ExtractError, Extractor, Segment};

/// PDF: one segment per page via lopdf's text extraction. Scanned/image-only
/// pages yield no text (OCR is not implemented) and are counted in the error
/// if no page has text at all.
pub struct Pdf;

/// A line with digits masked, so "Page 3 of 9" and "Page 4 of 9" compare equal.
fn shape(line: &str) -> String {
    line.chars().map(|c| if c.is_ascii_digit() { '#' } else { c }).collect()
}

/// Short lines that recur on most pages (running headers, footers, page
/// numbers) are not content and would pollute search and answers. Needs at
/// least three pages to judge, and only ever removes short lines.
fn repeated_lines(pages: &[(u32, Vec<String>)]) -> std::collections::HashSet<String> {
    let mut found = std::collections::HashSet::new();
    if pages.len() < 3 {
        return found;
    }
    let mut counts: std::collections::HashMap<String, usize> = Default::default();
    for (_, lines) in pages {
        let uniq: std::collections::HashSet<String> = lines.iter().filter(|l| l.chars().count() <= 80).map(|l| shape(l)).collect();
        for u in uniq {
            *counts.entry(u).or_default() += 1;
        }
    }
    let threshold = (pages.len() * 3).div_ceil(5); // 60% of pages
    for (line, n) in counts {
        if n >= threshold {
            found.insert(line);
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
            let text = lines.into_iter().filter(|l| !repeated.contains(&shape(l))).collect::<Vec<_>>().join("\n");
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
