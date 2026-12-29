use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{Read, Take},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::human_bytes;
use knowzip_archive::{is_knowzip_path, ArchiveBuilder, Compression, Limits};
use knowzip_extractor::{Outcome, Registry};
use knowzip_knowledge::{
    sha256_hex, Catalog, Embedder, VectorStore, VECTORS_PATH, FileRecord, Integrity, Manifest, UnsupportedFile, CATALOG_PATH,
    FORMAT_VERSION, INDEX_VERSION, MANIFEST_PATH,
};
use knowzip_verifier::{Depth, Status};
use sha2::{Digest, Sha256};

use crate::{chunk_text, extract_mentions, extract_relations, paragraph_texts, summarize, ChunkConfig};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Archive(#[from] knowzip_archive::Error),
    #[error(transparent)]
    Catalog(#[from] knowzip_knowledge::CatalogError),
    #[error(transparent)]
    Verify(#[from] knowzip_verifier::VerifyError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("embedding failed: {0}")]
    Embed(String),
    #[error("cancelled")]
    Cancelled,
    #[error("no files found in {0}")]
    Empty(PathBuf),
    #[error("{0} already exists")]
    OutputExists(PathBuf),
    #[error("not enough free disk space for {path}: about {needed} needed, {available} available", needed = crate::human_bytes(*.needed), available = crate::human_bytes(*.available), path = .path.display())]
    InsufficientSpace { path: PathBuf, needed: u64, available: u64 },
    #[error("this ZIP already has a KnowZIP index; update it into a new file instead of in place")]
    AlreadyIndexed,
    #[error("the update failed and the file could not be restored automatically ({0}); run `knowzip recover` on it")]
    RollbackFailed(String),
    #[error("built archive failed verification: {0}")]
    SelfCheck(String),
}

/// Stay well under the catalog size the reader accepts (`Catalog::MAX_CATALOG_BYTES`, 2 GiB).
const CATALOG_BUDGET: u64 = Catalog::MAX_CATALOG_BYTES / 10 * 8;

/// `BuildOptions::memory_budget` value meaning "ask the system how much memory is free at the
/// moment each big file is about to be read".
pub const LIVE_MEMORY: u64 = u64::MAX;

impl BuildOptions {
    /// Options for this computer: the largest file to make searchable is `requested`
    /// (or a share of its memory when `None`), with the text and passage caps that
    /// go with it. Fails, with an explanation, when the request cannot fit in memory.
    pub fn for_machine(requested: Option<u64>) -> Result<Self, String> {
        let (total, available) = knowzip_hardware_detection::memory();
        let limit = match requested {
            Some(r) => {
                crate::limits::check_requested_limit(r, total)?;
                r
            }
            None => crate::limits::default_file_limit(total),
        };
        let mut o = Self::with_file_limit(limit, (available > 0).then_some(LIVE_MEMORY));
        o.limit_explicit = requested.is_some();
        Ok(o)
    }

    /// `limit` as the largest file, and the caps derived from it.
    pub fn with_file_limit(limit: u64, memory_budget: Option<u64>) -> Self {
        let (text, chunks) = crate::limits::derived_caps(limit);
        Self {
            compression: Compression::Deflate,
            chunking: ChunkConfig::default(),
            max_index_file_size: limit,
            max_extracted_text: text,
            memory_budget,
            memory_check_over: 64 << 20,
            limit_explicit: false,
            paragraph_vectors: false,
            max_chunks_per_file: chunks,
            max_chunks_total: chunks,
            check_free_space: true,
            preserve_entries: true,
            embed_per_sec: crate::DEFAULT_EMBED_PER_SEC,
        }
    }

    /// Options for reading the entries of a ZIP that someone else made. Its declared sizes
    /// are only as trustworthy as its author, so a limit that grew with this computer's
    /// memory is held to 256 MB unless the person set the limit themselves.
    pub fn for_foreign_zip(&self) -> Self {
        const CAP: u64 = 256_000_000;
        if self.limit_explicit || self.max_index_file_size <= CAP {
            return self.clone();
        }
        let (text, chunks) = crate::limits::derived_caps(CAP);
        Self { max_index_file_size: CAP, max_extracted_text: text, max_chunks_per_file: chunks.min(self.max_chunks_per_file), max_chunks_total: chunks.min(self.max_chunks_total), ..self.clone() }
    }

    /// Passages the archive may hold. With embeddings it is also bounded by how many vectors the
    /// reader accepts (`MAX_VECTOR_BYTES`), so a build can never write a file KnowZIP then refuses to open.
    pub fn chunk_cap(&self, vector_dims: Option<usize>) -> usize {
        match vector_dims {
            Some(d) => self.max_chunks_total.min(crate::limits::max_vectors(d) / if self.paragraph_vectors { 4 } else { 1 }),
            None => self.max_chunks_total,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BuildOptions {
    pub compression: Compression,
    pub chunking: ChunkConfig,
    /// Files above this size are archived (streamed) but not text-extracted.
    pub max_index_file_size: u64,
    /// Text one file may produce before it is refused (see `derived_caps`).
    pub max_extracted_text: usize,
    /// Memory (bytes) a big file may use. A file over `memory_check_over` whose expected
    /// need is above this is skipped with an explanation instead of risking the machine.
    /// `LIVE_MEMORY` checks the free memory at that moment; `None` turns the check off.
    pub memory_budget: Option<u64>,
    /// Files at or below this size are never memory-checked.
    pub memory_check_over: u64,
    /// The person chose `max_index_file_size` themselves (as opposed to the computer's default).
    pub limit_explicit: bool,
    /// Also embed each paragraph of multi-paragraph chunks (about 3x the
    /// build time and archive size). Helps vector-only search find one fact
    /// buried among several, but hurt hybrid ranking in evaluation, so off
    /// by default.
    pub paragraph_vectors: bool,
    /// Passages one file may contribute. A file that would exceed it stays in
    /// the ZIP but is only searchable up to this point, and is reported.
    pub max_chunks_per_file: usize,
    /// Passages in the whole archive (bounds index size and embedding time).
    pub max_chunks_total: usize,
    /// Refuse to start when the output disk is known not to have room (see `estimate`).
    pub check_free_space: bool,
    /// When adding to an existing ZIP, copy the original entries as stored (no
    /// recompression; timestamps and permissions are kept). Turn off to rewrite them.
    pub preserve_entries: bool,
    /// Measured embedding speed, passages per second, used only for the space and time estimate.
    pub embed_per_sec: f64,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self::with_file_limit(256_000_000, None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Discovery,
    Indexing,
    Packaging,
    Embedding,
    Verifying,
}

#[derive(Debug, Clone)]
pub struct Progress {
    pub stage: Stage,
    pub done: usize,
    pub total: usize,
    pub current: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct BuildStats {
    pub files: usize,
    pub indexed_files: usize,
    pub chunks: usize,
    pub duplicate_chunks_skipped: usize,
    pub entities: usize,
    pub relations: usize,
    /// Unsupported or failed files: archived intact, not searchable.
    pub unsupported: Vec<UnsupportedFile>,
    /// Symlink entries in a source ZIP. They cannot be carried over.
    pub dropped_symlinks: Vec<String>,
    /// Chosen items that were left out of a new ZIP (links, clutter, unreadable files) and why.
    pub skipped: Vec<UnsupportedFile>,
    /// Names changed to avoid overwriting another file: `(wanted, used)`.
    pub renamed: Vec<(String, String)>,
    pub archive_bytes: u64,
    /// Things worth a second look that did not stop anything (for example text read in a guessed encoding).
    pub notes: Vec<String>,
    /// Files skipped only because of the size limit: `(path, size)`. Lets a caller suggest a limit that would work.
    pub size_limited: Vec<(String, u64)>,
}

/// Hashes bytes as they stream past.
struct HashingReader<'a> {
    inner: &'a mut dyn Read,
    hasher: Sha256,
}

impl Read for HashingReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }
}

/// The files of the `.knowzip/` directory, ready to be written.
pub(crate) struct Layer {
    pub manifest: Vec<u8>,
    pub catalog: Vec<u8>,
    pub integrity: Vec<u8>,
    pub vectors: Option<Vec<u8>>,
}

impl Layer {
    /// `(path relative to .knowzip/, bytes)`, vectors first, integrity last.
    pub fn entries(&self) -> Vec<(&'static str, &[u8])> {
        let mut v = Vec::new();
        if let Some(x) = &self.vectors {
            v.push(("vectors/embeddings.bin", x.as_slice()));
        }
        v.push(("manifest.json", self.manifest.as_slice()));
        v.push(("catalog.sqlite", self.catalog.as_slice()));
        v.push(("integrity.json", self.integrity.as_slice()));
        v
    }
}

/// Accumulates files into a catalog and a standard ZIP, then writes the
/// `.knowzip/` layer and verifies the result.
struct Writer<'a> {
    opts: &'a BuildOptions,
    registry: &'a Registry,
    embedder: Option<&'a dyn Embedder>,
    /// None when the layer is being added to an existing file in place.
    builder: Option<ArchiveBuilder>,
    catalog: Catalog,
    tmp: tempfile::NamedTempFile,
    hashes: BTreeMap<String, String>,
    seen: HashSet<String>,
    stats: BuildStats,
    total_size: u64,
    /// Passages allowed in this archive (see `BuildOptions::chunk_cap`).
    chunk_cap: usize,
    /// Running estimate of the catalog's size, to stay under what the reader accepts.
    catalog_bytes: u64,
}

impl<'a> Writer<'a> {
    fn new(
        out: Option<&Path>,
        opts: &'a BuildOptions,
        registry: &'a Registry,
        embedder: Option<&'a dyn Embedder>,
    ) -> Result<Self, Error> {
        if let Some(out) = out.filter(|o| o.exists()) {
            return Err(Error::OutputExists(out.to_path_buf()));
        }
        let tmp = tempfile::NamedTempFile::new()?;
        let catalog = Catalog::create(tmp.path())?;
        catalog.begin()?;
        Ok(Self {
            opts,
            registry,
            embedder,
            builder: out.map(|o| ArchiveBuilder::create(o, opts.compression)).transpose()?,
            catalog,
            tmp,
            hashes: BTreeMap::new(),
            seen: HashSet::new(),
            stats: BuildStats::default(),
            total_size: 0,
            chunk_cap: opts.chunk_cap(embedder.map(|e| e.info().dimensions as usize)),
            catalog_bytes: 0,
        })
    }

    /// `store`: write the content into the new archive. Pass false when it will be
    /// copied separately without recompression.
    fn add(&mut self, rel: &str, size: u64, reader: &mut dyn Read, store: bool) -> Result<(), Error> {
        self.stats.files += 1;
        self.total_size += size;
        // A big file is only read into memory when it is expected to fit right now.
        let too_big_for_memory = match self.opts.memory_budget {
            Some(budget) if size > self.opts.memory_check_over => {
                // The free memory changes during a long build, so look at it again for each big file.
                let budget = if budget == LIVE_MEMORY {
                    match knowzip_hardware_detection::memory().1 {
                        0 => u64::MAX,
                        free => free,
                    }
                } else {
                    budget
                };
                let need = crate::limits::memory_needed(rel, size);
                (need > budget).then_some((need, budget))
            }
            _ => None,
        };
        let (sha, outcome, enc_note) = if size <= self.opts.max_index_file_size && too_big_for_memory.is_none() {
            // `size` comes from the ZIP's header, which can lie: let the buffer grow instead of trusting it.
            let mut bytes = Vec::with_capacity(size.min(64 << 20) as usize);
            let mut limited: Take<&mut dyn Read> = reader.take(size + 1);
            limited.read_to_end(&mut bytes)?;
            if bytes.len() as u64 > size {
                return Err(std::io::Error::other(format!("{rel} changed while it was being added")).into());
            }
            if let (true, Some(b)) = (store, self.builder.as_mut()) {
                b.add_bytes(rel, &bytes)?;
            }
            let outcome = self.registry.extract_limited(rel, &bytes, self.opts.max_extracted_text);
            let note = if matches!(outcome, Outcome::Extracted { .. }) { self.registry.encoding_note(rel, &bytes) } else { None };
            (sha256_hex(&bytes), outcome, note)
        } else {
            let mut h = HashingReader { inner: reader, hasher: Sha256::new() };
            if let (true, Some(b)) = (store, self.builder.as_mut()) {
                b.add_reader(rel, &mut h)?;
            } else {
                std::io::copy(&mut h, &mut std::io::sink())?;
            }
            let reason = match too_big_for_memory {
                Some((need, budget)) => format!(
                    "making a {} file searchable needs about {} of memory and only {} is free right now; close other programs or split the file",
                    human_bytes(size), human_bytes(need), human_bytes(budget)
                ),
                None => {
                    self.stats.size_limited.push((rel.to_string(), size));
                    format!("it is {}, over the {} limit for making a file searchable (it is still stored in the ZIP)", human_bytes(size), human_bytes(self.opts.max_index_file_size))
                }
            };
            (hex::encode(h.hasher.finalize()), Outcome::Unsupported(reason), None)
        };

        let (kind, status, detail, segments) = match outcome {
            // A readable file with nothing in it (blank, or a table with only a header) is
            // reported, not silently counted as "0 indexed".
            Outcome::Extracted { kind, segments } if segments.iter().all(|s| s.text.trim().is_empty()) => (kind, "empty", Some("it has no text in it".to_string()), segments),
            Outcome::Extracted { kind, segments } => (kind, "indexed", None, segments),
            Outcome::Unsupported(r) => ("unknown", "unsupported", Some(r), vec![]),
            Outcome::Failed { kind, reason } => (kind, "failed", Some(reason), vec![]),
        };
        if let Some(reason) = &detail {
            self.stats.unsupported.push(UnsupportedFile { path: rel.to_string(), reason: reason.clone() });
        }
        // Text that was not UTF-8 is searchable, but say how it was read.
        let detail = detail.or_else(|| enc_note.as_ref().map(|n| format!("read as {n}")));
        if let Some(n) = &enc_note {
            self.stats.notes.push(format!("{rel}: read as {n}; check that the text looks right"));
        }
        let file_id = self.catalog.insert_file(&FileRecord {
            path: rel,
            sha256: &sha,
            size,
            kind,
            status,
            detail: detail.as_deref(),
        })?;
        self.hashes.insert(rel.to_string(), sha);

        let (mut ordinal, mut any) = (0u32, false);
        let mut truncated = false;
        'segments: for seg in &segments {
            for c in chunk_text(&seg.text, &self.opts.chunking) {
                if ordinal as usize >= self.opts.max_chunks_per_file || self.stats.chunks >= self.chunk_cap || self.catalog_bytes > CATALOG_BUDGET {
                    truncated = true;
                    break 'segments;
                }
                // Skip boilerplate repeated verbatim anywhere in the archive.
                let norm = c.text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
                if !self.seen.insert(sha256_hex(norm.as_bytes())) {
                    self.stats.duplicate_chunks_skipped += 1;
                    continue;
                }
                let chunk_id = self.catalog.insert_chunk(
                    file_id,
                    ordinal,
                    &seg.location,
                    seg.heading.as_deref(),
                    &c.text,
                    &sha256_hex(c.text.as_bytes()),
                    c.byte_start as u64,
                    c.byte_end as u64,
                )?;
                self.enrich_chunk(chunk_id, &c.text, seg.heading.as_deref())?;
                // Measured: the catalog (text, index, entities) comes to about 2.6x the text plus a little per passage.
                self.catalog_bytes += (c.text.len() as f64 * 2.6) as u64 + 500;
                ordinal += 1;
                self.stats.chunks += 1;
                any = true;
            }
        }
        if truncated {
            let reason = format!("only the first {ordinal} passages are searchable (index limit reached)");
            self.stats.unsupported.push(UnsupportedFile { path: rel.to_string(), reason });
        }
        self.stats.indexed_files += usize::from(any);
        if any {
            let pairs: Vec<(Option<String>, String)> = segments.iter().map(|s| (s.heading.clone(), s.text.clone())).collect();
            let sm = summarize(rel, kind, &pairs);
            self.catalog.set_summary(file_id, sm.title.as_deref(), &sm.summary, &sm.outline, sm.words)?;
        }
        Ok(())
    }

    /// Record the entities and relationships found in one chunk. Offsets are
    /// relative to the chunk text, like the chunk's own provenance.
    fn enrich_chunk(&mut self, chunk_id: i64, text: &str, heading: Option<&str>) -> Result<(), Error> {
        let mentions = extract_mentions(text);
        for m in &mentions {
            let id = self.catalog.entity(m.kind, &m.value, &m.norm)?;
            self.catalog.add_mention(id, chunk_id, m.start, m.end)?;
        }
        // Slides and sections name their subject in the heading; use its last component.
        let subject_heading = heading.map(|h| h.rsplit(" > ").next().unwrap_or(h));
        for r in extract_relations(text, subject_heading, &mentions) {
            let subject = self.catalog.entity(r.subject.kind, &r.subject.value, &r.subject.norm)?;
            let object = match &r.object {
                Some(o) => Some(self.catalog.entity(o.kind, &o.value, &o.norm)?),
                None => None,
            };
            self.catalog.add_relation(subject, &r.predicate, object, &r.object_text, chunk_id, &r.evidence, r.basis)?;
            self.stats.relations += 1;
        }
        Ok(())
    }

    /// Embed every chunk (heading + text) and return the serialized store.
    fn embed_chunks(
        &self,
        embedder: &dyn Embedder,
        cancel: &AtomicBool,
        on_progress: &mut dyn FnMut(Progress),
    ) -> Result<Vec<u8>, Error> {
        // One vector for each chunk, plus one per paragraph of multi-paragraph
        // chunks (max-similarity retrieval): a single averaged vector cannot
        // match one fact buried among several in the same chunk.
        let rows: Vec<(i64, String)> = {
            let mut st = self.catalog.connection().prepare("SELECT id, heading, text FROM chunks ORDER BY id")
                .map_err(|e| Error::Embed(e.to_string()))?;
            let mapped = st
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, String>(2)?)))
                .map_err(|e| Error::Embed(e.to_string()))?;
            let mut rows = Vec::new();
            for m in mapped {
                let (id, heading, text) = m.map_err(|e| Error::Embed(e.to_string()))?;
                let with_heading = |t: &str| match &heading { Some(h) => format!("{h}\n{t}"), None => t.to_string() };
                rows.push((id, with_heading(&text)));
                if self.opts.paragraph_vectors {
                    let paras = paragraph_texts(&text);
                    if paras.len() > 1 {
                        for p in paras.iter().filter(|p| p.split_whitespace().count() >= 4) {
                            rows.push((-id, with_heading(p)));
                        }
                    }
                }
            }
            rows
        };
        let info = embedder.info();
        let mut store = VectorStore::new(info.dimensions as usize);
        let total = rows.len();
        for group in rows.chunks(64) {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            on_progress(Progress { stage: Stage::Embedding, done: store.len(), total, current: None });
            let texts: Vec<&str> = group.iter().map(|(_, t)| t.as_str()).collect();
            let vecs = embedder.embed_passages(&texts).map_err(|e| Error::Embed(e.to_string()))?;
            if vecs.len() != group.len() {
                return Err(Error::Embed("embedder returned the wrong number of vectors".into()));
            }
            for ((id, _), v) in group.iter().zip(vecs) {
                store.push(*id, &v).map_err(|e| Error::Embed(e.to_string()))?;
            }
        }
        Ok(store.to_bytes())
    }

    fn finish(
        mut self,
        cancel: &AtomicBool,
        on_progress: &mut dyn FnMut(Progress),
    ) -> Result<BuildStats, Error> {
        let layer = self.build_layer(cancel, on_progress)?;
        let mut builder = self.builder.take().expect("new-file build has a builder");
        for (name, bytes) in layer.entries() {
            builder.add_knowzip_bytes(name, bytes)?;
        }
        builder.finish()?;
        Ok(self.stats)
    }

    /// Finish the catalog, embed, and produce the `.knowzip/` files (nothing is written yet).
    fn build_layer(
        &mut self,
        cancel: &AtomicBool,
        on_progress: &mut dyn FnMut(Progress),
    ) -> Result<Layer, Error> {
        self.stats.entities = self.catalog.entity_count()?;
        self.catalog.finish()?;
        let vectors = match self.embedder {
            Some(e) if self.stats.chunks > 0 => Some(self.embed_chunks(e, cancel, on_progress)?),
            _ => None,
        };
        let catalog_bytes = fs::read(self.tmp.path())?;
        let mut id_src = String::new();
        for (p, h) in &self.hashes {
            id_src.push_str(&format!("{p}\0{h}\n"));
        }
        let manifest = Manifest {
            format_version: FORMAT_VERSION,
            min_reader_version: 1,
            archive_id: sha256_hex(id_src.as_bytes())[..32].to_string(),
            created_unix: SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
            generator: format!("knowzip {}", env!("CARGO_PKG_VERSION")),
            file_count: self.stats.files,
            total_size: self.total_size,
            document_count: self.stats.indexed_files,
            chunk_count: self.stats.chunks,
            embedding: self.embedder.filter(|_| vectors.is_some()).map(|e| e.info()),
            index_version: INDEX_VERSION,
            features: {
                let mut f = vec!["fts5".to_string(), "summaries".into(), "entities".into(), "relations".into()];
                if vectors.is_some() {
                    f.push("vectors-exact".into());
                }
                f
            },
            content_hashes: std::mem::take(&mut self.hashes),
            unsupported: self.stats.unsupported.clone(),
            entity_count: self.stats.entities,
            relation_count: self.stats.relations,
        };
        let manifest_bytes = manifest.to_vec();
        let mut integrity = Integrity {
            algorithm: "sha256".into(),
            files: [
                (MANIFEST_PATH.to_string(), sha256_hex(&manifest_bytes)),
                (CATALOG_PATH.to_string(), sha256_hex(&catalog_bytes)),
            ]
            .into(),
        };
        if let Some(v) = &vectors {
            integrity.files.insert(VECTORS_PATH.to_string(), sha256_hex(v));
        }
        Ok(Layer { manifest: manifest_bytes, catalog: catalog_bytes, integrity: integrity.to_vec(), vectors })
    }
}

