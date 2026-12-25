use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Version of the `.knowzip/` layout written by this build.
pub const FORMAT_VERSION: u32 = 1;
/// Version of the catalog schema and chunking/index semantics.
/// Version 2 added summaries, entities, mentions and relations to the catalog.
pub const INDEX_VERSION: u32 = 2;
pub const MANIFEST_PATH: &str = ".knowzip/manifest.json";
pub const INTEGRITY_PATH: &str = ".knowzip/integrity.json";
pub const CATALOG_PATH: &str = ".knowzip/catalog.sqlite";

/// Size caps for metadata read into memory. A manifest lists every file, so
/// it can be large, but not gigabytes; vectors are 4 bytes per dimension per
/// passage.
pub const MAX_MANIFEST_BYTES: u64 = 64 << 20;
pub const MAX_VECTOR_BYTES: u64 = 1 << 30;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddingInfo {
    pub model: String,
    pub revision: String,
    pub dimensions: u32,
    pub normalized: bool,
    pub dtype: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsupportedFile {
    pub path: String,
    pub reason: String,
}

/// `.knowzip/manifest.json`.
///
/// Compatibility: readers accept any manifest whose `min_reader_version` is
/// <= their own `FORMAT_VERSION` and ignore unknown fields. Writers bump
/// `min_reader_version` only for changes old readers cannot safely interpret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format_version: u32,
    pub min_reader_version: u32,
    pub archive_id: String,
    pub created_unix: u64,
    pub generator: String,
    pub file_count: usize,
    pub total_size: u64,
    pub document_count: usize,
    pub chunk_count: usize,
    pub embedding: Option<EmbeddingInfo>,
    pub index_version: u32,
    pub features: Vec<String>,
    /// SHA-256 of every original file, keyed by archive path.
    pub content_hashes: BTreeMap<String, String>,
    pub unsupported: Vec<UnsupportedFile>,
    /// Entities and relationships recorded in the catalog (0 for archives
    /// written before they existed).
    #[serde(default)]
    pub entity_count: usize,
    #[serde(default)]
    pub relation_count: usize,
}

/// `.knowzip/integrity.json`: hashes of the other metadata files. Detects
/// corruption and accidental edits; it is not an authenticity signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Integrity {
    pub algorithm: String,
    pub files: BTreeMap<String, String>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ManifestError {
    #[error("manifest is not valid JSON: {0}")]
    Parse(String),
    #[error("archive needs KnowZIP format {needed} or newer (this build reads {have})")]
    TooNew { needed: u32, have: u32 },
    #[error("invalid manifest: {0}")]
    Invalid(String),
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Manifest {
    pub fn from_slice(bytes: &[u8]) -> Result<Self, ManifestError> {
        let m: Manifest =
            serde_json::from_slice(bytes).map_err(|e| ManifestError::Parse(e.to_string()))?;
        m.validate()?;
        Ok(m)
    }

    pub fn to_vec(&self) -> Vec<u8> {
        serde_json::to_vec_pretty(self).expect("manifest serializes")
    }

    pub fn validate(&self) -> Result<(), ManifestError> {
        let bad = |m: &str| Err(ManifestError::Invalid(m.to_string()));
        if self.min_reader_version > FORMAT_VERSION {
            return Err(ManifestError::TooNew { needed: self.min_reader_version, have: FORMAT_VERSION });
        }
        if self.format_version == 0 || self.min_reader_version == 0 {
            return bad("format versions start at 1");
        }
        if self.min_reader_version > self.format_version {
            return bad("min_reader_version exceeds format_version");
        }
        if self.archive_id.is_empty() {
            return bad("archive_id is empty");
        }
        if self.content_hashes.len() > self.file_count {
            return bad("more content hashes than files");
        }
        if let Some((p, _)) = self.content_hashes.iter().find(|(_, h)| !is_sha256_hex(h)) {
            return Err(ManifestError::Invalid(format!("bad hash for {p:?}")));
        }
        if let Some(e) = &self.embedding {
            if e.dimensions == 0 || e.model.is_empty() {
                return bad("embedding info incomplete");
            }
        }
        Ok(())
    }
}

impl Integrity {
    pub fn from_slice(bytes: &[u8]) -> Result<Self, ManifestError> {
        let i: Integrity =
            serde_json::from_slice(bytes).map_err(|e| ManifestError::Parse(e.to_string()))?;
        if i.algorithm != "sha256" || i.files.values().any(|h| !is_sha256_hex(h)) {
            return Err(ManifestError::Invalid("unsupported integrity data".into()));
        }
        Ok(i)
    }

    pub fn to_vec(&self) -> Vec<u8> {
        serde_json::to_vec_pretty(self).expect("integrity serializes")
    }
}
