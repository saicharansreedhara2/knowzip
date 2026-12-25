use std::{collections::HashSet, fs::File, io::BufReader, path::Path};

use zip::ZipArchive;

use crate::{is_knowzip_path, normalize_entry_name, Error, Limits, Result};

#[derive(Debug, Clone)]
pub struct EntryInfo {
    /// Normalized, validated entry path.
    pub name: String,
    pub size: u64,
    pub compressed_size: u64,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub compression: String,
    pub crc32: u32,
    /// Inside the reserved `.knowzip/` directory.
    pub is_knowzip: bool,
}

#[derive(Debug, Clone)]
pub struct ArchiveInfo {
    pub entries: Vec<EntryInfo>,
    /// Original (non-metadata) files, excluding directories.
    pub file_count: usize,
    /// Uncompressed size of original files only.
    pub total_size: u64,
    pub compressed_size: u64,
    pub has_knowzip: bool,
}

impl ArchiveInfo {
    pub fn original_files(&self) -> impl Iterator<Item = &EntryInfo> {
        self.entries.iter().filter(|e| !e.is_dir && !e.is_knowzip)
    }
}

/// Read the central directory and validate every entry against `limits`.
/// No file data is decompressed.
pub fn inspect(path: &Path, limits: &Limits) -> Result<ArchiveInfo> {
    let mut zip = ZipArchive::new(BufReader::new(File::open(path)?))?;
    if zip.len() > limits.max_entries {
        return Err(Error::LimitExceeded(format!("{} entries", zip.len())));
    }
    let mut seen = HashSet::new();
    let mut entries = Vec::with_capacity(zip.len());
    let (mut file_count, mut total_size, mut compressed_size, mut declared) = (0, 0u64, 0u64, 0u64);
    let mut has_knowzip = false;

    for i in 0..zip.len() {
        let f = zip.by_index_raw(i)?;
        let name = normalize_entry_name(&f.name()?)?;
        if !seen.insert(name.trim_end_matches('/').to_lowercase()) {
            return Err(Error::DuplicateEntry(name));
        }
        limits.check_entry(&name, f.size(), f.compressed_size())?;
        declared = declared.saturating_add(f.size());
        if declared > limits.max_total_size {
            return Err(Error::LimitExceeded("total uncompressed size".into()));
        }
        let is_knowzip = is_knowzip_path(&name);
        has_knowzip |= is_knowzip;
        if !f.is_dir() && !is_knowzip {
            file_count += 1;
            total_size += f.size();
            compressed_size += f.compressed_size();
        }
        entries.push(EntryInfo {
            is_dir: f.is_dir(),
            is_symlink: f.is_symlink(),
            size: f.size(),
            compressed_size: f.compressed_size(),
            compression: format!("{:?}", f.compression()),
            crc32: f.crc32(),
            is_knowzip,
            name,
        });
    }
    Ok(ArchiveInfo { entries, file_count, total_size, compressed_size, has_knowzip })
}
