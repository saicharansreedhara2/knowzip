use std::{
    fs::{self, File, OpenOptions},
    io::{BufReader, Read, Write},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use zip::ZipArchive;

use crate::{inspect, is_knowzip_path, normalize_entry_name, Error, Limits, Result};

#[derive(Debug, Clone, Default)]
pub struct ExtractOptions {
    pub limits: Limits,
    /// Also extract the reserved `.knowzip/` metadata directory.
    pub include_knowzip: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ExtractReport {
    pub files: usize,
    pub bytes: u64,
    /// Symlink entries are never created; they are listed here.
    pub skipped_symlinks: Vec<String>,
}

/// Copy at most `limit` bytes; error if the source yields more (a lying header).
fn copy_limited(src: &mut impl Read, dst: &mut impl Write, limit: u64) -> Result<u64> {
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = src.read(&mut buf)?; // CRC mismatch surfaces here at EOF
        if n == 0 {
            return Ok(total);
        }
        total += n as u64;
        if total > limit {
            return Err(Error::LimitExceeded("entry exceeded its declared size".into()));
        }
        dst.write_all(&buf[..n])?;
    }
}

/// Extract an archive into `dest` (created if needed). Existing files are
/// never overwritten. Entries are validated before anything is written.
pub fn extract_all(archive: &Path, dest: &Path, opts: &ExtractOptions) -> Result<ExtractReport> {
    extract_selected(archive, dest, None, opts, &AtomicBool::new(false), &mut |_, _| {})
}

/// Like `extract_all`, optionally limited to `only` (file names, or folder
/// names whose contents are wanted), with progress `(files done, files total)`
/// and cancellation. A name in `only` that is not in the archive is an error,
/// before anything is written.
pub fn extract_selected(
    archive: &Path,
    dest: &Path,
    only: Option<&[String]>,
    opts: &ExtractOptions,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(usize, usize),
) -> Result<ExtractReport> {
    let info = inspect(archive, &opts.limits)?; // full validation up front
    let wanted: Option<Vec<String>> = match only {
        Some(names) => Some(names.iter().map(|n| normalize_entry_name(n).map(|n| n.trim_end_matches('/').to_string())).collect::<Result<_>>()?),
        None => None,
    };
    let is_wanted = |name: &str| match &wanted {
        None => true,
        Some(w) => w.iter().any(|x| name == x || name.strip_prefix(x.as_str()).is_some_and(|r| r.starts_with('/'))),
    };
    if let Some(w) = &wanted {
        for x in w {
            if !info.entries.iter().any(|e| !e.is_dir && (e.name == *x || e.name.strip_prefix(x.as_str()).is_some_and(|r| r.starts_with('/')))) {
                return Err(Error::NotFound(x.clone()));
            }
        }
    }
    let total = info.entries.iter().filter(|e| !e.is_dir && !e.is_symlink && (opts.include_knowzip || !e.is_knowzip) && is_wanted(&e.name)).count();
    fs::create_dir_all(dest)?;
    let dest = dest.canonicalize()?;
    let mut zip = ZipArchive::new(BufReader::new(File::open(archive)?))?;
    let mut report = ExtractReport::default();

    for i in 0..zip.len() {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let mut f = zip.by_index(i)?;
        let name = normalize_entry_name(&f.name()?)?;
        if !opts.include_knowzip && is_knowzip_path(&name) {
            continue;
        }
        if !is_wanted(&name) {
            continue;
        }
        if f.is_symlink() {
            report.skipped_symlinks.push(name);
            continue;
        }
        let target = dest.join(&name);
        if !target.starts_with(&dest) {
            return Err(Error::UnsafePath(name));
        }
        if f.is_dir() {
            if wanted.is_none() {
                fs::create_dir_all(&target)?;
            }
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
            if !parent.canonicalize()?.starts_with(&dest) {
                return Err(Error::UnsafePath(name)); // symlinked parent escape
            }
        }
        let mut out = OpenOptions::new().write(true).create_new(true).open(&target).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                Error::AlreadyExists(name.clone())
            } else {
                e.into()
            }
        })?;
        let limit = f.size().min(opts.limits.max_entry_size);
        let written = copy_limited(&mut f, &mut out, limit)?;
        report.files += 1;
        report.bytes += written;
        on_progress(report.files, total);
        if report.bytes > opts.limits.max_total_size {
            return Err(Error::LimitExceeded("total extracted size".into()));
        }
    }
    Ok(report)
}

