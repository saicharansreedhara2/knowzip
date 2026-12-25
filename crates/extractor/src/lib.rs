//! Format-specific content extraction. Each extractor turns raw file bytes
//! into located text segments; chunking happens later in the indexer.

#![forbid(unsafe_code)]

mod csv_ex;
mod docx;
mod html_ex;
mod json_ex;
mod markdown;
mod pdf;
mod pptx;
mod rtf;
mod sections;
mod text;
mod xlsx;
mod xml_ex;
mod xml_util;

use knowzip_knowledge::Location;

/// A contiguous piece of extracted text with its source location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub location: Location,
    pub heading: Option<String>,
    pub text: String,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct ExtractError(pub String);

pub trait Extractor: Send + Sync {
    /// Short label stored as the file's `kind` in the catalog.
    fn kind(&self) -> &'static str;
    fn extensions(&self) -> &'static [&'static str];
    fn extract(&self, bytes: &[u8]) -> Result<Vec<Segment>, ExtractError>;
}

#[derive(Debug)]
pub enum Outcome {
    Extracted { kind: &'static str, segments: Vec<Segment> },
    /// No extractor handles this file type. Never silently dropped: callers
    /// must report it.
    Unsupported(String),
    /// An extractor exists but the file could not be processed.
    Failed { kind: &'static str, reason: String },
}

/// No file may yield more text than this, whatever its size on disk.
pub const MAX_EXTRACTED_TEXT: usize = 128 << 20;

pub struct Registry {
    extractors: Vec<Box<dyn Extractor>>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            extractors: vec![
                Box::new(markdown::Markdown),
                Box::new(docx::Docx),
                Box::new(pptx::Pptx),
                Box::new(xlsx::Spreadsheet),
                Box::new(pdf::Pdf),
                Box::new(rtf::Rtf),
                Box::new(html_ex::HtmlDoc),
                Box::new(xml_ex::Xml),
                Box::new(csv_ex::Csv),
                Box::new(json_ex::Json),
                Box::new(text::PlainText),
            ],
        }
    }
}

impl Registry {
    pub fn register(&mut self, e: Box<dyn Extractor>) {
        self.extractors.insert(0, e);
    }

    /// Like [`extract`](Self::extract) but panics propagate. For fuzzing and
    /// tests: a panic is a bug even though `extract` would contain it.
    pub fn extract_unguarded(&self, path: &str, bytes: &[u8]) -> Outcome {
        self.run(path, bytes, false)
    }

    pub fn extract(&self, path: &str, bytes: &[u8]) -> Outcome {
        self.run(path, bytes, true)
    }

    fn run(&self, path: &str, bytes: &[u8], guard: bool) -> Outcome {
        let ext = path.rsplit('/').next().and_then(|f| f.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase());
        let Some(ext) = ext else {
            return Outcome::Unsupported("no file extension".into());
        };
        let Some(ex) = self.extractors.iter().find(|e| e.extensions().contains(&ext.as_str())) else {
            return Outcome::Unsupported(format!("no extractor for .{ext} files"));
        };
        // Parsers run on untrusted input; a panic in one must not take down the app.
        let run = if guard { std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ex.extract(bytes))) } else { Ok(ex.extract(bytes)) };
        match run {
            Ok(Ok(segments)) => {
                let total: usize = segments.iter().map(|s| s.text.len()).sum();
                if total > MAX_EXTRACTED_TEXT {
                    return Outcome::Failed { kind: ex.kind(), reason: format!("extracted text is larger than {MAX_EXTRACTED_TEXT} bytes; file not indexed") };
                }
                Outcome::Extracted { kind: ex.kind(), segments }
            }
            Ok(Err(e)) => Outcome::Failed { kind: ex.kind(), reason: e.0 },
            Err(_) => Outcome::Failed { kind: ex.kind(), reason: "parser crashed on this file".into() },
        }
    }
}

/// Decode UTF-8 (BOM tolerated), refusing binary content.
pub(crate) fn decode_text(bytes: &[u8]) -> Result<&str, ExtractError> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    if bytes.contains(&0) {
        return Err(ExtractError("contains NUL bytes (binary file?)".into()));
    }
    std::str::from_utf8(bytes).map_err(|_| ExtractError("not valid UTF-8".into()))
}
