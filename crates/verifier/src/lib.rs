//! Validates the knowledge layer of a ZIP: manifest, integrity hashes, and
//! (in full mode) that original files still match what was indexed.

#![forbid(unsafe_code)]

use std::path::Path;

use knowzip_archive::{entry_digests, inspect, is_knowzip_path, Limits};
use knowzip_knowledge::{Integrity, Manifest, ManifestError, INTEGRITY_PATH, MANIFEST_PATH, MAX_MANIFEST_BYTES};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    /// Manifest + hashes of `.knowzip/` files only. Cheap enough for every open.
    Quick,
    /// Also re-hash every original file against the manifest.
    Full,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    NoKnowledgeLayer,
    Valid(Box<Manifest>),
    /// Layer written by a newer KnowZIP; the originals are still usable.
    Incompatible(String),
    /// Corrupt or tampered; originals may still be fine.
    Invalid(Vec<String>),
}

#[derive(Debug, thiserror::Error)]
pub enum VerifyError {
    #[error(transparent)]
    Archive(#[from] knowzip_archive::Error),
}

pub fn verify(path: &Path, depth: Depth, limits: &Limits) -> Result<Status, VerifyError> {
    let info = inspect(path, limits)?;
    if !info.has_knowzip {
        return Ok(Status::NoKnowledgeLayer);
    }
    let meta = entry_digests(path, limits, is_knowzip_path)?;
    let mut problems = Vec::new();

    let manifest_bytes = match knowzip_archive::read_entry(path, MANIFEST_PATH, &limits.with_max_entry_size(MAX_MANIFEST_BYTES)) {
        Ok(b) => b,
        Err(knowzip_archive::Error::NotFound(_)) => {
            return Ok(Status::Invalid(vec!["manifest.json is missing".into()]))
        }
        Err(e) => return Err(e.into()),
    };
    let manifest = match Manifest::from_slice(&manifest_bytes) {
        Ok(m) => m,
        Err(e @ ManifestError::TooNew { .. }) => return Ok(Status::Incompatible(e.to_string())),
        Err(e) => return Ok(Status::Invalid(vec![e.to_string()])),
    };

    match knowzip_archive::read_entry(path, INTEGRITY_PATH, &limits.with_max_entry_size(MAX_MANIFEST_BYTES)) {
        Err(knowzip_archive::Error::NotFound(_)) => problems.push("integrity.json is missing".into()),
        Err(e) => return Err(e.into()),
        Ok(b) => match Integrity::from_slice(&b) {
            Err(e) => problems.push(e.to_string()),
            Ok(integ) => {
                for (file, want) in &integ.files {
                    match meta.get(file) {
                        None => problems.push(format!("{file} is missing")),
                        Some(got) if got != want => problems.push(format!("{file} was modified or corrupted")),
                        _ => {}
                    }
                }
                for file in meta.keys().filter(|f| *f != INTEGRITY_PATH && !integ.files.contains_key(*f)) {
                    problems.push(format!("{file} is not covered by integrity.json"));
                }
            }
        },
    }

    if manifest.embedding.is_some() && !meta.contains_key(knowzip_knowledge::VECTORS_PATH) {
        problems.push("manifest declares embeddings but vectors/embeddings.bin is missing".into());
    }

    if depth == Depth::Full {
        let now = entry_digests(path, limits, |n| !is_knowzip_path(n))?;
        for (p, h) in &manifest.content_hashes {
            match now.get(p) {
                None => problems.push(format!("indexed file {p} was removed")),
                Some(g) if g != h => problems.push(format!("indexed file {p} changed since indexing")),
                _ => {}
            }
        }
        for p in now.keys().filter(|p| !manifest.content_hashes.contains_key(*p)) {
            problems.push(format!("file {p} is not in the index"));
        }
    }

    Ok(if problems.is_empty() { Status::Valid(Box::new(manifest)) } else { Status::Invalid(problems) })
}
