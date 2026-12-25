use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{Read, Take},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use knowzip_archive::{is_knowzip_path, ArchiveBuilder, Compression, Limits};
use knowzip_extractor::{Outcome, Registry};
use knowzip_knowledge::{
    sha256_hex, Catalog, Embedder, VectorStore, VECTORS_PATH, FileRecord, Integrity, Manifest, UnsupportedFile, CATALOG_PATH,
    FORMAT_VERSION, INDEX_VERSION, MANIFEST_PATH,
};
use knowzip_verifier::{Depth, Status};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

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
    #[error("built archive failed verification: {0}")]
    SelfCheck(String),
}

#[derive(Debug, Clone)]
pub struct BuildOptions {
    pub compression: Compression,
    pub chunking: ChunkConfig,
    /// Files above this size are archived (streamed) but not text-extracted.
    pub max_index_file_size: u64,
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
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self { compression: Compression::Deflate, chunking: ChunkConfig::default(), max_index_file_size: 64 << 20, paragraph_vectors: false, max_chunks_per_file: 20_000, max_chunks_total: 500_000 }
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
    pub archive_bytes: u64,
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

/// Accumulates files into a catalog and a standard ZIP, then writes the
/// `.knowzip/` layer and verifies the result.
struct Writer<'a> {
    opts: &'a BuildOptions,
    registry: &'a Registry,
    embedder: Option<&'a dyn Embedder>,
    builder: ArchiveBuilder,
    catalog: Catalog,
    tmp: tempfile::NamedTempFile,
    hashes: BTreeMap<String, String>,
    seen: HashSet<String>,
    stats: BuildStats,
    total_size: u64,
}

impl<'a> Writer<'a> {
    fn new(
        out: &Path,
        opts: &'a BuildOptions,
        registry: &'a Registry,
        embedder: Option<&'a dyn Embedder>,
    ) -> Result<Self, Error> {
        if out.exists() {
            return Err(Error::OutputExists(out.to_path_buf()));
        }
        let tmp = tempfile::NamedTempFile::new()?;
        let catalog = Catalog::create(tmp.path())?;
        catalog.begin()?;
        Ok(Self {
            opts,
            registry,
            embedder,
            builder: ArchiveBuilder::create(out, opts.compression)?,
            catalog,
            tmp,
            hashes: BTreeMap::new(),
            seen: HashSet::new(),
            stats: BuildStats::default(),
            total_size: 0,
        })
    }

    fn add(&mut self, rel: &str, size: u64, reader: &mut dyn Read) -> Result<(), Error> {
        self.stats.files += 1;
        self.total_size += size;
        let (sha, outcome) = if size <= self.opts.max_index_file_size {
            let mut bytes = Vec::with_capacity(size as usize);
            let mut limited: Take<&mut dyn Read> = reader.take(size + 1);
            limited.read_to_end(&mut bytes)?;
            if bytes.len() as u64 > size {
                return Err(std::io::Error::other(format!("{rel} is larger than its declared size")).into());
            }
            self.builder.add_bytes(rel, &bytes)?;
            (sha256_hex(&bytes), self.registry.extract(rel, &bytes))
        } else {
            let mut h = HashingReader { inner: reader, hasher: Sha256::new() };
            self.builder.add_reader(rel, &mut h)?;
            let reason = format!("larger than index limit of {} bytes", self.opts.max_index_file_size);
            (hex::encode(h.hasher.finalize()), Outcome::Unsupported(reason))
        };

        let (kind, status, detail, segments) = match outcome {
            Outcome::Extracted { kind, segments } => (kind, "indexed", None, segments),
            Outcome::Unsupported(r) => ("unknown", "unsupported", Some(r), vec![]),
            Outcome::Failed { kind, reason } => (kind, "failed", Some(reason), vec![]),
        };
        if let Some(reason) = &detail {
            self.stats.unsupported.push(UnsupportedFile { path: rel.to_string(), reason: reason.clone() });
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
                if ordinal as usize >= self.opts.max_chunks_per_file || self.stats.chunks >= self.opts.max_chunks_total {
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
            self.builder.add_knowzip_bytes("vectors/embeddings.bin", v)?;
        }
        self.builder.add_knowzip_bytes("manifest.json", &manifest_bytes)?;
        self.builder.add_knowzip_bytes("catalog.sqlite", &catalog_bytes)?;
        self.builder.add_knowzip_bytes("integrity.json", &integrity.to_vec())?;
        self.builder.finish()?;
        Ok(self.stats)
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
    Ok(())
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
    on_progress(Progress { stage: Stage::Discovery, done: 0, total: 0, current: None });
    let mut files = Vec::new();
    for e in WalkDir::new(src).sort_by_file_name().min_depth(1) {
        let e = e.map_err(|e| std::io::Error::other(e.to_string()))?;
        if e.file_type().is_file() && !e.path_is_symlink() {
            let rel = e.path().strip_prefix(src).expect("child of src").to_string_lossy().replace('\\', "/");
            files.push((rel, e.into_path()));
        }
    }
    if files.is_empty() {
        return Err(Error::Empty(src.to_path_buf()));
    }
    let total = files.len();
    let mut w = Writer::new(out, opts, registry, embedder)?;
    for (n, (rel, path)) in files.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        on_progress(Progress { stage: Stage::Indexing, done: n, total, current: Some(rel.clone()) });
        let mut f = File::open(path)?;
        let size = f.metadata()?.len();
        w.add(rel, size, &mut f)?;
    }
    on_progress(Progress { stage: Stage::Packaging, done: total, total, current: None });
    let mut stats = w.finish(cancel, on_progress)?;
    on_progress(Progress { stage: Stage::Verifying, done: total, total, current: None });
    self_check(out, &mut stats)?;
    Ok(stats)
}

/// Journey 3: add a knowledge layer to an existing ZIP, writing a new archive
/// to `out`. File contents are preserved exactly (they are re-compressed, and
/// timestamps/permissions are not carried over). Any existing `.knowzip/`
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
    let mut w = Writer::new(out, opts, registry, embedder)?;
    let mut done = 0usize;
    let dropped = knowzip_archive::for_each_file(src, &limits, |n| !is_knowzip_path(n), |name, size, reader| {
        if cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("cancelled").into());
        }
        on_progress(Progress { stage: Stage::Indexing, done, total, current: Some(name.to_string()) });
        done += 1;
        w.add(name, size, reader).map_err(|e| match e {
            Error::Archive(a) => a,
            other => std::io::Error::other(other.to_string()).into(),
        })
    })
    .map_err(|e| match e {
        knowzip_archive::Error::Io(io) if io.to_string() == "cancelled" => Error::Cancelled,
        other => other.into(),
    })?;
    on_progress(Progress { stage: Stage::Packaging, done: total, total, current: None });
    let mut stats = w.finish(cancel, on_progress)?;
    stats.dropped_symlinks = dropped;
    on_progress(Progress { stage: Stage::Verifying, done: total, total, current: None });
    self_check(out, &mut stats)?;
    Ok(stats)
}