fn self_check(out: &Path, stats: &mut BuildStats) -> Result<(), Error> {
    match knowzip_verifier::verify(out, Depth::Full, &Limits::default())? {
        Status::Valid(_) => {}
        other => {
            let _ = fs::remove_file(out);
            return Err(Error::SelfCheck(format!("{other:?}")));
        }
    }
    stats.archive_bytes = fs::metadata(out)?.len();
    readable_by_the_app(out)?;
    Ok(())
}

/// Open the result the way the app will, with the same size caps, so a build never reports
/// success for an archive that cannot be searched.
fn readable_by_the_app(out: &Path) -> Result<(), Error> {
    let limits = Limits::default();
    Catalog::open_from_archive(out, &limits).map_err(|e| Error::SelfCheck(format!("the search index cannot be opened: {e}")))?;
    let has_vectors = knowzip_archive::inspect(out, &limits)?.entries.iter().any(|e| e.name == knowzip_knowledge::VECTORS_PATH);
    if has_vectors {
        let bytes = knowzip_archive::read_entry(out, knowzip_knowledge::VECTORS_PATH, &limits.with_max_entry_size(knowzip_knowledge::MAX_VECTOR_BYTES))
            .map_err(|e| Error::SelfCheck(format!("the vectors cannot be read back: {e}")))?;
        knowzip_knowledge::VectorStore::from_bytes(&bytes).map_err(|e| Error::SelfCheck(format!("the vectors are not valid: {e}")))?;
    }
    Ok(())
}

