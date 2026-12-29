//! All app behaviour, free of any GUI dependency so it can be tested. The
//! Tauri commands in `commands.rs` are thin wrappers around this.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use knowzip_answer::{ask as ask_question, AskOptions, Level, Support};
use knowzip_archive::{inspect, read_entry, read_entry_prefix, Limits};
use knowzip_extractor::Registry;
use knowzip_hardware_detection as hwd;
use knowzip_indexer::{build_from_selection, index_existing_zip, BuildOptions, Progress, Stage};
use knowzip_inference::{E5Embedder, EmbedAccel, HttpGenerator};
use knowzip_knowledge::{Catalog, Embedder, Generator, Manifest, VectorStore, MANIFEST_PATH, VECTORS_PATH};
use knowzip_model_manager as mm;
use knowzip_retrieval::{fts_search, hybrid_search_weighted, route, Hit, VectorSearcher, FOUND_KEYWORD, FOUND_PARAGRAPH, FOUND_VECTOR};
use knowzip_verifier::{verify, Depth, Status};

use crate::dto::*;
use crate::settings::{Backend, Gpu, Performance, Settings};

/// The embedding model offered first to new installs (catalogue id). Archives remember which build made
/// their vectors, and the matching installed variant is used for each.
pub const EMBEDDING_ID: &str = mm::RECOMMENDED_EMBEDDING;

/// `parent/stem`, or `parent/stem (2)` and so on; creates and returns the empty folder.
fn unique_folder(parent: &Path, stem: &str) -> std::io::Result<PathBuf> {
    fs::create_dir_all(parent)?;
    let clean: String = stem.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '\0') { '_' } else { c }).collect();
    for n in 1..10_000 {
        let name = if n == 1 { clean.clone() } else { format!("{clean} ({n})") };
        let p = parent.join(name);
        match fs::create_dir(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("could not find a free folder name"))
}

/// Watches embedding progress events to measure real speed.
#[derive(Default)]
struct RateTracker {
    started: Option<Instant>,
    done: usize,
    last: Option<Instant>,
}

impl RateTracker {
    fn see(&mut self, p: &Progress) {
        if p.stage == Stage::Embedding {
            let now = Instant::now();
            self.started.get_or_insert(now);
            self.done = p.done;
            self.last = Some(now);
        }
    }

    /// Passages per second, only when enough ran to be meaningful.
    fn rate(&self) -> Option<f64> {
        let secs = self.last?.duration_since(self.started?).as_secs_f64();
        (secs >= 5.0 && self.done >= 20).then_some(self.done as f64 / secs)
    }
}

pub type CoreResult<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    knowzip_archive::plain_error(&e.to_string())
}

/// An open archive: its validated knowledge layer, ready to query.
pub struct Session {
    pub path: PathBuf,
    pub dto: ArchiveDto,
    catalog: Option<Mutex<Catalog>>,
    vectors: Option<Arc<VectorStore>>,
    /// The installed embedding model that made this archive's vectors (None: keyword search only).
    embed_id: Option<String>,
}

pub struct Core {
    dir: PathBuf,
    settings: Mutex<Settings>,
    session: Mutex<Option<Arc<Session>>>,
    /// The loaded embedding model and the performance mode it was loaded for.
    embedder: Mutex<Option<LoadedEmbedder>>,
    native: Mutex<Option<(PathBuf, Arc<dyn Generator>)>>,
    /// When a model was last used, and how many jobs are running right now.
    last_used: Mutex<Instant>,
    busy: AtomicUsize,
}

/// The loaded embedding model with the mode and hardware it was loaded for.
type LoadedEmbedder = ((Performance, EmbedAccel, String), Arc<E5Embedder>);

/// Marks a long job as running so its models are not unloaded under it.
pub struct JobGuard<'a>(&'a Core);

impl Drop for JobGuard<'_> {
    fn drop(&mut self) {
        self.0.busy.fetch_sub(1, Ordering::SeqCst);
        self.0.touch();
    }
}

fn level_key(l: Level) -> &'static str {
    match l {
        Level::Strong => "strong",
        Level::Moderate => "moderate",
        Level::Weak => "weak",
        Level::Insufficient => "insufficient",
    }
}

fn found_by(bits: u8) -> Vec<String> {
    let mut v = vec![];
    if bits & FOUND_KEYWORD != 0 {
        v.push("keyword".to_string());
    }
    if bits & (FOUND_VECTOR | FOUND_PARAGRAPH) != 0 {
        v.push("meaning".to_string());
    }
    v
}

fn hit_dto(h: &Hit) -> HitDto {
    HitDto {
        path: h.chunk.path.clone(),
        location: h.chunk.location.to_string(),
        heading: h.chunk.heading.clone(),
        snippet: h.snippet.clone(),
        score: h.score,
        found_by: found_by(h.found_by),
    }
}

impl Core {
    pub fn new(config_dir: PathBuf) -> Self {
        let settings = Settings::load(&config_dir);
        Self {
            dir: config_dir,
            settings: Mutex::new(settings),
            session: Mutex::new(None),
            embedder: Mutex::new(None),
            native: Mutex::new(None),
            last_used: Mutex::new(Instant::now()),
            busy: AtomicUsize::new(0),
        }
    }

    // ---------------------------------------------------------- settings

    pub fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    pub fn update_settings(&self, new: Settings) -> CoreResult<Settings> {
        let new = new.sanitized();
        // A value that was already saved is left alone (it may have come from another computer and is
        // clamped when used), so saving an unrelated setting never fails because of it.
        if let Some(mb) = new.max_file_mb.filter(|mb| Some(*mb) != self.settings().max_file_mb) {
            // Refuse a limit this computer cannot fit, with the numbers, instead of saving it and failing later.
            let (total, _) = hwd::memory();
            knowzip_indexer::check_requested_limit(mb.saturating_mul(1_000_000), total)?;
        }
        let old_dir = self.model_root();
        let old_perf = self.settings().performance;
        let old_accel = self.settings().embed_accel;
        *self.settings.lock().unwrap() = new.clone();
        new.save(&self.dir).map_err(err)?;
        if self.model_root() != old_dir {
            // A different model folder invalidates what we loaded from the old one.
            *self.embedder.lock().unwrap() = None;
            *self.native.lock().unwrap() = None;
        }
        if new.performance != old_perf || new.embed_accel != old_accel {
            *self.embedder.lock().unwrap() = None; // reloads with the new thread count when next needed
        }
        Ok(new)
    }

