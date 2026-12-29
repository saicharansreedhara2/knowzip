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

/// "256 MB", "1.5 GB": decimal units, matching how file sizes are shown elsewhere.
pub fn human_size(n: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1000.0 && i < U.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 { format!("{n} B") } else if v >= 100.0 { format!("{v:.0} {}", U[i]) } else { format!("{v:.1} {}", U[i]) }
}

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

    /// Like [`Registry::extract`] with a custom cap on the text one file may produce
    /// (the default is [`MAX_EXTRACTED_TEXT`]).
    pub fn extract_limited(&self, path: &str, bytes: &[u8], max_text: usize) -> Outcome {
        self.run_with(path, bytes, true, max_text)
    }

    pub fn extract(&self, path: &str, bytes: &[u8]) -> Outcome {
        self.run(path, bytes, true)
    }

    fn run(&self, path: &str, bytes: &[u8], guard: bool) -> Outcome {
        self.run_with(path, bytes, guard, MAX_EXTRACTED_TEXT)
    }

    fn run_with(&self, path: &str, bytes: &[u8], guard: bool, max_text: usize) -> Outcome {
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
                if total > max_text {
                    return Outcome::Failed { kind: ex.kind(), reason: format!("it contains more text than the {} limit for one file, so it was not searched", human_size(max_text as u64)) };
                }
                Outcome::Extracted { kind: ex.kind(), segments }
            }
            Ok(Err(e)) => Outcome::Failed { kind: ex.kind(), reason: e.0 },
            Err(_) => Outcome::Failed { kind: ex.kind(), reason: "parser crashed on this file".into() },
        }
    }
}

/// If `bytes` look like UTF-16 (a byte order mark, or text whose every other byte
/// is NUL) return its code units' endianness: `true` for little endian.
fn utf16_endianness(bytes: &[u8]) -> Option<(bool, usize)> {
    match bytes {
        [0xFF, 0xFE, ..] => return Some((true, 2)),
        [0xFE, 0xFF, ..] => return Some((false, 2)),
        _ => {}
    }
    let head = &bytes[..bytes.len().min(4096) & !1];
    if head.len() < 8 {
        return None;
    }
    let pairs = head.len() / 2;
    let even_nul = head.iter().step_by(2).filter(|b| **b == 0).count();
    let odd_nul = head.iter().skip(1).step_by(2).filter(|b| **b == 0).count();
    // Western text in UTF-16 has NUL in one byte of nearly every pair and none in the other.
    if odd_nul * 10 >= pairs * 6 && even_nul * 20 <= pairs {
        Some((true, 0))
    } else if even_nul * 10 >= pairs * 6 && odd_nul * 20 <= pairs {
        Some((false, 0))
    } else {
        None
    }
}

/// A charset named in the first bytes of the file (`<meta charset=..>`, `<?xml encoding=".."?>`).
fn declared_charset(bytes: &[u8]) -> Option<&'static encoding_rs::Encoding> {
    let head = &bytes[..bytes.len().min(2048)];
    let head: String = head.iter().map(|&b| if b.is_ascii() { b as char } else { ' ' }).collect::<String>().to_ascii_lowercase();
    for key in ["charset=", "encoding="] {
        if let Some(i) = head.find(key) {
            let rest = head[i + key.len()..].trim_start_matches(['"', '\'', ' ']);
            let label: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.')).collect();
            if let Some(enc) = encoding_rs::Encoding::for_label(label.as_bytes()) {
                return Some(enc);
            }
        }
    }
    None
}

/// Share of C0 (except tab, newline, CR, form feed) and C1 control characters.
fn too_many_controls(text: &str) -> bool {
    let (mut bad, mut n) = (0usize, 0usize);
    for c in text.chars() {
        n += 1;
        if (c < ' ' && !matches!(c, '\t' | '\n' | '\r' | '\u{0C}')) || ('\u{80}'..='\u{9F}').contains(&c) {
            bad += 1;
        }
    }
    bad * 100 > n.max(1)
}

/// Decode `bytes` to text. Returns the text and, when the bytes were not plain
/// UTF-8, how they were read (for example "Shift_JIS (guessed)"), so the caller
/// can say so. Text is never silently turned into gibberish: when the encoding
/// cannot be determined with confidence, or the result is full of control
/// characters, the file is refused instead.
pub(crate) fn decode_text_noted(bytes: &[u8]) -> Result<(std::borrow::Cow<'_, str>, Option<String>), ExtractError> {
    use std::borrow::Cow;
    if let Some((le, skip)) = utf16_endianness(bytes) {
        let units: Vec<u16> = bytes[skip..].as_chunks::<2>().0.iter().map(|c| if le { u16::from_le_bytes(*c) } else { u16::from_be_bytes(*c) }).collect();
        let text = String::from_utf16_lossy(&units);
        // Real UTF-16 text decodes to almost no replacement characters, NULs or control characters.
        let bad = text.chars().filter(|c| *c == '\u{FFFD}' || *c == '\0').count();
        if bad * 100 > text.chars().count().max(1) || too_many_controls(&text) {
            return Err(ExtractError("not readable UTF-16 text (binary file?)".into()));
        }
        return Ok((Cow::Owned(text), Some("UTF-16".into())));
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    if bytes.contains(&0) {
        return Err(ExtractError("contains NUL bytes (binary file?)".into()));
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Ok((Cow::Borrowed(s), None));
    }
    // Not UTF-8. Prefer what the file itself declares; otherwise detect, and only trust a confident guess.
    let (enc, how) = match declared_charset(bytes) {
        Some(e) => (e, "declared"),
        None => {
            let mut d = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
            d.feed(&bytes[..bytes.len().min(1 << 20)], bytes.len() <= 1 << 20);
            // A guess is always labelled as one (see `Registry::encoding_note`); it is only
            // used when the text really reads as that encoding (checked below).
            (d.guess(None, chardetng::Utf8Detection::Deny), "guessed")
        }
    };
    let (text, _, had_errors) = enc.decode(bytes);
    if (had_errors && text.chars().filter(|c| *c == '\u{FFFD}').count() * 100 > text.chars().count().max(1)) || too_many_controls(&text) {
        return Err(ExtractError(format!("it does not read as {} text, so it was not searched", enc.name())));
    }
    Ok((Cow::Owned(text.into_owned()), Some(format!("{} ({how})", enc.name()))))
}

pub(crate) fn decode_text(bytes: &[u8]) -> Result<std::borrow::Cow<'_, str>, ExtractError> {
    decode_text_noted(bytes).map(|(t, _)| t)
}

impl Registry {
    /// How the file's text was decoded when it was not plain UTF-8 (for example
    /// "windows-1252 (guessed)"), or `None` for UTF-8 and for files that are not text.
    pub fn encoding_note(&self, path: &str, bytes: &[u8]) -> Option<String> {
        let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        if !matches!(ext.as_str(), "txt" | "text" | "log" | "md" | "markdown" | "csv" | "tsv" | "json" | "xml" | "html" | "htm" | "rst" | "ini" | "cfg" | "toml" | "yaml" | "yml") {
            return None;
        }
        decode_text_noted(bytes).ok().and_then(|(_, note)| note)
    }
}