/// Stop early, before anything is written, when the output disk cannot hold the result.
fn preflight(
    files: &[crate::SourceFile],
    out: &Path,
    opts: &BuildOptions,
    embedding: bool,
    raw_copy: bool,
) -> Result<(), Error> {
    if !opts.check_free_space {
        return Ok(());
    }
    let inputs = crate::EstimateInputs { embeddings: embedding, embed_per_sec: opts.embed_per_sec, raw_copy, max_file_bytes: opts.max_index_file_size, ..Default::default() };
    let est = crate::estimate(files, &inputs);
    crate::check_space(&est, out).map_err(|(needed, available)| Error::InsufficientSpace { path: out.to_path_buf(), needed, available })
}

/// Build a standard ZIP of folder `src` containing a `.knowzip/` knowledge
/// layer. Original files are stored byte-for-byte; extraction problems never
/// block archiving, they are reported in `BuildStats::unsupported`.
pub fn build_knowzip(
    src: &Path,
    out: &Path,
    opts: &BuildOptions,
    registry: &Registry,
    embedder: Option<&dyn Embedder>,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<BuildStats, Error> {
    build_from_selection(&[src.to_path_buf()], out, opts, registry, embedder, cancel, on_progress)
}

/// Build a ZIP from any mix of files and folders (see `plan_selection` for how
/// names are chosen). Nothing chosen is modified.
pub fn build_from_selection(
    sources: &[PathBuf],
    out: &Path,
    opts: &BuildOptions,
    registry: &Registry,
    embedder: Option<&dyn Embedder>,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<BuildStats, Error> {
    on_progress(Progress { stage: Stage::Discovery, done: 0, total: 0, current: None });
    let plan = crate::plan_selection(sources, Some(out)).map_err(|e| match e {
        crate::PlanError::Io(io) => Error::Io(io),
        crate::PlanError::NoFiles | crate::PlanError::Nothing => Error::Empty(sources.first().cloned().unwrap_or_default()),
        other => Error::Io(std::io::Error::other(other.to_string())),
    })?;
    let total = plan.files.len();
    let sizes: Vec<crate::SourceFile> = plan.files.iter().map(|f| crate::SourceFile { name: f.rel.clone(), size: f.size, compressed: None }).collect();
    preflight(&sizes, out, opts, embedder.is_some(), false)?;
    let mut w = Writer::new(Some(out), opts, registry, embedder)?;
    for (n, f) in plan.files.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        on_progress(Progress { stage: Stage::Indexing, done: n, total, current: Some(f.rel.clone()) });
        let mut file = File::open(&f.path)?;
        let size = file.metadata()?.len();
        w.add(&f.rel, size, &mut file, true)?;
    }
    on_progress(Progress { stage: Stage::Packaging, done: total, total, current: None });
    let mut stats = w.finish(cancel, on_progress)?;
    stats.skipped = plan.skipped.iter().map(|s| UnsupportedFile { path: s.path.to_string_lossy().into_owned(), reason: s.reason.clone() }).collect();
    stats.renamed = plan.renamed.clone();
    on_progress(Progress { stage: Stage::Verifying, done: total, total, current: None });
    self_check(out, &mut stats)?;
    Ok(stats)
}

/// Journey 3: add a knowledge layer to an existing ZIP, writing a new archive
/// to `out`. File contents are preserved exactly (entries are copied as stored, so
/// timestamps and permissions are kept too). Any existing `.knowzip/`
/// layer in the source is replaced. The source file is never modified.
pub fn index_existing_zip(
    src: &Path,
    out: &Path,
    opts: &BuildOptions,
    registry: &Registry,
    embedder: Option<&dyn Embedder>,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<BuildStats, Error> {
    on_progress(Progress { stage: Stage::Discovery, done: 0, total: 0, current: None });
    let limits = Limits::default();
    let info = knowzip_archive::inspect(src, &limits)?;
    let total = info.file_count;
    if total == 0 {
        return Err(Error::Empty(src.to_path_buf()));
    }
    let opts = &opts.for_foreign_zip();
    preflight(&crate::scan_zip(src)?, out, opts, embedder.is_some(), opts.preserve_entries)?;
    let raw = opts.preserve_entries;
    let mut w = Writer::new(Some(out), opts, registry, embedder)?;
    let mut done = 0usize;
    let dropped = knowzip_archive::for_each_file(src, &limits, |n| !is_knowzip_path(n), |name, size, reader| {
        if cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("cancelled").into());
        }
        on_progress(Progress { stage: Stage::Indexing, done, total, current: Some(name.to_string()) });
        done += 1;
        w.add(name, size, reader, !raw).map_err(|e| match e {
            Error::Archive(a) => a,
            other => std::io::Error::other(other.to_string()).into(),
        })
    })
    .map_err(|e| match e {
        knowzip_archive::Error::Io(io) if io.to_string() == "cancelled" => Error::Cancelled,
        other => other.into(),
    })?;
    on_progress(Progress { stage: Stage::Packaging, done: total, total, current: None });
    if raw {
        // Every entry was just read to the end (CRC checked) and hashed; the
        // full verification below re-checks the copy against those hashes.
        w.builder.as_mut().expect("new-file build").copy_originals_from(src)?;
    }
    let mut stats = w.finish(cancel, on_progress)?;
    stats.dropped_symlinks = dropped;
    on_progress(Progress { stage: Stage::Verifying, done: total, total, current: None });
    self_check(out, &mut stats)?;
    Ok(stats)
}

