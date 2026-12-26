use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

use walkdir::WalkDir;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

use crate::{is_knowzip_path, normalize_entry_name, Error, Result, KNOWZIP_DIR};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    Store,
    Deflate,
}

#[derive(Debug, Clone, Default)]
pub struct BuildReport {
    pub files: usize,
    pub bytes: u64,
    pub skipped_symlinks: Vec<PathBuf>,
}

/// Builds a standard ZIP. Written to `<path>.tmp` and renamed on `finish`,
/// so a failed build never leaves a truncated archive at the target path.
pub struct ArchiveBuilder {
    zip: Option<ZipWriter<BufWriter<File>>>,
    tmp: PathBuf,
    target: PathBuf,
    options: SimpleFileOptions,
    report: BuildReport,
}

impl ArchiveBuilder {
    pub fn create(path: &Path, compression: Compression) -> Result<Self> {
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let method = match compression {
            Compression::Store => CompressionMethod::Stored,
            Compression::Deflate => CompressionMethod::Deflated,
        };
        Ok(Self {
            zip: Some(ZipWriter::new(BufWriter::new(File::create(&tmp)?))),
            tmp,
            target: path.to_path_buf(),
            options: SimpleFileOptions::default().compression_method(method).large_file(true),
            report: BuildReport::default(),
        })
    }

    /// Add an original file under `archive_path`. Reserved paths are refused.
    pub fn add_bytes(&mut self, archive_path: &str, data: &[u8]) -> Result<()> {
        let name = normalize_entry_name(archive_path)?;
        if is_knowzip_path(&name) {
            return Err(Error::ReservedPath(name));
        }
        self.write_entry(&name, data)?;
        self.report.files += 1;
        self.report.bytes += data.len() as u64;
        Ok(())
    }

    /// Stream an original file into the archive without buffering it.
    pub fn add_reader(&mut self, archive_path: &str, reader: &mut dyn std::io::Read) -> Result<u64> {
        let name = normalize_entry_name(archive_path)?;
        if is_knowzip_path(&name) {
            return Err(Error::ReservedPath(name));
        }
        let zip = self.zip.as_mut().expect("builder not finished");
        zip.start_file(&name, self.options)?;
        let n = std::io::copy(reader, zip)?;
        self.report.files += 1;
        self.report.bytes += n;
        Ok(n)
    }

    pub fn add_file(&mut self, archive_path: &str, fs_path: &Path) -> Result<()> {
        let data = fs::read(fs_path)?;
        self.add_bytes(archive_path, &data)
    }

    /// Recursively add a folder (sorted, so output is deterministic). Files
    /// land under `prefix` (use "" for the archive root). Symlinks are skipped.
    pub fn add_dir(&mut self, prefix: &str, dir: &Path) -> Result<()> {
        for entry in WalkDir::new(dir).sort_by_file_name().min_depth(1) {
            let entry = entry.map_err(|e| std::io::Error::other(e.to_string()))?;
            if entry.path_is_symlink() {
                self.report.skipped_symlinks.push(entry.path().to_path_buf());
                continue;
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = entry.path().strip_prefix(dir).expect("walkdir child of root");
            let rel = rel.to_string_lossy().replace('\\', "/");
            let name = if prefix.is_empty() { rel } else { format!("{}/{rel}", prefix.trim_end_matches('/')) };
            self.add_file(&name, entry.path())?;
        }
        Ok(())
    }

    /// Copy the original files of an existing ZIP without decompressing them:
    /// the stored bytes, timestamps and permissions carry over unchanged.
    /// Directories, symlinks and anything inside `.knowzip/` are left out, and
    /// names are normalized (and re-validated) on the way. Returns the number copied.
    pub fn copy_originals_from(&mut self, src: &Path) -> Result<usize> {
        let mut zip = zip::ZipArchive::new(std::io::BufReader::new(File::open(src)?))?;
        let mut copied = 0;
        for i in 0..zip.len() {
            let entry = zip.by_index_raw(i)?;
            let name = normalize_entry_name(&entry.name()?)?;
            if entry.is_dir() || entry.is_symlink() || is_knowzip_path(&name) {
                continue;
            }
            let (size, _) = (entry.size(), ());
            self.zip.as_mut().expect("builder not finished").raw_copy_file_rename(entry, &name)?;
            self.report.files += 1;
            self.report.bytes += size;
            copied += 1;
        }
        Ok(copied)
    }

    /// Add a metadata entry inside `.knowzip/` (e.g. `manifest.json`).
    pub fn add_knowzip_bytes(&mut self, rel_path: &str, data: &[u8]) -> Result<()> {
        let name = normalize_entry_name(&format!("{KNOWZIP_DIR}/{rel_path}"))?;
        self.write_entry(&name, data)
    }

    fn write_entry(&mut self, name: &str, data: &[u8]) -> Result<()> {
        let zip = self.zip.as_mut().expect("builder not finished");
        zip.start_file(name, self.options)?;
        zip.write_all(data)?;
        Ok(())
    }

    pub fn finish(mut self) -> Result<BuildReport> {
        let mut w = self.zip.take().expect("builder not finished").finish()?;
        w.flush()?;
        drop(w);
        fs::rename(&self.tmp, &self.target)?;
        Ok(std::mem::take(&mut self.report))
    }
}

impl Drop for ArchiveBuilder {
    fn drop(&mut self) {
        // Best effort: remove a leftover temp file if finish() was never reached.
        let _ = fs::remove_file(&self.tmp);
    }
}
