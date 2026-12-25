//! Consent-gated, resumable, checksum-verified downloads.

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use crate::{
    catalog::ModelEntry,
    store::{sha256_file, ModelStore, StoreError, Status},
};

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("network error: {0}")]
    Network(String),
    #[error("download cancelled (progress is kept and can be resumed)")]
    Cancelled,
    #[error("you confirmed {confirmed} bytes but the download is {actual} bytes; review the sizes and confirm again")]
    ConsentMismatch { confirmed: u64, actual: u64 },
    #[error("refusing insecure download URL {0}")]
    InsecureUrl(String),
    #[error("not enough free disk space: need {need} bytes, {free} available")]
    NoSpace { need: u64, free: u64 },
}

/// What will be downloaded, shown to the user before anything happens.
#[derive(Debug, Clone)]
pub struct DownloadPlan {
    pub models: Vec<ModelEntry>,
    /// Bytes still to fetch (excludes finished files and resumable partials).
    pub bytes_to_download: u64,
}

/// Proof that the user saw the total size and agreed to it.
#[derive(Debug, Clone)]
pub struct ApprovedPlan {
    plan: DownloadPlan,
}

impl DownloadPlan {
    pub fn new(store: &ModelStore, models: Vec<ModelEntry>) -> Self {
        let mut bytes = 0;
        for m in &models {
            let dir = store.model_dir(&m.id);
            for f in &m.files {
                let have = if dir.join(&f.name).is_file() { f.size_bytes } else { fs::metadata(dir.join(format!("{}.part", f.name))).map_or(0, |md| md.len().min(f.size_bytes)) };
                bytes += f.size_bytes - have;
            }
        }
        Self { models, bytes_to_download: bytes }
    }

    /// Consent gate: the caller passes back the byte count it displayed. A
    /// mismatch (the plan changed since the user looked) is an error.
    pub fn approve(self, confirmed_bytes: u64) -> Result<ApprovedPlan, DownloadError> {
        if confirmed_bytes != self.bytes_to_download {
            return Err(DownloadError::ConsentMismatch { confirmed: confirmed_bytes, actual: self.bytes_to_download });
        }
        Ok(ApprovedPlan { plan: self })
    }
}

#[derive(Debug, Clone)]
pub struct Progress {
    pub model: String,
    pub file: String,
    pub file_done: u64,
    pub file_total: u64,
    pub overall_done: u64,
    pub overall_total: u64,
}

fn is_loopback(url: &str) -> bool {
    let rest = url.split("://").nth(1).unwrap_or("");
    let host = rest.split(['/', ':']).next().unwrap_or("");
    host == "127.0.0.1" || host == "localhost"
}

/// Download every file of the approved plan into the store. Safe to call
/// again after a failure or cancellation: finished files are kept and
/// partial files resume with HTTP Range requests.
pub fn download(
    store: &ModelStore,
    approved: &ApprovedPlan,
    on_progress: &mut dyn FnMut(&Progress),
    cancel: &AtomicBool,
) -> Result<(), DownloadError> {
    let plan = &approved.plan;
    let free = knowzip_hardware_detection::free_disk_for(store.root());
    if free < plan.bytes_to_download + plan.bytes_to_download / 20 {
        return Err(DownloadError::NoSpace { need: plan.bytes_to_download, free });
    }
    let total: u64 = plan.models.iter().map(ModelEntry::download_bytes).sum();
    let mut overall_done = 0u64;
    for m in &plan.models {
        let dir = store.model_dir(&m.id);
        fs::create_dir_all(&dir)?;
        for f in &m.files {
            if !(f.url.starts_with("https://") || is_loopback(&f.url)) {
                return Err(DownloadError::InsecureUrl(f.url.clone()));
            }
            let target = dir.join(&f.name);
            if target.is_file() && fs::metadata(&target)?.len() == f.size_bytes && sha256_file(&target)? == f.sha256 {
                overall_done += f.size_bytes;
                continue;
            }
            let part = dir.join(format!("{}.part", f.name));
            let mut attempt = 0;
            loop {
                match fetch(&f.url, &part, f.size_bytes, &mut |file_done| {
                    on_progress(&Progress { model: m.id.clone(), file: f.name.clone(), file_done, file_total: f.size_bytes, overall_done: overall_done + file_done, overall_total: total });
                }, cancel) {
                    Ok(()) => break,
                    Err(DownloadError::Network(_)) if attempt < 3 => {
                        attempt += 1;
                        std::thread::sleep(Duration::from_millis(500 * attempt));
                    }
                    Err(e) => return Err(e),
                }
            }
            let got = sha256_file(&part)?;
            if got != f.sha256 {
                let _ = fs::remove_file(&part);
                return Err(StoreError::ChecksumMismatch { file: f.name.clone(), expected: f.sha256.clone(), got }.into());
            }
            fs::rename(&part, &target)?;
            overall_done += f.size_bytes;
        }
        let files = m.files.iter().map(|f| (f.name.clone(), f.size_bytes, f.sha256.clone())).collect();
        store.write_record(m, files)?;
        debug_assert!(matches!(store.status(m), Status::Installed));
    }
    Ok(())
}

/// Fetch `url` into `part`, resuming from its current length.
fn fetch(url: &str, part: &Path, expected: u64, on_bytes: &mut dyn FnMut(u64), cancel: &AtomicBool) -> Result<(), DownloadError> {
    let mut offset = fs::metadata(part).map_or(0, |m| m.len());
    if offset > expected {
        fs::remove_file(part)?;
        offset = 0;
    }
    if offset == expected {
        on_bytes(offset);
        return Ok(()); // already complete; checksum decides
    }
    let mut req = ureq::get(url).config().http_status_as_error(false).timeout_connect(Some(Duration::from_secs(30))).timeout_global(None).build();
    if offset > 0 {
        req = req.header("Range", format!("bytes={offset}-"));
    }
    let resp = req.call().map_err(|e| DownloadError::Network(e.to_string()))?;
    let status = resp.status().as_u16();
    let mut out = match status {
        206 => OpenOptions::new().append(true).open(part)?,
        200 => {
            offset = 0; // server ignored the Range header: start over
            File::create(part)?
        }
        416 => {
            fs::remove_file(part)?; // our partial is unusable
            return Err(DownloadError::Network("server rejected the resume request; restarting".into()));
        }
        s => return Err(DownloadError::Network(format!("server returned HTTP {s}"))),
    };
    let mut reader = resp.into_body().into_reader();
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = offset;
    loop {
        if cancel.load(Ordering::Relaxed) {
            out.flush()?;
            return Err(DownloadError::Cancelled);
        }
        let n = reader.read(&mut buf).map_err(|e| DownloadError::Network(e.to_string()))?;
        if n == 0 {
            break;
        }
        done += n as u64;
        if done > expected {
            drop(out);
            let _ = fs::remove_file(part);
            return Err(DownloadError::Network("server sent more data than the catalogue size".into()));
        }
        out.write_all(&buf[..n])?;
        on_bytes(done);
    }
    out.flush()?;
    if done < expected {
        return Err(DownloadError::Network(format!("connection ended early ({done} of {expected} bytes)")));
    }
    Ok(())
}