/// Add a knowledge layer to an existing ZIP **in the same file**, using
/// almost no extra disk space. Opt-in, because it modifies the original.
///
/// The slow part (reading and indexing every file) happens first and never
/// touches the file. Only then is the file changed, in a short, journaled step
/// (see `knowzip_archive::InPlaceUpdate`): the result is fully verified and, if
/// anything is wrong, or the process dies, the original bytes are restored.
/// A ZIP that already has an index is refused (use `index_existing_zip`).
pub fn index_in_place(
    zip: &Path,
    opts: &BuildOptions,
    registry: &Registry,
    embedder: Option<&dyn Embedder>,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<BuildStats, Error> {
    use knowzip_archive::InPlaceUpdate;

    on_progress(Progress { stage: Stage::Discovery, done: 0, total: 0, current: None });
    let limits = Limits::default();
    let info = knowzip_archive::inspect(zip, &limits)?;
    if info.has_knowzip {
        return Err(Error::AlreadyIndexed);
    }
    if info.file_count == 0 {
        return Err(Error::Empty(zip.to_path_buf()));
    }
    let opts = &opts.for_foreign_zip();
    if opts.check_free_space {
        let inputs = crate::EstimateInputs {
            mode: crate::WriteMode::InPlace,
            embeddings: embedder.is_some(),
            embed_per_sec: opts.embed_per_sec,
            raw_copy: true,
            max_file_bytes: opts.max_index_file_size,
            ..Default::default()
        };
        let est = crate::estimate(&crate::scan_zip(zip)?, &inputs);
        crate::check_space(&est, zip).map_err(|(needed, available)| Error::InsufficientSpace { path: zip.to_path_buf(), needed, available })?;
    }

    // Phase 1: read-only. Everything the layer needs is computed here.
    let total = info.file_count;
    let mut w = Writer::new(None, opts, registry, embedder)?;
    let mut done = 0usize;
    knowzip_archive::for_each_file(zip, &limits, |n| !is_knowzip_path(n), |name, size, reader| {
        if cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("cancelled").into());
        }
        on_progress(Progress { stage: Stage::Indexing, done, total, current: Some(name.to_string()) });
        done += 1;
        w.add(name, size, reader, false).map_err(|e| match e {
            Error::Archive(a) => a,
            other => std::io::Error::other(other.to_string()).into(),
        })
    })
    .map_err(|e| match e {
        knowzip_archive::Error::Io(io) if io.to_string() == "cancelled" => Error::Cancelled,
        other => other.into(),
    })?;
    let layer = w.build_layer(cancel, on_progress)?;
    let mut stats = std::mem::take(&mut w.stats);
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }

    // Phase 2: the short, journaled write. From here on the file is restored on any failure.
    on_progress(Progress { stage: Stage::Packaging, done: total, total, current: None });
    let mut update = InPlaceUpdate::begin(zip)?;
    let written = update.append_layer(&layer.entries());
    let outcome = written.map_err(Error::from).and_then(|()| {
        if update.originals_intact()? {
            Ok(())
        } else {
            Err(Error::SelfCheck("the original entries changed while writing".into()))
        }
    });
    update.unlock();
    let outcome = outcome.and_then(|()| {
        on_progress(Progress { stage: Stage::Verifying, done: total, total, current: None });
        match knowzip_verifier::verify(zip, Depth::Full, &limits)? {
            Status::Valid(_) => readable_by_the_app(zip),
            other => Err(Error::SelfCheck(format!("{other:?}"))),
        }
    });
    match outcome {
        Ok(()) => {
            update.commit()?;
            stats.archive_bytes = fs::metadata(zip)?.len();
            Ok(stats)
        }
        Err(e) => {
            update.rollback().map_err(|r| Error::RollbackFailed(format!("{r}; original error: {e}")))?;
            Err(e)
        }
    }
}

/// Resolve an interrupted in-place update (see `knowzip_archive::recover`). The
/// file is kept if it is a complete, verifying update, and otherwise restored to
/// its original bytes.
pub fn recover_in_place(zip: &Path) -> Result<knowzip_archive::Recovery, Error> {
    Ok(knowzip_archive::recover(zip, |p| matches!(knowzip_verifier::verify(p, Depth::Full, &Limits::default()), Ok(Status::Valid(_))))?)
}