    // ------------------------------------------------------ memory use

    pub fn touch(&self) {
        *self.last_used.lock().unwrap() = Instant::now();
    }

    fn job(&self) -> JobGuard<'_> {
        self.busy.fetch_add(1, Ordering::SeqCst);
        self.touch();
        JobGuard(self)
    }

    /// Free the models if nothing has used them for the configured time and no
    /// job is running. Returns true when memory was released. `now` is a
    /// parameter so this can be tested without waiting.
    pub fn unload_idle(&self, now: Instant) -> bool {
        let minutes = self.settings().unload_after_minutes;
        if minutes == 0 || self.busy.load(Ordering::SeqCst) > 0 {
            return false;
        }
        let idle = now.saturating_duration_since(*self.last_used.lock().unwrap());
        idle >= Duration::from_secs(u64::from(minutes) * 60) && self.unload_models()
    }

    /// Free the models now (unless a job is using them). True if anything was loaded.
    pub fn unload_models(&self) -> bool {
        if self.busy.load(Ordering::SeqCst) > 0 {
            return false;
        }
        let a = self.embedder.lock().unwrap().take().is_some();
        let b = self.native.lock().unwrap().take().is_some();
        a || b
    }

    /// What hardware the models can use: what this build contains, and what the computer has.
    pub fn acceleration(&self) -> AccelerationDto {
        let hw = hwd::detect(&self.model_root());
        let has = |a: hwd::Accelerator| hw.accelerators.contains(&a);
        let in_use = self.embedder.lock().unwrap().as_ref().map(|(_, e)| e.accelerator());
        let selected = self.settings().embed_accel;
        let embedding = EmbedAccel::ALL
            .iter()
            .map(|&a| {
                let detected = match a {
                    EmbedAccel::Cpu => true,
                    EmbedAccel::CoreMl => has(hwd::Accelerator::CoreMl),
                    EmbedAccel::Cuda => has(hwd::Accelerator::Cuda),
                    EmbedAccel::DirectMl => has(hwd::Accelerator::DirectMl),
                };
                let note = match a {
                    EmbedAccel::Cpu => "Works everywhere. The default.".to_string(),
                    EmbedAccel::CoreMl => "Measured on an M1 with the current model: no faster than the processor, because the model is 8-bit. It may help with a larger model.".to_string(),
                    EmbedAccel::Cuda => "Needs an NVIDIA GPU and a CUDA build of KnowZIP. Not yet tested on real hardware.".to_string(),
                    EmbedAccel::DirectMl => "Needs Windows and a DirectML build of KnowZIP. Not yet tested on real hardware.".to_string(),
                };
                AccelOptionDto { id: serde_json::to_value(a).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default(), label: a.label().into(), built_in: a.is_built_in(), detected, selected: a == selected, in_use: Some(a) == in_use, note }
            })
            .collect();
        let name = |a: &hwd::Accelerator| format!("{a:?}");
        AccelerationDto {
            embedding,
            generation_built: knowzip_inference::generation_backends().into_iter().map(String::from).collect(),
            generation_detected: hw.accelerators.iter().filter(|a| matches!(a, hwd::Accelerator::Metal | hwd::Accelerator::Cuda | hwd::Accelerator::Vulkan)).map(name).collect(),
            in_process: knowzip_inference::can_generate_in_process(),
        }
    }

    pub fn resources(&self) -> ResourcesDto {
        let (embedding_loaded, generation_loaded) = self.loaded_models();
        let p = hwd::detect_power();
        ResourcesDto {
            embedding_loaded,
            generation_loaded,
            power_source: match p.source {
                hwd::PowerSource::Mains => "mains",
                hwd::PowerSource::Battery => "battery",
                hwd::PowerSource::Unknown => "unknown",
            }
            .into(),
            battery_percent: p.percent,
            low_power_mode: p.low_power_mode,
        }
    }

    /// Which models are in memory: `(embedding, generation)`.
    pub fn loaded_models(&self) -> (bool, bool) {
        (self.embedder.lock().unwrap().is_some(), self.native.lock().unwrap().is_some())
    }

    /// Check for idle models every half minute until the `Core` is dropped.
    pub fn spawn_idle_sweeper(core: &Arc<Core>) {
        let weak = Arc::downgrade(core);
        std::thread::Builder::new()
            .name("knowzip-idle-sweeper".into())
            .spawn(move || loop {
                std::thread::sleep(Duration::from_secs(30));
                match weak.upgrade() {
                    Some(c) => {
                        c.unload_idle(Instant::now());
                    }
                    None => break,
                }
            })
            .ok();
    }

    /// The performance mode to use for indexing now: the user's choice, or
    /// Efficient on battery power or in low power mode (when allowed).
    pub fn effective_performance(&self) -> (Performance, Option<String>) {
        let s = self.settings();
        if s.battery_aware && s.performance != Performance::Efficient {
            let p = hwd::detect_power();
            if p.conserve() {
                let why = if p.low_power_mode { "this computer is in low power mode" } else { "this computer is running on battery" };
                return (
                    Performance::Efficient,
                    Some(format!("Because {why}, indexing uses one processor core to save battery and keep the fan quiet. It takes longer; plug in for full speed.")),
                );
            }
        }
        (s.performance, None)
    }

    pub fn model_root(&self) -> PathBuf {
        self.settings().model_dir.unwrap_or_else(mm::default_root)
    }

    fn store(&self) -> mm::ModelStore {
        mm::ModelStore::new(self.model_root())
    }

    // ----------------------------------------------------------- archives

    pub fn open_archive(&self, path: &Path) -> CoreResult<ArchiveDto> {
        let limits = Limits::default();
        if knowzip_archive::journal_path(path).exists() {
            return Err("[needs-recovery] An update of this ZIP was interrupted earlier, so the file may be half-written. Choose Recover to put it right.".into());
        }
        let info = inspect(path, &limits).map_err(|e| format!("cannot open this ZIP: {e}"))?;
        let mut entries: Vec<EntryDto> =
            info.original_files().map(|e| EntryDto { path: e.name.clone(), size: e.size, compressed: e.compressed_size }).collect();
        entries.sort_by_key(|e| e.path.to_lowercase());

        let mut knowledge = KnowledgeDto {
            status: "none".into(),
            problems: vec![],
            documents: 0,
            chunks: 0,
            entities: 0,
            relations: 0,
            semantic: SemanticDto { in_archive: false, model: None, available: false, note: None },
            unsupported: vec![],
        };
        let (mut catalog, mut vectors, mut embed_id) = (None, None, None::<String>);
        match verify(path, Depth::Quick, &limits).map_err(err)? {
            Status::NoKnowledgeLayer => {}
            Status::Incompatible(why) => {
                knowledge.status = "incompatible".into();
                knowledge.problems = vec![why];
            }
            Status::Invalid(p) => {
                knowledge.status = "damaged".into();
                knowledge.problems = p;
            }
            Status::Valid(m) => {
                knowledge.status = "ready".into();
                knowledge.documents = m.document_count;
                knowledge.chunks = m.chunk_count;
                knowledge.entities = m.entity_count;
                knowledge.relations = m.relation_count;
                knowledge.unsupported = m.unsupported.iter().map(|u| UnsupportedDto { path: u.path.clone(), reason: u.reason.clone() }).collect();
                catalog = Some(Mutex::new(Catalog::open_from_archive(path, &limits).map_err(err)?));
                if let Some(e) = &m.embedding {
                    knowledge.semantic = SemanticDto { in_archive: true, model: Some(format!("{} ({}d)", e.model, e.dimensions)), available: false, note: None };
                    let (store, cat) = (self.store(), mm::Catalog::builtin());
                    match mm::embedding_for_revision(&store, &cat, &e.revision) {
                        Some(entry) => match self.ensure_embedder(self.settings().performance, &entry.id) {
                            Ok(emb) if e.is_compatible_with(&emb.info()) => {
                                let bytes = read_entry(path, VECTORS_PATH, &limits.with_max_entry_size(knowzip_knowledge::MAX_VECTOR_BYTES)).map_err(err)?;
                                vectors = Some(Arc::new(VectorStore::from_bytes(&bytes).map_err(err)?));
                                embed_id = Some(entry.id.clone());
                                knowledge.semantic.available = true;
                            }
                            Ok(_) => knowledge.semantic.note = Some("This archive's vectors do not match the installed embedding model, so search by meaning is off. Keyword search still works.".into()),
                            Err(why) => knowledge.semantic.note = Some(format!("Search by meaning is off: {why} Keyword search still works.")),
                        },
                        None => {
                            knowledge.semantic.note = Some(match mm::catalog_entry_for_revision(&cat, &e.revision) {
                                Some(m) => format!("This archive's search by meaning was built with {} ({}). Install it in Models to use it; keyword search still works.", m.name, m.quantization),
                                None => "This archive was indexed with an embedding model this version does not know, so search by meaning is off. Keyword search still works.".into(),
                            });
                        }
                    }
                }
            }
        }
        let dto = ArchiveDto {
            path: path.to_string_lossy().into_owned(),
            name: path.file_name().map_or_else(|| "archive.zip".into(), |n| n.to_string_lossy().into_owned()),
            size_bytes: fs::metadata(path).map(|m| m.len()).unwrap_or(0),
            file_count: info.file_count,
            uncompressed_bytes: info.total_size,
            entries,
            knowledge,
        };
        *self.session.lock().unwrap() = Some(Arc::new(Session { path: path.to_path_buf(), dto: dto.clone(), catalog, vectors, embed_id }));
        {
            let mut s = self.settings.lock().unwrap();
            s.note_recent(path);
            let _ = s.save(&self.dir);
        }
        Ok(dto)
    }

    fn session(&self) -> CoreResult<Arc<Session>> {
        self.session.lock().unwrap().clone().ok_or_else(|| "open a ZIP file first".to_string())
    }

    /// Extract the open ZIP (or just `only`) into a **new folder** inside `parent`, named after the
    /// ZIP and numbered if that name is taken, so nothing existing is ever touched or mixed with.
    pub fn extract(&self, parent: &Path, only: Option<&[String]>, on_progress: &mut dyn FnMut(usize, usize), cancel: &AtomicBool) -> CoreResult<ExtractDto> {
        let s = self.session()?;
        let stem = s.path.file_stem().map_or_else(|| "extracted".to_string(), |n| n.to_string_lossy().into_owned());
        let folder = unique_folder(parent, &stem).map_err(err)?;
        let opts = knowzip_archive::ExtractOptions::default();
        match knowzip_archive::extract_selected(&s.path, &folder, only, &opts, cancel, on_progress) {
            Ok(r) => Ok(ExtractDto { folder: folder.to_string_lossy().into_owned(), files: r.files, bytes: r.bytes, skipped_links: r.skipped_symlinks }),
            Err(e) => {
                // A failed or cancelled extraction leaves nothing half-done behind that we created.
                let _ = fs::remove_dir_all(&folder);
                Err(match e {
                    knowzip_archive::Error::Cancelled => "Extraction was cancelled; nothing was kept.".to_string(),
                    other => format!("Extraction stopped: {other}. Nothing was kept."),
                })
            }
        }
    }

    pub fn close_archive(&self) {
        *self.session.lock().unwrap() = None;
    }

    pub fn preview(&self, entry: &str) -> CoreResult<PreviewDto> {
        const MAX: usize = 200 * 1024;
        let s = self.session()?;
        let meta = s.dto.entries.iter().find(|e| e.path == entry).ok_or("that file is not in the archive")?;
        let (bytes, truncated) = read_entry_prefix(&s.path, entry, MAX).map_err(err)?;
        let stored = match &s.catalog {
            Some(c) => c.lock().unwrap().summary_for_path(entry).map_err(err)?,
            None => None,
        };
        let is_text = !bytes.contains(&0) && (std::str::from_utf8(&bytes).is_ok() || std::str::from_utf8(&bytes[..bytes.len().saturating_sub(3)]).is_ok());
        Ok(PreviewDto {
            path: entry.to_string(),
            size: meta.size,
            kind: if is_text { "text" } else { "binary" }.into(),
            text: if is_text { String::from_utf8_lossy(&bytes).into_owned() } else { String::new() },
            truncated,
            summary: stored.as_ref().map(|x| x.summary.clone()).filter(|x| !x.is_empty()),
            outline: stored.map(|x| x.outline).unwrap_or_default(),
        })
    }

    // ------------------------------------------------------------ search

    /// Run `f` with the open archive's catalog and (if usable) vector searcher.
    fn with_search<T>(&self, f: impl FnOnce(&Catalog, Option<&VectorSearcher<'_>>) -> CoreResult<T>) -> CoreResult<T> {
        let s = self.session()?;
        let cat = s.catalog.as_ref().ok_or("this ZIP has no search index yet; build one first")?.lock().unwrap();
        // The model that made this archive's vectors, reloaded if it was freed while idle.
        let emb = match (&s.vectors, &s.embed_id) {
            (Some(_), Some(id)) => self.ensure_embedder_cached(id).ok(),
            _ => None,
        };
        match (&s.vectors, emb) {
            (Some(store), Some(emb)) => {
                self.touch();
                let searcher = VectorSearcher::with_store(store.clone(), &*emb);
                f(&cat, Some(&searcher))
            }
            _ => f(&cat, None),
        }
    }

    pub fn search(&self, query: &str, mode: &str, limit: usize) -> CoreResult<Vec<HitDto>> {
        let limit = limit.clamp(1, 50);
        self.with_search(|cat, vec| {
            let hits = match (mode, vec) {
                ("keyword", _) => fts_search(cat, query, limit).map_err(err)?,
                ("meaning", Some(v)) => v.search(cat, query, limit).map_err(err)?,
                ("meaning", None) => return Err("search by meaning is not available for this archive".into()),
                _ => hybrid_search_weighted(cat, vec, query, limit, route(query).weights).map_err(err)?,
            };
            Ok(hits.iter().map(hit_dto).collect())
        })
    }

    // --------------------------------------------------------------- Q&A

    /// The embedding model `id`, from memory if it is loaded (in whatever mode), else loaded now.
    fn ensure_embedder_cached(&self, id: &str) -> Result<Arc<E5Embedder>, String> {
        if let Some(((_, _, loaded), e)) = self.embedder.lock().unwrap().clone() {
            if loaded == id {
                self.touch();
                return Ok(e);
            }
        }
        self.ensure_embedder(self.settings().performance, id)
    }

    /// The embedding model `id` loaded for exactly `mode` and the chosen hardware (reloaded if it differs).
    fn ensure_embedder(&self, mode: Performance, id: &str) -> Result<Arc<E5Embedder>, String> {
        let accel = self.settings().embed_accel;
        let key = (mode, accel, id.to_string());
        if let Some((k, e)) = self.embedder.lock().unwrap().clone() {
            if k == key {
                self.touch();
                return Ok(e);
            }
        }
        let store = self.store();
        let catalog = mm::Catalog::builtin();
        let entry = catalog.get(id).ok_or_else(|| format!("unknown embedding model {id}"))?;
        if !matches!(store.status(entry), mm::Status::Installed | mm::Status::Present) {
            return Err(format!("the embedding model {} is not installed (open Models and install it).", entry.name));
        }
        let opts = knowzip_inference::E5Options { accel, coreml_cache: Some(self.dir.join("coreml-cache")), ..Settings::embed_options(mode) };
        let e = Arc::new(E5Embedder::load_with(&store.model_dir(id), opts).map_err(err)?);
        *self.embedder.lock().unwrap() = Some((key, e.clone()));
        self.touch();
        Ok(e)
    }

    /// The embedding model for new indexes: the one chosen in Models, else the recommended one, else any installed.
    fn preferred_embedding_id(&self) -> Result<String, String> {
        let (store, catalog) = (self.store(), mm::Catalog::builtin());
        mm::preferred_embedding(&store, &catalog).map(|m| m.id.clone()).ok_or_else(|| "the embedding model is not installed (open Models and install \"multilingual-e5-small\").".to_string())
    }

    /// Pick a generation backend according to the settings.
    fn generator(&self, on_status: &mut dyn FnMut(&str)) -> CoreResult<Option<(Arc<dyn Generator>, String)>> {
        let s = self.settings();
        if s.backend != Backend::Ollama {
            if let Some(g) = self.native_generator(&s, on_status)? {
                let id = g.model_id();
                return Ok(Some((g, id)));
            }
            if s.backend == Backend::Native {
                return Err(if cfg!(feature = "llama") {
                    "no model is selected: open Models and choose one to use.".to_string()
                } else {
                    "this build of KnowZIP cannot run models itself; choose the Ollama backend in Settings.".to_string()
                });
            }
        }
        let http = HttpGenerator::ollama(&s.ollama_model).with_base_url(&s.ollama_endpoint);
        if http.is_available() {
            let id = http.model_id();
            return Ok(Some((Arc::new(http), id)));
        }
        Ok(None)
    }

    #[cfg(feature = "llama")]
    fn native_generator(&self, s: &Settings, on_status: &mut dyn FnMut(&str)) -> CoreResult<Option<Arc<dyn Generator>>> {
        let store = self.store();
        let catalog = mm::Catalog::builtin();
        let Some(path) = store.active(mm::Kind::Generation).and_then(|id| store.primary_file(&catalog, &id)) else { return Ok(None) };
        let mut cache = self.native.lock().unwrap();
        if let Some((p, g)) = cache.as_ref() {
            if *p == path {
                self.touch();
                return Ok(Some(g.clone()));
            }
        }
        on_status("Loading the model. The very first time on a Mac this can take about 20 seconds while the graphics processor is prepared.");
        let opts = knowzip_inference::LlamaOptions {
            threads: s.threads(),
            gpu_layers: if s.gpu == Gpu::CpuOnly { 0 } else { knowzip_inference::LlamaOptions::default().gpu_layers },
            ..Default::default()
        };
        let g: Arc<dyn Generator> = Arc::new(knowzip_inference::LlamaGenerator::load(&path, opts).map_err(err)?);
        *cache = Some((path, g.clone()));
        self.touch();
        Ok(Some(g))
    }

    #[cfg(not(feature = "llama"))]
    fn native_generator(&self, _s: &Settings, _on_status: &mut dyn FnMut(&str)) -> CoreResult<Option<Arc<dyn Generator>>> {
        let _ = (&self.native, Gpu::Auto);
        Ok(None)
    }

    pub fn ask(&self, question: &str, previous: Option<String>, on_status: &mut dyn FnMut(&str), on_token: &mut dyn FnMut(&str) -> bool) -> CoreResult<AnswerDto> {
        let q = question.trim();
        if q.is_empty() {
            return Err("type a question first".into());
        }
        let _job = self.job();
        let s = self.settings();
        on_status("Looking through the files…");
        let gen = self.generator(on_status)?;
        let opts = AskOptions {
            max_tokens: s.max_answer_tokens,
            context_tokens: s.context_tokens,
            max_sources: Some(s.max_sources),
            retrieval_hint: previous,
            ..Default::default()
        };
        let mut first = true;
        let ans = self.with_search(|cat, vec| {
            ask_question(cat, vec, gen.as_ref().map(|(g, _)| g.as_ref()), q, &opts, &mut |t| {
                if std::mem::take(&mut first) {
                    on_status("Writing the answer…");
                }
                on_token(t)
            })
            .map_err(err)
        })?;

        let mut citations: Vec<CitationDto> = vec![];
        if let Some(v) = &ans.validation {
            for c in v.sentences.iter().flat_map(|s| s.citations.iter()) {
                let support = match c.support {
                    Support::Supported => "verified",
                    Support::Unsupported => "unsupported",
                    Support::UnknownSource => "unknown",
                };
                if citations.iter().any(|x| x.n == c.source && x.support == support && x.passage == c.passage) {
                    continue;
                }
                citations.push(CitationDto {
                    n: c.source,
                    path: c.path.clone(),
                    location: c.location.as_ref().map(|l| l.to_string()),
                    support: support.into(),
                    matched_by_verification: c.auto,
                    passage: c.passage.clone(),
                });
            }
        }
        Ok(AnswerDto {
            question: q.to_string(),
            text: ans.text.clone(),
            abstained: ans.abstained,
            used_model: ans.used_llm,
            model: ans.model.clone(),
            query_type: format!("{:?}", ans.plan.kind),
            evidence: EvidenceDto {
                level: level_key(ans.evidence.level).into(),
                label: ans.evidence.level.label().into(),
                reasons: ans.evidence.reasons.clone(),
                relevance: ans.evidence.relevance,
                coverage: ans.evidence.coverage,
                citation_validity: ans.evidence.citation_validity,
                conflicts: ans.evidence.conflicts.clone(),
                ambiguous: ans.evidence.ambiguous,
            },
            citations,
            sources: ans.sources.iter().map(|s| SourceDto { n: s.n, path: s.path.clone(), location: s.location.to_string(), text: knowzip_retrieval::excerpt(&s.text, q, 700) }).collect(),
            retrieve_ms: ans.timings.retrieve_ms,
            first_token_ms: ans.timings.first_token_ms,
            generate_ms: ans.timings.generate_ms,
        })
    }

    // ---------------------------------------------------------- indexing

    /// The embedder for a build, in the effective (battery-aware) performance mode.
    fn build_embedder(&self, embed: bool) -> CoreResult<Option<Arc<E5Embedder>>> {
        if !embed {
            return Ok(None);
        }
        let (mode, _) = self.effective_performance();
        let id = self.preferred_embedding_id()?;
        self.ensure_embedder(mode, &id).map(Some)
    }

    fn build_options(&self) -> CoreResult<BuildOptions> {
        let st = self.settings();
        // A limit saved on a bigger computer (or edited by hand) must not block every build here:
        // use the most this computer can handle. A value typed into Settings is validated when it is saved.
        let (total, _) = hwd::memory();
        let safe = knowzip_indexer::largest_safe_file_limit(total);
        let requested = st.max_file_mb.map(|m| m.saturating_mul(1_000_000).min(safe));
        let mut o = BuildOptions::for_machine(requested).map_err(err)?;
        o.embed_per_sec = st.embed_per_sec.unwrap_or(knowzip_indexer::DEFAULT_EMBED_PER_SEC);
        Ok(o)
    }

    /// The choices for "largest file to make searchable" on this computer.
    pub fn file_limit_info(&self) -> FileLimitDto {
        let (total, _) = hwd::memory();
        let mb = |b: u64| b / 1_000_000;
        let safe = knowzip_indexer::largest_safe_file_limit(total);
        let mut choices: Vec<u64> = [100u64, 256, 512, 1000, 2000, 4000].into_iter().filter(|c| c * 1_000_000 <= safe).collect();
        if mb(safe) >= 100 && !choices.contains(&mb(safe)) && mb(safe) < 4000 {
            choices.push(mb(safe));
        }
        FileLimitDto { automatic_mb: mb(knowzip_indexer::default_file_limit(total)), safe_max_mb: mb(safe), total_ram_text: knowzip_indexer::human_bytes(total), choices_mb: choices }
    }

    /// Remember how fast embedding really ran, so the next estimate is better.
    fn learn_rate(&self, t: &RateTracker) {
        let Some(rate) = t.rate() else { return };
        let mut s = self.settings.lock().unwrap();
        let blended = s.embed_per_sec.map_or(rate, |old| 0.5 * old + 0.5 * rate);
        s.embed_per_sec = Some(blended);
        let _ = s.clone().sanitized().save(&self.dir);
    }

    fn progress_dto(p: &Progress) -> ProgressDto {
        ProgressDto {
            stage: match p.stage {
                Stage::Discovery => "discovery",
                Stage::Indexing => "indexing",
                Stage::Embedding => "embedding",
                Stage::Packaging => "packaging",
                Stage::Verifying => "verifying",
            }
            .into(),
            done: p.done,
            total: p.total,
            current: p.current.clone(),
        }
    }

    /// Run a build with progress reporting, speed learning and the models protected from unloading.
    fn run_build<T>(
        &self,
        on_progress: &mut dyn FnMut(ProgressDto),
        f: impl FnOnce(&mut dyn FnMut(Progress)) -> Result<T, knowzip_indexer::Error>,
    ) -> CoreResult<T> {
        let mut tracker = RateTracker::default();
        let out = f(&mut |p| {
            tracker.see(&p);
            on_progress(Self::progress_dto(&p));
        })
        .map_err(err);
        if out.is_ok() {
            self.learn_rate(&tracker);
        }
        out
    }

    /// Size, time and disk-space estimate for building from `sources` (a folder, files, or one ZIP).
    pub fn estimate(&self, sources: &[PathBuf], embed: bool, in_place: bool, out: Option<&Path>) -> CoreResult<EstimateDto> {
        use knowzip_indexer as ix;
        if sources.is_empty() {
            return Err("choose at least one file or folder".into());
        }
        let is_zip = sources.len() == 1 && sources[0].is_file() && sources[0].extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"));
        let files = if is_zip { ix::scan_zip(&sources[0]).map_err(err)? } else { ix::scan_paths(sources).map_err(err)? };
        if files.is_empty() {
            return Err("there are no files to include".into());
        }
        let (_, power_note) = self.effective_performance();
        let s = self.settings();
        let mut rate = s.embed_per_sec.unwrap_or(ix::DEFAULT_EMBED_PER_SEC);
        if power_note.is_some() {
            rate *= 0.8; // one core instead of the chosen mode
        }
        let mode = if in_place { ix::WriteMode::InPlace } else { ix::WriteMode::NewFile };
        let limit = self.build_options()?.max_index_file_size;
        let est = ix::estimate(&files, &ix::EstimateInputs { mode, embeddings: embed, embed_per_sec: rate, raw_copy: is_zip, max_file_bytes: limit, total_ram: hwd::memory().0, ..Default::default() });
        let target = out.map(Path::to_path_buf).unwrap_or_else(|| sources[0].clone());
        let free = ix::free_space(&target);
        let mut notes = Vec::new();
        notes.extend(power_note);
        if let (Some(f), true) = (free, free.is_some_and(|f| f < est.required_bytes)) {
            notes.push(format!("Not enough free space: about {} is needed and {} is available where the result will be saved.", ix::human_bytes(est.required_bytes), ix::human_bytes(f)));
        }
        if let Some(mb) = s.max_file_mb {
            let (total, _) = hwd::memory();
            let safe = knowzip_indexer::largest_safe_file_limit(total);
            if mb.saturating_mul(1_000_000) > safe {
                notes.push(format!("Your saved limit of {} is more than this computer can handle, so {} is used. You can change it in Settings.", ix::human_bytes(mb.saturating_mul(1_000_000)), ix::human_bytes(safe)));
            }
        }
        for t in est.too_large.iter().take(5) {
            notes.push(format!("{} is {}, over the {} limit, so it will be added to the ZIP but cannot be searched. You can raise the limit in Settings (it needs about {} of memory).", t.name, ix::human_bytes(t.size), ix::human_bytes(est.limit_bytes), ix::human_bytes(t.memory_needed)));
        }
        if est.too_large.len() > 5 {
            notes.push(format!("{} more files are over the limit.", est.too_large.len() - 5));
        }
        notes.extend(est.warnings.iter().cloned());
        if embed && est.passages.high > 20_000 {
            notes.push("Search by meaning takes much longer than keyword search on a collection this large. You can turn it off and still search by keyword.".into());
        }
        let range = |r: ix::Range| format!("{} to {}", ix::human_bytes(r.low), ix::human_bytes(r.high));
        Ok(EstimateDto {
            files: est.files,
            searchable_files: est.searchable_files,
            source_text: ix::human_bytes(est.source_bytes),
            index_text: range(est.index_bytes),
            output_text: range(est.output_bytes),
            time_text: ix::human_duration(est.seconds_total),
            time_keyword_text: ix::human_duration(est.seconds_index),
            required_text: ix::human_bytes(est.required_bytes),
            free_text: free.map(ix::human_bytes),
            enough_space: free.is_none_or(|f| f >= est.required_bytes),
            in_place,
            notes,
        })
    }

    /// Add a knowledge layer to an existing ZIP. The original file is never
    /// touched: a new archive is written to `out`.
    pub fn index_archive(&self, src: &Path, out: &Path, embed: bool, on_progress: &mut dyn FnMut(ProgressDto), cancel: &AtomicBool) -> CoreResult<ArchiveDto> {
        if out == src {
            return Err("KnowZIP never overwrites your original ZIP by accident: choose a different file name, or use \"update this ZIP itself\" if you mean to change it".into());
        }
        let _job = self.job();
        let emb = self.build_embedder(embed)?;
        let e = emb.as_ref().map(|e| e.as_ref() as &dyn Embedder);
        let opts = self.build_options()?;
        self.run_build(on_progress, |p| index_existing_zip(src, out, &opts, &Registry::default(), e, cancel, p))?;
        self.open_archive(out)
    }

    /// Add the index to the ZIP itself (opt-in; it changes the file, journaled and undone on failure).
    pub fn index_archive_in_place(&self, src: &Path, embed: bool, on_progress: &mut dyn FnMut(ProgressDto), cancel: &AtomicBool) -> CoreResult<ArchiveDto> {
        let _job = self.job();
        self.close_archive();
        let emb = self.build_embedder(embed)?;
        let e = emb.as_ref().map(|e| e.as_ref() as &dyn Embedder);
        let opts = self.build_options()?;
        self.run_build(on_progress, |p| knowzip_indexer::index_in_place(src, &opts, &Registry::default(), e, cancel, p))?;
        self.open_archive(src)
    }

    /// Finish or undo an in-place update that was interrupted.
    pub fn recover_archive(&self, path: &Path) -> CoreResult<String> {
        use knowzip_archive::Recovery::*;
        Ok(match knowzip_indexer::recover_in_place(path).map_err(err)? {
            NothingToDo => "There was nothing to recover.",
            AlreadyOriginal => "The file had not been changed. It is fine.",
            Completed => "The update had finished and checks out. The file is fine.",
            RolledBack => "The interrupted update was undone. The file is exactly as it was before.",
        }
        .into())
    }

    /// A sensible place and name for the result, so one click is enough: next to the originals (or in
    /// Documents when that folder cannot be written to), named after what was chosen, and never the
    /// name of an existing file. `existing_zip` is for adding an index to a ZIP (`name.knowzip.zip`).
    pub fn suggest_target(&self, sources: &[PathBuf], existing_zip: bool) -> CoreResult<String> {
        let first = sources.first().ok_or("choose at least one file or folder")?;
        let parent_of = |p: &PathBuf| p.parent().map(Path::to_path_buf).filter(|d| !d.as_os_str().is_empty());
        let (dir, stem) = if existing_zip {
            (parent_of(first), format!("{}.knowzip", first.file_stem().map_or_else(|| "archive".into(), |n| n.to_string_lossy().into_owned())))
        } else if sources.len() == 1 {
            (parent_of(first), first.file_stem().map_or_else(|| "KnowZIP".into(), |n| n.to_string_lossy().into_owned()))
        } else {
            let parents: Vec<PathBuf> = sources.iter().filter_map(parent_of).collect();
            (knowzip_indexer::common_ancestor(&parents), "KnowZIP".to_string())
        };
        let writable = |d: &Path| {
            let probe = d.join(format!(".knowzip-probe-{}", std::process::id()));
            let ok = fs::write(&probe, b"").is_ok();
            let _ = fs::remove_file(&probe);
            ok
        };
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let dir = dir
            .filter(|d| writable(d))
            .or_else(|| home.as_ref().map(|h| h.join("Documents")).filter(|d| d.is_dir() && writable(d)))
            .or(home)
            .ok_or("could not find a folder to save in")?;
        let clean: String = stem.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '\0') { '_' } else { c }).collect();
        for n in 1..10_000 {
            let name = if n == 1 { format!("{clean}.zip") } else { format!("{clean} ({n}).zip") };
            let p = dir.join(name);
            if !p.exists() && !p.with_extension("zip.tmp").exists() {
                return Ok(p.to_string_lossy().into_owned());
            }
        }
        Err("could not find a free file name".into())
    }

    /// What a new ZIP made from these files and folders would contain (nothing is written).
    pub fn plan_selection(&self, sources: &[PathBuf], out: Option<&Path>) -> CoreResult<SelectionPlanDto> {
        let plan = knowzip_indexer::plan_selection(sources, out).map_err(err)?;
        let mut groups: std::collections::BTreeMap<String, usize> = Default::default();
        for f in &plan.files {
            let top = f.rel.split('/').next().unwrap_or(&f.rel);
            let key = if f.rel.contains('/') { format!("{top}/") } else { top.to_string() };
            *groups.entry(key).or_default() += 1;
        }
        const SHOW: usize = 300;
        Ok(SelectionPlanDto {
            total_files: plan.files.len(),
            total_size: knowzip_indexer::human_bytes(plan.total_bytes),
            top_level: groups.into_iter().map(|(name, files)| TopLevelDto { name, files }).collect(),
            files: plan.files.iter().take(SHOW).map(|f| PlannedFileDto { path: f.rel.clone(), size: knowzip_indexer::human_bytes(f.size) }).collect(),
            files_hidden: plan.files.len().saturating_sub(SHOW),
            skipped: plan.skipped.iter().take(100).map(|s| UnsupportedDto { path: s.path.to_string_lossy().into_owned(), reason: s.reason.clone() }).collect(),
            skipped_total: plan.skipped.len(),
            renamed: plan.renamed.iter().map(|(from, to)| RenamedDto { from: from.clone(), to: to.clone() }).collect(),
            duplicates_ignored: plan.duplicates_ignored,
        })
    }

    pub fn create_archive(&self, sources: &[PathBuf], out: &Path, embed: bool, on_progress: &mut dyn FnMut(ProgressDto), cancel: &AtomicBool) -> CoreResult<ArchiveDto> {
        let _job = self.job();
        let emb = self.build_embedder(embed)?;
        let e = emb.as_ref().map(|e| e.as_ref() as &dyn Embedder);
        let opts = self.build_options()?;
        self.run_build(on_progress, |p| build_from_selection(sources, out, &opts, &Registry::default(), e, cancel, p))?;
        self.open_archive(out)
    }

    // ------------------------------------------------------------ models

    pub fn models(&self) -> ModelsDto {
        let root = self.model_root();
        let store = mm::ModelStore::new(&root);
        let catalog = mm::Catalog::builtin();
        let hw = hwd::detect(&root);
        let ctx = self.settings().context_tokens.max(2048) as u64 * 2;
        let rec = mm::recommend(&catalog, &hw, ctx.max(4096));
        let preferred_embedding = mm::preferred_embedding(&store, &catalog).map(|m| m.id.clone()).or_else(|| Some(mm::RECOMMENDED_EMBEDDING.to_string()));
        let mut rows: Vec<ModelRowDto> = catalog
            .models
            .iter()
            .map(|m| {
                let (status, detail) = match store.status(m) {
                    mm::Status::NotInstalled => ("not_installed", None),
                    mm::Status::Partial { bytes } => ("partial", Some(format!("{bytes} bytes downloaded so far"))),
                    mm::Status::Present => ("present", Some("files are there but have not been verified yet".to_string())),
                    mm::Status::Installed => ("installed", None),
                    mm::Status::Corrupt(p) => ("corrupt", Some(p.join("; "))),
                };
                let a = rec.ranked.iter().find(|a| a.id == m.id);
                ModelRowDto {
                    preferred: m.kind == mm::Kind::Embedding && preferred_embedding.as_deref() == Some(m.id.as_str()),
                    id: m.id.clone(),
                    kind: format!("{:?}", m.kind).to_lowercase(),
                    name: m.name.clone(),
                    publisher: m.publisher.clone(),
                    license: m.license.clone(),
                    quantization: m.quantization.clone(),
                    tier: format!("{:?}", m.tier).to_lowercase(),
                    runtime: m.runtime.clone(),
                    notes: m.notes.clone(),
                    download_bytes: m.download_bytes(),
                    status: status.into(),
                    status_detail: detail,
                    active: store.active(m.kind).as_deref() == Some(m.id.as_str()),
                    recommended: rec.pick.as_deref() == Some(m.id.as_str()),
                    fit: a.map(|a| match a.verdict {
                        mm::Verdict::Comfortable => "comfortable",
                        mm::Verdict::Fits => "fits",
                        mm::Verdict::Tight => "tight",
                        mm::Verdict::TooLarge => "too_large",
                    }
                    .to_string()),
                    memory_bytes: a.map(|a| a.required_bytes),
                    fit_notes: a.map(|a| a.notes.clone()).unwrap_or_default(),
                }
            })
            .collect();
        for c in store.custom_models() {
            rows.push(ModelRowDto {
                preferred: false,
                id: c.id.clone(),
                kind: "generation".into(),
                name: c.display_name.clone(),
                publisher: "imported by you".into(),
                license: c.license.clone(),
                quantization: "custom".into(),
                tier: "optional".into(),
                runtime: "llama.cpp (GGUF)".into(),
                notes: "Not verified against any publisher. Check its license yourself.".into(),
                download_bytes: c.size_bytes,
                status: "imported".into(),
                status_detail: None,
                active: store.active(mm::Kind::Generation).as_deref() == Some(c.id.as_str()),
                recommended: false,
                fit: None,
                memory_bytes: None,
                fit_notes: vec![],
            });
        }
        let accel = hw.accelerators.iter().map(|a| format!("{a:?}")).collect();
        ModelsDto {
            folder: root.to_string_lossy().into_owned(),
            hardware: HardwareDto {
                summary: format!("{} {} ({}), {} cores, {:.1} GiB RAM", hw.os, hw.os_version, hw.arch, hw.physical_cores, hwd::gib(hw.total_ram_bytes)),
                os: hw.os.clone(),
                arch: hw.arch.clone(),
                cpu: hw.cpu_brand.clone(),
                cores: hw.physical_cores,
                ram_bytes: hw.total_ram_bytes,
                free_ram_bytes: hw.available_ram_bytes,
                free_disk_bytes: hw.free_disk_bytes,
                accelerators: accel,
                model_budget_bytes: rec.budget.bytes,
                budget_explanation: rec.budget.explanation.clone(),
            },
            recommended: rec.pick.clone(),
            models: rows,
            native_backend: cfg!(feature = "llama"),
        }
    }

    pub fn download_plan(&self, ids: &[String]) -> CoreResult<PlanDto> {
        let catalog = mm::Catalog::builtin();
        let entries = ids.iter().map(|i| catalog.get(i).cloned().ok_or_else(|| format!("unknown model {i}"))).collect::<Result<Vec<_>, _>>()?;
        let root = self.model_root();
        let plan = mm::DownloadPlan::new(&mm::ModelStore::new(&root), entries.clone());
        Ok(PlanDto {
            items: entries
                .iter()
                .map(|m| PlanItemDto { id: m.id.clone(), name: format!("{} ({})", m.name, m.quantization), bytes: m.download_bytes(), license: m.license.clone(), source: format!("huggingface.co/{}", m.source.repo) })
                .collect(),
            bytes_to_download: plan.bytes_to_download,
            free_bytes: hwd::free_disk_for(&root),
        })
    }

    /// Download after the user confirmed `confirmed_bytes` (the total the UI showed).
    pub fn download(&self, ids: &[String], confirmed_bytes: u64, on_progress: &mut dyn FnMut(DownloadProgressDto), cancel: &AtomicBool) -> CoreResult<()> {
        let catalog = mm::Catalog::builtin();
        let entries = ids.iter().map(|i| catalog.get(i).cloned().ok_or_else(|| format!("unknown model {i}"))).collect::<Result<Vec<_>, _>>()?;
        let store = self.store();
        let approved = mm::DownloadPlan::new(&store, entries).approve(confirmed_bytes).map_err(err)?;
        mm::download(&store, &approved, &mut |p| on_progress(DownloadProgressDto { model: p.model.clone(), file: p.file.clone(), overall_done: p.overall_done, overall_total: p.overall_total }), cancel).map_err(err)?;
        *self.embedder.lock().unwrap() = None; // pick up newly installed files
        Ok(())
    }

    pub fn verify_model(&self, id: &str) -> CoreResult<Vec<String>> {
        let catalog = mm::Catalog::builtin();
        let m = catalog.get(id).ok_or("unknown model")?;
        self.store().verify(m).map_err(err)
    }

    pub fn use_model(&self, id: &str) -> CoreResult<()> {
        self.store().set_active(&mm::Catalog::builtin(), id).map_err(err)
    }

    pub fn remove_model(&self, id: &str) -> CoreResult<u64> {
        let freed = self.store().remove(id).map_err(err)?;
        *self.embedder.lock().unwrap() = None;
        *self.native.lock().unwrap() = None;
        Ok(freed)
    }

    pub fn import_gguf(&self, file: &Path, name: &str) -> CoreResult<String> {
        Ok(self.store().import_gguf(file, name).map_err(err)?.id)
    }

    // ------------------------------------------------------------- cache

    pub fn cache_info(&self) -> CacheDto {
        let (mut bytes, mut files) = (0, 0);
        for entry in fs::read_dir(self.model_root()).into_iter().flatten().flatten() {
            for f in fs::read_dir(entry.path()).into_iter().flatten().flatten() {
                if f.file_name().to_string_lossy().ends_with(".part") {
                    bytes += f.metadata().map(|m| m.len()).unwrap_or(0);
                    files += 1;
                }
            }
        }
        CacheDto { partial_download_bytes: bytes, partial_files: files, recent_archives: self.settings().recent.len() }
    }

    /// Remove unfinished downloads and the recent-archives list.
    pub fn clear_cache(&self) -> CoreResult<CacheDto> {
        for entry in fs::read_dir(self.model_root()).into_iter().flatten().flatten() {
            for f in fs::read_dir(entry.path()).into_iter().flatten().flatten() {
                if f.file_name().to_string_lossy().ends_with(".part") {
                    let _ = fs::remove_file(f.path());
                }
            }
        }
        let mut s = self.settings();
        s.recent.clear();
        self.update_settings(s)?;
        Ok(self.cache_info())
    }

    /// The manifest of the open archive, for diagnostics.
    pub fn manifest(&self) -> CoreResult<Manifest> {
        let s = self.session()?;
        let bytes = read_entry(&s.path, MANIFEST_PATH, &Limits::default().with_max_entry_size(knowzip_knowledge::MAX_MANIFEST_BYTES)).map_err(err)?;
        Manifest::from_slice(&bytes).map_err(err)
    }
}
