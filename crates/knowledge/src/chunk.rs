use serde::{Deserialize, Serialize};

/// Where inside a source file a piece of content came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Location {
    Document,
    Section { path: String },
    Rows { start: u64, end: u64 },
    Page { number: u32 },
    Slide { number: u32 },
    Sheet { name: String, range: String },
}

impl std::fmt::Display for Location {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Location::Document => write!(f, "document"),
            Location::Section { path } => write!(f, "section \"{path}\""),
            Location::Rows { start, end } if start == end => write!(f, "row {start}"),
            Location::Rows { start, end } => write!(f, "rows {start}-{end}"),
            Location::Page { number } => write!(f, "page {number}"),
            Location::Slide { number } => write!(f, "slide {number}"),
            Location::Sheet { name, range } => write!(f, "sheet {name} {range}"),
        }
    }
}

/// A retrievable passage with full provenance. `byte_start..byte_end` index
/// into the extracted text of the located segment, not the raw file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chunk {
    pub id: i64,
    pub path: String,
    pub location: Location,
    pub heading: Option<String>,
    pub text: String,
    /// SHA-256 of `text`.
    pub hash: String,
    pub byte_start: u64,
    pub byte_end: u64,
}
