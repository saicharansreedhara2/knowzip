//! The built-in model catalogue. Every entry was checked against the
//! publisher's page (license, size, SHA-256) and is pinned to an exact
//! repository revision, so its checksum stays valid.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Generation,
    Embedding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Default,
    Recommended,
    Optional,
}

/// Attention geometry used to estimate KV-cache memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Arch {
    pub layers: u64,
    pub kv_heads: u64,
    pub head_dim: u64,
    pub max_context: u64,
    /// Hybrid/sliding attention: only some layers keep a full KV cache, so
    /// the estimate for this model is an upper bound.
    pub hybrid: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFile {
    /// File name inside the model's directory.
    pub name: String,
    pub url: String,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub repo: String,
    pub revision: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelEntry {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    pub publisher: String,
    pub license: String,
    pub params_billion: f64,
    pub quantization: String,
    pub runtime: String,
    pub tier: Tier,
    pub notes: String,
    pub arch: Option<Arch>,
    pub files: Vec<ModelFile>,
    pub source: Source,
    pub verified: String,
}

impl ModelEntry {
    pub fn download_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size_bytes).sum()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Catalog {
    pub schema: u32,
    pub generated: String,
    pub models: Vec<ModelEntry>,
}

#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    #[error("catalog is not valid JSON: {0}")]
    Parse(String),
    #[error("invalid catalog entry {id}: {why}")]
    Invalid { id: String, why: String },
}

const BUILTIN: &str = include_str!("catalog.json");

impl Catalog {
    pub fn builtin() -> Self {
        Self::from_json(BUILTIN).expect("built-in catalog is valid (checked by tests)")
    }

    pub fn from_json(s: &str) -> Result<Self, CatalogError> {
        let c: Catalog = serde_json::from_str(s).map_err(|e| CatalogError::Parse(e.to_string()))?;
        c.validate()?;
        Ok(c)
    }

    pub fn get(&self, id: &str) -> Option<&ModelEntry> {
        self.models.iter().find(|m| m.id == id)
    }

    pub fn of_kind(&self, kind: Kind) -> impl Iterator<Item = &ModelEntry> {
        self.models.iter().filter(move |m| m.kind == kind)
    }

    pub fn validate(&self) -> Result<(), CatalogError> {
        let mut seen = std::collections::HashSet::new();
        for m in &self.models {
            let bad = |why: &str| Err(CatalogError::Invalid { id: m.id.clone(), why: why.to_string() });
            if !seen.insert(&m.id) {
                return bad("duplicate id");
            }
            if m.id.is_empty() || !m.id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_')) {
                return bad("id must be file-name safe");
            }
            if m.license.is_empty() || m.publisher.is_empty() {
                return bad("license and publisher are required");
            }
            if m.files.is_empty() {
                return bad("no files");
            }
            if m.kind == Kind::Generation && m.arch.is_none() {
                return bad("generation models need architecture data for memory estimates");
            }
            for f in &m.files {
                let name_ok = !f.name.is_empty() && !f.name.contains(['/', '\\']) && f.name != ".." && f.name != ".";
                if !name_ok {
                    return bad("unsafe file name");
                }
                if f.sha256.len() != 64 || !f.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return bad("sha256 must be 64 hex characters");
                }
                if f.size_bytes == 0 {
                    return bad("size must be known");
                }
                if !(f.url.starts_with("https://") && f.url.contains("/resolve/") && !f.url.contains("/resolve/main/")) {
                    return bad("download URLs must be https and pinned to a revision");
                }
            }
        }
        Ok(())
    }
}
