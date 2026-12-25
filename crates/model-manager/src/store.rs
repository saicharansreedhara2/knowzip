//! The on-disk model store, shared by every archive (models are never
//! copied into ZIPs). Layout: `<root>/<model-id>/<files>`, plus
//! `installed.json` per model, `active.json`, and `custom/` for imports.

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::catalog::{Catalog, Kind, ModelEntry};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unknown model {0:?}")]
    UnknownModel(String),
    #[error("{0}")]
    Invalid(String),
    #[error("checksum mismatch for {file}: expected {expected}, got {got}")]
    ChecksumMismatch { file: String, expected: String, got: String },
}

/// Platform default: `$KNOWZIP_MODELS`, else `$XDG_CACHE_HOME/knowzip/models`,
/// else `~/.cache/knowzip/models` (`%LOCALAPPDATA%\knowzip\models` on Windows).
pub fn default_root() -> PathBuf {
    if let Some(p) = std::env::var_os("KNOWZIP_MODELS") {
        return PathBuf::from(p);
    }
    if let Some(p) = std::env::var_os("XDG_CACHE_HOME") {
        return PathBuf::from(p).join("knowzip/models");
    }
    if cfg!(windows) {
        if let Some(p) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(p).join("knowzip").join("models");
        }
    }
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache/knowzip/models")
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    NotInstalled,
    /// An interrupted download: bytes already on disk (resumable).
    Partial { bytes: u64 },
    /// All files are present with the right sizes but were never verified.
    Present,
    /// Verified against the catalogue checksums.
    Installed,
    Corrupt(Vec<String>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledRecord {
    pub id: String,
    pub revision: String,
    pub license: String,
    pub verified_unix: u64,
    pub files: Vec<(String, u64, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomModel {
    pub id: String,
    pub display_name: String,
    pub file: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub imported_unix: u64,
    /// Never assumed: imported models are not verified against any publisher.
    pub license: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Active {
    generation: Option<String>,
    embedding: Option<String>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub struct ModelStore {
    root: PathBuf,
}

impl ModelStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn model_dir(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }

    pub fn status(&self, m: &ModelEntry) -> Status {
        let dir = self.model_dir(&m.id);
        let mut partial = 0;
        let mut missing = false;
        let mut problems = Vec::new();
        for f in &m.files {
            let p = dir.join(&f.name);
            match fs::metadata(&p) {
                Ok(md) if md.len() == f.size_bytes => {}
                Ok(md) => problems.push(format!("{} has size {} (expected {})", f.name, md.len(), f.size_bytes)),
                Err(_) => {
                    missing = true;
                    partial += fs::metadata(dir.join(format!("{}.part", f.name))).map_or(0, |md| md.len());
                }
            }
        }
        if !problems.is_empty() {
            return Status::Corrupt(problems);
        }
        if missing {
            let done: u64 = m.files.iter().filter_map(|f| fs::metadata(dir.join(&f.name)).ok()).map(|md| md.len()).sum();
            let bytes = partial + done;
            return if bytes > 0 { Status::Partial { bytes } } else { Status::NotInstalled };
        }
        if dir.join("installed.json").is_file() { Status::Installed } else { Status::Present }
    }

    /// Re-hash every file. On success writes the verification record, which
    /// also "adopts" files that were placed manually.
    pub fn verify(&self, m: &ModelEntry) -> Result<Vec<String>, StoreError> {
        let dir = self.model_dir(&m.id);
        let mut problems = Vec::new();
        let mut files = Vec::new();
        for f in &m.files {
            let p = dir.join(&f.name);
            match sha256_file(&p) {
                Ok(h) if h == f.sha256 => files.push((f.name.clone(), f.size_bytes, h)),
                Ok(h) => problems.push(format!("{}: checksum {} does not match the catalogue ({})", f.name, &h[..12], &f.sha256[..12])),
                Err(e) => problems.push(format!("{}: {e}", f.name)),
            }
        }
        if problems.is_empty() {
            self.write_record(m, files)?;
        } else {
            let _ = fs::remove_file(dir.join("installed.json"));
        }
        Ok(problems)
    }

    pub(crate) fn write_record(&self, m: &ModelEntry, files: Vec<(String, u64, String)>) -> Result<(), StoreError> {
        let rec = InstalledRecord { id: m.id.clone(), revision: m.source.revision.clone(), license: m.license.clone(), verified_unix: now(), files };
        fs::write(self.model_dir(&m.id).join("installed.json"), serde_json::to_vec_pretty(&rec)?)?;
        Ok(())
    }

    /// Delete a model's files. Active selections pointing at it are cleared.
    pub fn remove(&self, id: &str) -> Result<u64, StoreError> {
        if id.is_empty() || id.contains(['/', '\\']) || id == ".." || id == "." {
            return Err(StoreError::Invalid("invalid model id".into()));
        }
        let dir = self.model_dir(id);
        let dir = if dir.is_dir() { dir } else { self.root.join("custom").join(id) };
        if !dir.is_dir() {
            return Ok(0);
        }
        let freed = dir_size(&dir);
        fs::remove_dir_all(&dir)?;
        let mut a = self.read_active();
        if a.generation.as_deref() == Some(id) {
            a.generation = None;
        }
        if a.embedding.as_deref() == Some(id) {
            a.embedding = None;
        }
        self.write_active(&a)?;
        Ok(freed)
    }

    /// Bytes used by installed models, per directory.
    pub fn usage(&self) -> Vec<(String, u64)> {
        let mut out: Vec<(String, u64)> = fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| (e.file_name().to_string_lossy().into_owned(), dir_size(&e.path())))
            .collect();
        out.sort();
        out
    }

    fn read_active(&self) -> Active {
        fs::read(self.root.join("active.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn write_active(&self, a: &Active) -> Result<(), StoreError> {
        fs::create_dir_all(&self.root)?;
        fs::write(self.root.join("active.json"), serde_json::to_vec_pretty(a)?)?;
        Ok(())
    }

    pub fn active(&self, kind: Kind) -> Option<String> {
        let a = self.read_active();
        match kind {
            Kind::Generation => a.generation,
            Kind::Embedding => a.embedding,
        }
    }

    /// Make an installed model (catalogue or imported) the active one for its
    /// kind. Refuses models that are not fully present.
    pub fn set_active(&self, catalog: &Catalog, id: &str) -> Result<(), StoreError> {
        let kind = if let Some(m) = catalog.get(id) {
            match self.status(m) {
                Status::Installed | Status::Present => {}
                other => return Err(StoreError::Invalid(format!("{id} is not installed ({other:?})"))),
            }
            m.kind
        } else if self.custom_models().iter().any(|c| c.id == id) {
            Kind::Generation
        } else {
            return Err(StoreError::UnknownModel(id.to_string()));
        };
        let mut a = self.read_active();
        match kind {
            Kind::Generation => a.generation = Some(id.to_string()),
            Kind::Embedding => a.embedding = Some(id.to_string()),
        }
        self.write_active(&a)
    }

    /// Path of the primary file (the `.gguf` or `model.onnx`) of an installed model.
    pub fn primary_file(&self, catalog: &Catalog, id: &str) -> Option<PathBuf> {
        if let Some(m) = catalog.get(id) {
            let f = m.files.iter().find(|f| f.name.ends_with(".gguf") || f.name.ends_with(".onnx")).or(m.files.first())?;
            return Some(self.model_dir(&m.id).join(&f.name)).filter(|p| p.is_file());
        }
        let c = self.custom_models().into_iter().find(|c| c.id == id)?;
        Some(self.root.join("custom").join(&c.id).join(c.file)).filter(|p| p.is_file())
    }

    // ------------------------------------------------------------ imports

    pub fn custom_models(&self) -> Vec<CustomModel> {
        fs::read_dir(self.root.join("custom"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| fs::read(e.path().join("custom.json")).ok())
            .filter_map(|b| serde_json::from_slice(&b).ok())
            .collect()
    }

    /// Import a local GGUF model. Only the GGUF magic and file size are
    /// checked; the model is not verified against a publisher and its
    /// license is recorded as unknown.
    pub fn import_gguf(&self, src: &Path, display_name: &str) -> Result<CustomModel, StoreError> {
        let mut head = [0u8; 8];
        fs::File::open(src)?.read_exact(&mut head).map_err(|_| StoreError::Invalid("file is too small to be a GGUF model".into()))?;
        if &head[..4] != b"GGUF" {
            return Err(StoreError::Invalid("not a GGUF file (missing GGUF header)".into()));
        }
        let version = u32::from_le_bytes(head[4..8].try_into().unwrap());
        if !(1..=3).contains(&version) {
            return Err(StoreError::Invalid(format!("unsupported GGUF version {version}")));
        }
        let slug: String = display_name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c.to_ascii_lowercase() } else { '-' })
            .collect::<String>()
            .trim_matches('-')
            .to_string();
        if slug.is_empty() {
            return Err(StoreError::Invalid("give the model a name".into()));
        }
        let id = format!("custom-{slug}");
        let dir = self.root.join("custom").join(&id);
        fs::create_dir_all(&dir)?;
        let file = "model.gguf".to_string();
        let tmp = dir.join("model.gguf.part");
        fs::copy(src, &tmp)?;
        fs::rename(&tmp, dir.join(&file))?;
        let size = fs::metadata(dir.join(&file))?.len();
        let m = CustomModel { id, display_name: display_name.to_string(), file, size_bytes: size, sha256: sha256_file(&dir.join("model.gguf"))?, imported_unix: now(), license: "unknown".into() };
        fs::write(dir.join("custom.json"), serde_json::to_vec_pretty(&m)?)?;
        Ok(m)
    }

    // ------------------------------------------------------------ bundles

    /// Copy installed models into `dir` for offline installation elsewhere.
    pub fn export_bundle(&self, catalog: &Catalog, ids: &[&str], dir: &Path) -> Result<(), StoreError> {
        fs::create_dir_all(dir)?;
        let mut listed = Vec::new();
        for id in ids {
            let m = catalog.get(id).ok_or_else(|| StoreError::UnknownModel(id.to_string()))?;
            if !matches!(self.status(m), Status::Installed | Status::Present) {
                return Err(StoreError::Invalid(format!("{id} is not installed")));
            }
            if let Some(p) = self.verify(m)?.first() {
                return Err(StoreError::Invalid(format!("{id} failed verification: {p}")));
            }
            let target = dir.join(&m.id);
            fs::create_dir_all(&target)?;
            for f in &m.files {
                fs::copy(self.model_dir(&m.id).join(&f.name), target.join(&f.name))?;
            }
            listed.push(m.id.clone());
        }
        fs::write(dir.join("bundle.json"), serde_json::to_vec_pretty(&serde_json::json!({"schema": 1, "models": listed}))?)?;
        Ok(())
    }

    /// Install models from a bundle directory. Files are checked against the
    /// catalogue's checksums, never against the bundle's own claims, and are
    /// matched to catalogue file names only.
    pub fn import_bundle(&self, catalog: &Catalog, dir: &Path) -> Result<Vec<String>, StoreError> {
        let manifest: serde_json::Value = serde_json::from_slice(&fs::read(dir.join("bundle.json"))?)?;
        let ids: Vec<String> = manifest["models"].as_array().ok_or_else(|| StoreError::Invalid("bundle.json has no model list".into()))?.iter().filter_map(|v| v.as_str().map(String::from)).collect();
        let mut installed = Vec::new();
        for id in ids {
            let m = catalog.get(&id).ok_or_else(|| StoreError::UnknownModel(id.clone()))?;
            let target = self.model_dir(&m.id);
            fs::create_dir_all(&target)?;
            for f in &m.files {
                let src = dir.join(&m.id).join(&f.name);
                let got = sha256_file(&src).map_err(|e| StoreError::Invalid(format!("{}: {e}", f.name)))?;
                if got != f.sha256 {
                    return Err(StoreError::ChecksumMismatch { file: f.name.clone(), expected: f.sha256.clone(), got });
                }
                let tmp = target.join(format!("{}.part", f.name));
                fs::copy(&src, &tmp)?;
                fs::rename(&tmp, target.join(&f.name))?;
            }
            let files = m.files.iter().map(|f| (f.name.clone(), f.size_bytes, f.sha256.clone())).collect();
            self.write_record(m, files)?;
            installed.push(id);
        }
        Ok(installed)
    }
}

fn dir_size(p: &Path) -> u64 {
    fs::read_dir(p)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}
