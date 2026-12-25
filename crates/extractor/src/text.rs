use knowzip_knowledge::Location;

use crate::{decode_text, ExtractError, Extractor, Segment};

/// Plain text and source code. Code files are indexed as text for now;
/// AST-aware function/class extraction is a later refinement.
pub struct PlainText;

impl Extractor for PlainText {
    fn kind(&self) -> &'static str {
        "text"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &[
            "txt", "text", "log", "rst", "ini", "cfg", "toml", "yaml", "yml", "rs", "py", "js", "ts",
            "tsx", "jsx", "java", "kt", "c", "h", "cpp", "hpp", "cs", "go", "rb", "php", "swift",
            "sh", "sql",
        ]
    }
    fn extract(&self, bytes: &[u8]) -> Result<Vec<Segment>, ExtractError> {
        let text = decode_text(bytes)?;
        if text.trim().is_empty() {
            return Ok(vec![]);
        }
        Ok(vec![Segment { location: Location::Document, heading: None, text: text.to_string() }])
    }
}
