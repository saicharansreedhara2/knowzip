//! Crash-safe, opt-in in-place update of a ZIP: new entries are appended and
//! a new central directory is written, so the original entries are never
//! moved or rewritten.
//!
//! A ZIP is read through its *central directory*, stored after the entries. We
//! append the new entries over the old directory and write a new one at the
//! end. That is quick and needs almost no extra space, but while it runs the
//! file is not a valid ZIP. To make that safe:
//!
//! 1. The long work (reading and indexing) happens first and never touches the file.
//! 2. Before writing, the old central directory (the only bytes that will be
//!    overwritten) is saved to a journal next to the file, with hashes of
//!    everything, and flushed to disk.
//! 3. After writing, the caller verifies the result. [`InPlaceUpdate::rollback`]
//!    (or [`recover`] after a crash) puts the original bytes back exactly.
//! 4. An exclusive advisory lock stops two updates, and a leftover journal
//!    blocks new updates until it is resolved.

use std::{
    fs::{self, File, OpenOptions},
    io::{BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

use crate::{normalize_entry_name, Error, Result, KNOWZIP_DIR};

const MAGIC: &str = "KZJOURNAL1";
/// A central directory larger than this is not copied into a journal.
const MAX_TAIL: u64 = 256 << 20;

/// `<zip>.kzjournal`, next to the file.
pub fn journal_path(zip: &Path) -> PathBuf {
    let mut p = zip.as_os_str().to_owned();
    p.push(".kzjournal");
    PathBuf::from(p)
}

fn sync_dir(path: &Path) {
    // Making the journal's directory entry durable is best effort (not possible on Windows).
    #[cfg(unix)]
    if let Some(dir) = path.parent().map(|d| if d.as_os_str().is_empty() { Path::new(".") } else { d }) {
        if let Ok(d) = File::open(dir) {
            let _ = d.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

fn hash_range(file: &mut File, from: u64, to: u64) -> std::io::Result<String> {
    file.seek(SeekFrom::Start(from))?;
    let mut h = Sha256::new();
    let mut left = to.saturating_sub(from);
    let mut buf = vec![0u8; 1 << 20];
    while left > 0 {
        let want = left.min(buf.len() as u64) as usize;
        let n = file.read(&mut buf[..want])?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        h.update(&buf[..n]);
        left -= n as u64;
    }
    Ok(hex::encode(h.finalize()))
}

struct Header {
    original_len: u64,
    cd_start: u64,
    head_sha256: String,
    tail_sha256: String,
    tail_len: u64,
}

impl Header {
    fn to_text(&self) -> String {
        format!(
            "{MAGIC}\noriginal_len={}\ncd_start={}\nhead_sha256={}\ntail_sha256={}\ntail_len={}\n\n",
            self.original_len, self.cd_start, self.head_sha256, self.tail_sha256, self.tail_len
        )
    }

    /// Parse a journal file; returns the header and the saved central directory.
    fn read(path: &Path) -> Result<(Self, Vec<u8>)> {
        let mut data = Vec::new();
        File::open(path)?.take(MAX_TAIL + 8192).read_to_end(&mut data)?;
        let bad = |why: &str| Error::Journal(format!("{}: {why}", path.display()));
        let split = data.windows(2).position(|w| w == b"\n\n").ok_or_else(|| bad("no header"))?;
        if split > 4096 {
            return Err(bad("header too long"));
        }
        let head = std::str::from_utf8(&data[..split]).map_err(|_| bad("header is not text"))?;
        let mut lines = head.lines();
        if lines.next() != Some(MAGIC) {
            return Err(bad("not a KnowZIP journal"));
        }
        let (mut ol, mut cs, mut tl) = (None::<u64>, None::<u64>, None::<u64>);
        let (mut hs, mut ts) = (None::<String>, None::<String>);
        for l in lines {
            match l.split_once('=') {
                Some(("original_len", v)) => ol = v.parse().ok(),
                Some(("cd_start", v)) => cs = v.parse().ok(),
                Some(("tail_len", v)) => tl = v.parse().ok(),
                Some(("head_sha256", v)) if v.len() == 64 => hs = Some(v.to_string()),
                Some(("tail_sha256", v)) if v.len() == 64 => ts = Some(v.to_string()),
                _ => {}
            }
        }
        let (Some(original_len), Some(cd_start), Some(head_sha256), Some(tail_sha256), Some(tail_len)) = (ol, cs, hs, ts, tl) else {
            return Err(bad("missing fields"));
        };
        let tail = data[split + 2..].to_vec();
        if tail.len() as u64 != tail_len || cd_start.checked_add(tail_len) != Some(original_len) {
            return Err(bad("lengths do not add up (the journal is incomplete)"));
        }
        if hex::encode(Sha256::digest(&tail)) != tail_sha256 {
            return Err(bad("saved directory fails its checksum"));
        }
        Ok((Self { original_len, cd_start, head_sha256, tail_sha256, tail_len }, tail))
    }
}

/// An update in progress. Dropping it without `commit` or `rollback` leaves
/// the journal in place so `recover` can restore the file.
pub struct InPlaceUpdate {
    file: File,
    path: PathBuf,
    journal: PathBuf,
    header: Header,
}

impl InPlaceUpdate {
    /// Lock the file, save what will be overwritten to a journal and flush it.
    /// Fails (changing nothing) if the file is read-only, locked, not a ZIP, or
    /// a journal from an earlier interrupted update still exists.
    pub fn begin(path: &Path) -> Result<Self> {
        let journal = journal_path(path);
        if journal.exists() {
            return Err(Error::JournalPending(journal));
        }
        let mut file = OpenOptions::new().read(true).write(true).open(path)?;
        file.try_lock().map_err(|_| Error::Locked(path.to_path_buf()))?;
        let cd_start = ZipArchive::new(BufReader::new(&file))?.central_directory_start();
        let original_len = file.metadata()?.len();
        if cd_start > original_len || original_len - cd_start > MAX_TAIL {
            return Err(Error::Journal("the central directory is too large to save safely".into()));
        }
        let header = Header {
            original_len,
            cd_start,
            head_sha256: hash_range(&mut file, 0, cd_start)?,
            tail_sha256: hash_range(&mut file, cd_start, original_len)?,
            tail_len: original_len - cd_start,
        };
        let mut tail = Vec::with_capacity(header.tail_len as usize);
        file.seek(SeekFrom::Start(cd_start))?;
        (&mut file).take(header.tail_len).read_to_end(&mut tail)?;
        // create_new: two racing updates cannot both own the journal.
        let mut j = OpenOptions::new().write(true).create_new(true).open(&journal)?;
        j.write_all(header.to_text().as_bytes())?;
        j.write_all(&tail)?;
        j.sync_all()?;
        sync_dir(&journal);
        Ok(Self { file, path: path.to_path_buf(), journal, header })
    }

    /// Append entries under `.knowzip/` and write the new central directory.
    pub fn append_layer(&mut self, entries: &[(&str, &[u8])]) -> Result<()> {
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated).large_file(true);
        let mut z = ZipWriter::new_append(&self.file)?;
        for (name, data) in entries {
            let full = normalize_entry_name(&format!("{KNOWZIP_DIR}/{name}"))?;
            z.start_file(&full, opts)?;
            z.write_all(data)?;
        }
        z.finish()?;
        let end = (&self.file).stream_position()?;
        self.file.set_len(end)?;
        self.file.sync_all()?;
        Ok(())
    }

    /// True when every byte before the old central directory (all original
    /// entries) is exactly as it was.
    pub fn originals_intact(&mut self) -> Result<bool> {
        Ok(hash_range(&mut self.file, 0, self.header.cd_start)? == self.header.head_sha256)
    }

    /// Release the lock so other readers (and, on Windows, the verifier) can open the file.
    pub fn unlock(&self) {
        let _ = self.file.unlock();
    }

    /// Accept the update: the journal is no longer needed.
    pub fn commit(self) -> Result<()> {
        let _ = self.file.unlock();
        fs::remove_file(&self.journal)?;
        sync_dir(&self.journal);
        Ok(())
    }

    /// Put the original bytes back exactly and remove the journal.
    pub fn rollback(self) -> Result<()> {
        let _ = self.file.try_lock();
        restore(&self.file, &self.journal)?;
        fs::remove_file(&self.journal)?;
        sync_dir(&self.journal);
        let _ = &self.path;
        Ok(())
    }
}

/// Restore the original central directory from the journal.
fn restore(file: &File, journal: &Path) -> Result<()> {
    let (h, tail) = Header::read(journal)?;
    let mut f = file;
    let mut head = file.try_clone()?;
    // Never touch a file whose original entries are not the ones the journal was made for.
    if head.metadata()?.len() < h.cd_start || hash_range(&mut head, 0, h.cd_start)? != h.head_sha256 {
        return Err(Error::Journal("the file's original entries changed; not restoring over them".into()));
    }
    file.set_len(h.cd_start)?;
    f.seek(SeekFrom::Start(h.cd_start))?;
    f.write_all(&tail)?;
    f.sync_all()?;
    let mut check = file.try_clone()?;
    if check.metadata()?.len() != h.original_len || hash_range(&mut check, h.cd_start, h.original_len)? != h.tail_sha256 {
        return Err(Error::Journal("restored file does not match the journal".into()));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    /// No interrupted update was found.
    NothingToDo,
    /// The file already equals the original; the stale journal was removed.
    AlreadyOriginal,
    /// The update had actually finished and passed `is_complete`; the journal was removed.
    Completed,
    /// A partial update was undone; the file is byte-for-byte the original.
    RolledBack,
}

/// Resolve a leftover journal after a crash. `is_complete` decides whether the
/// current file is a finished, valid update (so rolling back would lose good work).
pub fn recover(path: &Path, is_complete: impl FnOnce(&Path) -> bool) -> Result<Recovery> {
    let journal = journal_path(path);
    if !journal.exists() {
        return Ok(Recovery::NothingToDo);
    }
    let (h, _) = Header::read(&journal)?;
    let file = OpenOptions::new().read(true).write(true).open(path)?;
    file.try_lock().map_err(|_| Error::Locked(path.to_path_buf()))?;
    let mut probe = file.try_clone()?;
    let len = file.metadata()?.len();
    let head_ok = len >= h.cd_start && hash_range(&mut probe, 0, h.cd_start)? == h.head_sha256;
    if head_ok && len == h.original_len && hash_range(&mut probe, h.cd_start, len)? == h.tail_sha256 {
        fs::remove_file(&journal)?;
        return Ok(Recovery::AlreadyOriginal);
    }
    if head_ok {
        let _ = file.unlock();
        let complete = is_complete(path);
        let _ = file.try_lock();
        if complete {
            fs::remove_file(&journal)?;
            return Ok(Recovery::Completed);
        }
    }
    restore(&file, &journal)?;
    fs::remove_file(&journal)?;
    sync_dir(&journal);
    Ok(Recovery::RolledBack)
}
