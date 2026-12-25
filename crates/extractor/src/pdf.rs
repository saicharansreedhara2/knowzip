use knowzip_knowledge::Location;
use lopdf::Document;

use crate::{ExtractError, Extractor, Segment};

/// PDF: one segment per page via lopdf's text extraction. Scanned/image-only
/// pages yield no text (OCR is not implemented) and are counted in the error
/// if no page has text at all.
pub struct Pdf;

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
        let mut out = Vec::new();
        for &number in pages.keys() {
            let Ok(text) = doc.extract_text(&[number]) else { continue };
            let text: String = text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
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