/// Read one entry fully into memory, bounded by `limits.max_entry_size`.
pub fn read_entry(archive: &Path, name: &str, limits: &Limits) -> Result<Vec<u8>> {
    let wanted = normalize_entry_name(name)?;
    let mut zip = ZipArchive::new(BufReader::new(File::open(archive)?))?;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i)?;
        if normalize_entry_name(&f.name()?)? == wanted {
            limits.check_entry(&wanted, f.size(), f.compressed_size())?;
            let mut out = Vec::new();
            let limit = f.size().min(limits.max_entry_size);
            copy_limited(&mut f, &mut out, limit)?;
            return Ok(out);
        }
    }
    Err(Error::NotFound(wanted))
}

/// Streaming SHA-256 of every file entry accepted by `filter`, keyed by
/// normalized entry name. Directories and symlinks are skipped.
pub fn entry_digests(
    archive: &Path,
    limits: &Limits,
    filter: impl Fn(&str) -> bool,
) -> Result<std::collections::BTreeMap<String, String>> {
    use sha2::{Digest, Sha256};
    let mut zip = ZipArchive::new(BufReader::new(File::open(archive)?))?;
    let mut out = std::collections::BTreeMap::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i)?;
        let name = normalize_entry_name(&f.name()?)?;
        if f.is_dir() || f.is_symlink() || !filter(&name) {
            continue;
        }
        limits.check_entry(&name, f.size(), f.compressed_size())?;
        let mut h = Sha256::new();
        let limit = f.size().min(limits.max_entry_size);
        let mut buf = [0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > limit {
                return Err(Error::LimitExceeded("entry exceeded its declared size".into()));
            }
            h.update(&buf[..n]);
        }
        out.insert(name, hex::encode(h.finalize()));
    }
    Ok(out)
}

/// Visit every regular file accepted by `filter` in one pass, handing the
/// callback a streaming reader (CRC is verified when it is read to the end).
/// The whole archive is validated against `limits` first and running totals
/// are enforced. Returns the names of symlink entries, which are skipped.
pub fn for_each_file(
    archive: &Path,
    limits: &Limits,
    filter: impl Fn(&str) -> bool,
    mut f: impl FnMut(&str, u64, &mut dyn Read) -> Result<()>,
) -> Result<Vec<String>> {
    inspect(archive, limits)?;
    let mut zip = ZipArchive::new(BufReader::new(File::open(archive)?))?;
    let (mut skipped, mut total) = (Vec::new(), 0u64);
    for i in 0..zip.len() {
        let mut file = zip.by_index(i)?;
        let name = normalize_entry_name(&file.name()?)?;
        if file.is_dir() || !filter(&name) {
            continue;
        }
        if file.is_symlink() {
            skipped.push(name);
            continue;
        }
        total = total.saturating_add(file.size());
        if total > limits.max_total_size {
            return Err(Error::LimitExceeded("total uncompressed size".into()));
        }
        let size = file.size();
        f(&name, size, &mut file)?;
    }
    Ok(skipped)
}

/// First `max_bytes` of an entry (for previews). Never decompresses more
/// than that, so previewing a huge or hostile file is cheap. Returns the bytes
/// and whether the entry was longer than what was returned.
pub fn read_entry_prefix(archive: &Path, name: &str, max_bytes: usize) -> Result<(Vec<u8>, bool)> {
    let wanted = normalize_entry_name(name)?;
    let mut zip = ZipArchive::new(BufReader::new(File::open(archive)?))?;
    for i in 0..zip.len() {
        let f = zip.by_index(i)?;
        if normalize_entry_name(&f.name()?)? == wanted {
            if f.is_dir() {
                return Err(Error::NotFound(wanted));
            }
            let total = f.size();
            let mut out = Vec::new();
            f.take(max_bytes as u64).read_to_end(&mut out)?;
            return Ok((out, total > max_bytes as u64));
        }
    }
    Err(Error::NotFound(wanted))
}

/// Stream one entry to `dest`, refusing anything larger than `max_bytes`
/// (declared or actual). Unlike `read_entry` this never holds the entry in
/// memory, so a multi-gigabyte catalog cannot exhaust RAM.
pub fn extract_entry_to(archive: &Path, name: &str, dest: &Path, max_bytes: u64) -> Result<u64> {
    let wanted = normalize_entry_name(name)?;
    let mut zip = ZipArchive::new(BufReader::new(File::open(archive)?))?;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i)?;
        if normalize_entry_name(&f.name()?)? == wanted {
            if f.is_dir() {
                return Err(Error::NotFound(wanted));
            }
            if f.size() > max_bytes {
                return Err(Error::LimitExceeded(format!("{wanted:?} is {} bytes (limit {max_bytes})", f.size())));
            }
            let mut out = File::create(dest)?;
            let limit = f.size().min(max_bytes);
            return copy_limited(&mut f, &mut out, limit);
        }
    }
    Err(Error::NotFound(wanted))
}
