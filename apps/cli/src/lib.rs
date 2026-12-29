//! The `knowzip` command line. Also linked into the desktop app, which behaves as
//! this command when started through a link named `knowzip`.

#![forbid(unsafe_code)]

/// `println!` and `print!` that treat a closed pipe (`knowzip ... | head`) as a
/// normal early exit instead of a panic. Defined first so every use below picks it up.
macro_rules! println {
    ($($t:tt)*) => {{
        use std::io::Write;
        if let Err(e) = writeln!(std::io::stdout().lock(), $($t)*) {
            output_failed(&e);
        }
    }};
}
fn output_failed(e: &std::io::Error) -> ! {
    if e.kind() == std::io::ErrorKind::BrokenPipe {
        std::process::exit(0);
    }
    eprintln!("error: cannot write output: {e}");
    std::process::exit(1);
}

use std::{
    path::PathBuf,
    process::ExitCode,
    sync::atomic::AtomicBool,
};

use clap::{Parser, Subcommand, ValueEnum};
use knowzip_archive::{inspect, Limits};
use knowzip_extractor::Registry;
use knowzip_indexer::{index_existing_zip, BuildOptions, BuildStats, Stage};
use knowzip_answer::{ask, AskOptions, Level, Support};
use knowzip_inference::{E5Embedder, E5Options, EmbedAccel, HttpGenerator};
use knowzip_knowledge::{Catalog, Embedder};
use knowzip_retrieval::{hybrid_search, VectorSearcher};
use knowzip_model_manager as mm;
use knowzip_verifier::{verify, Depth, Status};

#[derive(Parser)]
#[command(name = "knowzip", about = "ZIP archives with an embedded knowledge layer")]
struct Cli {
    /// Embedding model directory (model.onnx, tokenizer.json, config.json)
    #[arg(long, global = true, env = "KNOWZIP_MODEL_DIR")]
    model_dir: Option<PathBuf>,
    /// Hardware for the embedding model: cpu (default), coreml, cuda or directml. Falls back to cpu when unavailable
    #[arg(long, global = true, value_enum, env = "KNOWZIP_EMBED_ACCEL", default_value_t = AccelArg::Cpu)]
    embed_accel: AccelArg,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum AccelArg {
    Cpu,
    Coreml,
    Cuda,
    Directml,
}

impl From<AccelArg> for EmbedAccel {
    fn from(a: AccelArg) -> Self {
        match a {
            AccelArg::Cpu => EmbedAccel::Cpu,
            AccelArg::Coreml => EmbedAccel::CoreMl,
            AccelArg::Cuda => EmbedAccel::Cuda,
            AccelArg::Directml => EmbedAccel::DirectMl,
        }
    }
}

/// Where the embedding model lives: `--model-dir` if given, else the installed model that made the
/// archive's vectors (`revision`), else the preferred installed one, else the 8-bit default location.
fn model_dir(opt: &Option<PathBuf>, revision: Option<&str>) -> PathBuf {
    if let Some(d) = opt {
        return d.clone();
    }
    let (store, catalog) = (mm::ModelStore::new(mm::default_root()), mm::Catalog::builtin());
    let entry = revision
        .and_then(|r| mm::embedding_for_revision(&store, &catalog, r))
        .or_else(|| if revision.is_none() { mm::preferred_embedding(&store, &catalog) } else { None });
    match entry {
        Some(m) => store.model_dir(&m.id),
        None => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache/knowzip/models/multilingual-e5-small-int8"),
    }
}

fn load_embedder(opt: &Option<PathBuf>, accel: EmbedAccel, revision: Option<&str>) -> Result<E5Embedder, Box<dyn std::error::Error>> {
    let dir = model_dir(opt, revision);
    eprintln!("Loading embedding model from {}", dir.display());
    let emb = E5Embedder::load_with(&dir, E5Options { accel, ..Default::default() })?;
    if emb.accelerator() != accel {
        eprintln!("note: {} is not available here; using the {}", accel.label(), emb.accelerator().label().to_lowercase());
    }
    Ok(emb)
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Backend {
    /// Native llama.cpp if a model is selected, otherwise Ollama
    Auto,
    Native,
    Ollama,
}

/// Load the native llama.cpp backend for `--gguf` or the active model.
#[cfg(feature = "llama")]
fn load_native(gguf: &Option<PathBuf>) -> Result<Option<Box<dyn knowzip_knowledge::Generator>>, Box<dyn std::error::Error>> {
    let path = match gguf {
        Some(p) => Some(p.clone()),
        None => {
            let store = mm::ModelStore::new(mm::default_root());
            let catalog = mm::Catalog::builtin();
            store.active(mm::Kind::Generation).and_then(|id| store.primary_file(&catalog, &id))
        }
    };
    let Some(path) = path else { return Ok(None) };
    eprintln!("Loading {} (the first run on a Mac compiles GPU shaders, which can take about 20 seconds)", path.display());
    Ok(Some(Box::new(knowzip_inference::LlamaGenerator::load(&path, knowzip_inference::LlamaOptions::default())?)))
}

#[cfg(not(feature = "llama"))]
fn load_native(_gguf: &Option<PathBuf>) -> Result<Option<Box<dyn knowzip_knowledge::Generator>>, Box<dyn std::error::Error>> {
    Ok(None)
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Mode {
    Hybrid,
    Keyword,
    Vector,
}

#[derive(Subcommand)]
enum ModelsCmd {
    /// List catalogue models with install status and how well they fit this machine
    List,
    /// Recommend a generation model for this machine
    Recommend {
        /// Context length used for the memory estimate
        #[arg(long, default_value_t = 4096)]
        context: u64,
    },
    /// Download models (shows the total size and asks before downloading)
    Download {
        ids: Vec<String>,
        /// Skip the confirmation prompt (the size is still printed)
        #[arg(long)]
        yes: bool,
    },
    /// Re-check installed models against their published checksums
    Verify { ids: Vec<String> },
    /// Make an installed model the active one
    Use { id: String },
    /// Delete a model from disk
    Remove { id: String },
    /// Import a local GGUF model
    Import { file: PathBuf, name: String },
    /// Copy installed models into a folder for offline installation elsewhere
    ExportBundle { dir: PathBuf, ids: Vec<String> },
    /// Install models from an offline bundle folder
    ImportBundle { dir: PathBuf },
}

/// The size limit shared by `build`, `index` and `estimate`.
#[derive(clap::Args)]
struct LimitArgs {
    /// Largest single file to make searchable, e.g. 512MB or 2GB. Bigger files are still
    /// stored in the ZIP. The default depends on this computer's memory; a value this
    /// computer cannot safely handle is refused with an explanation.
    #[arg(long, value_name = "SIZE")]
    max_file_size: Option<String>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show detected hardware and available accelerators
    Hardware,
    /// Manage local AI models
    Models {
        /// Model storage folder (default: ~/.cache/knowzip/models or $KNOWZIP_MODELS)
        #[arg(long, global = true)]
        dir: Option<PathBuf>,
        #[command(subcommand)]
        cmd: ModelsCmd,
    },
    /// Build a knowledge-enabled ZIP from folders and/or files: `build SRC... -o OUT`
    /// (`build FOLDER OUT.zip` also works)
    Build {
        /// Folders and files to include (several allowed)
        #[arg(required = true)]
        src: Vec<PathBuf>,
        /// The new ZIP
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Also compute embeddings for semantic search (uses the local model)
        #[arg(long)]
        embed: bool,
        #[command(flatten)]
        limit: LimitArgs,
    },
    /// Add a knowledge layer to an existing ZIP (writes a new file; the original is untouched)
    Index {
        zip: PathBuf,
        /// The new file (not used with --in-place)
        #[arg(required_unless_present = "in_place", conflicts_with = "in_place")]
        out: Option<PathBuf>,
        /// Also compute embeddings for semantic search (uses the local model)
        #[arg(long)]
        embed: bool,
        /// Add the index to the ZIP itself instead of writing a copy. This CHANGES the file
        /// (the original entries stay byte for byte; a journal lets a failed update be undone).
        #[arg(long)]
        in_place: bool,
        #[command(flatten)]
        limit: LimitArgs,
    },
    /// Finish or undo an in-place update that was interrupted (power loss, crash)
    Recover { zip: PathBuf },
    /// Estimate the size, time and disk space of building (nothing is written)
    Estimate {
        /// Folders, files, or one existing ZIP
        src: Vec<PathBuf>,
        /// Assume embeddings will be computed
        #[arg(long)]
        embed: bool,
        /// Estimate adding the index to the ZIP in place instead of writing a new file
        #[arg(long)]
        in_place: bool,
        /// Where the result would be written (for the free-space check)
        #[arg(long)]
        out: Option<PathBuf>,
        #[command(flatten)]
        limit: LimitArgs,
    },
    /// Ask a question; the answer is generated locally and cited.
    /// The checked answer goes to stdout; anything unverified goes to stderr.
    /// Exit status: 0 answered (or passages shown), 4 no answer or none that could be verified, 1 error.
    Ask {
        zip: PathBuf,
        question: String,
        /// Local model name (Ollama)
        #[arg(long, default_value = "qwen3:0.6b")]
        model: String,
        /// Run this GGUF file in-process (needs a build with --features llama or metal)
        #[arg(long)]
        gguf: Option<PathBuf>,
        /// Which generation backend to use
        #[arg(long, value_enum, default_value_t = Backend::Auto)]
        backend: Backend,
        /// Local inference server (Ollama by default)
        #[arg(long, default_value = "http://127.0.0.1:11434")]
        endpoint: String,
        /// Use an OpenAI-compatible server (llama.cpp server, LM Studio) instead of Ollama
        #[arg(long)]
        openai_compatible: bool,
        /// Show matching passages only, never call the model
        #[arg(long)]
        retrieval_only: bool,
        /// Call the model even for queries that look like keyword lookups
        #[arg(long)]
        force_llm: bool,
    },
    /// Print the stored summary of each indexed file (or one file)
    Summary { zip: PathBuf, file: Option<String> },
    /// Show archive contents and knowledge-layer status
    Info { zip: PathBuf },
    /// Verify the knowledge layer (--full also re-hashes original files)
    Verify {
        zip: PathBuf,
        #[arg(long)]
        full: bool,
    },
    /// Keyword search (BM25) over an archive's index
    Search {
        zip: PathBuf,
        query: String,
        #[arg(short, long, default_value_t = 5)]
        limit: usize,
        /// Retrieval mode (vector and hybrid need an archive built with --embed)
        #[arg(long, value_enum, default_value_t = Mode::Hybrid)]
        mode: Mode,
    },
}

/// Build options for this computer, from `--max-file-size` when given.
fn build_options(max_file_size: &Option<String>) -> Result<BuildOptions, Box<dyn std::error::Error>> {
    let requested = max_file_size.as_deref().map(knowzip_indexer::parse_size).transpose()?;
    Ok(BuildOptions::for_machine(requested)?)
}

fn run_build(
    opts: &BuildOptions,
    f: impl FnOnce(&BuildOptions, &Registry, &AtomicBool, &mut dyn FnMut(knowzip_indexer::Progress)) -> Result<BuildStats, knowzip_indexer::Error>,
) -> Result<BuildStats, Box<dyn std::error::Error>> {
    let cancel = AtomicBool::new(false);
    let mut last = None;
    let stats = f(opts, &Registry::default(), &cancel, &mut |p| {
        match p.stage {
            Stage::Indexing if last != Some(p.done) => {
                last = Some(p.done);
                eprint!("\r[{}/{}] {:<60}", p.done + 1, p.total, p.current.unwrap_or_default());
            }
            Stage::Embedding => eprint!("\rEmbedding chunks {}/{:<40}", p.done, p.total),
            _ => {}
        }
    })?;
    eprintln!("\r{:<80}", "");
    Ok(stats)
}

fn report(out: &std::path::Path, stats: &BuildStats) {
    println!(
        "Built {}: {} files, {} indexed, {} chunks, {} bytes",
        out.display(), stats.files, stats.indexed_files, stats.chunks, stats.archive_bytes
    );
    if stats.duplicate_chunks_skipped > 0 {
        println!("Skipped {} duplicate chunks", stats.duplicate_chunks_skipped);
    }
    for u in &stats.unsupported {
        println!("  not searchable: {} ({})", u.path, u.reason);
    }
    if let Some(biggest) = stats.size_limited.iter().map(|(_, s)| *s).max() {
        let (total, _) = knowzip_hardware_detection::memory();
        let safe = knowzip_indexer::largest_safe_file_limit(total);
        // Round the largest skipped file up to a figure that is easy to type.
        let step = 100_000_000u64;
        let wanted = biggest.div_ceil(step) * step;
        if wanted <= safe {
            println!("  To make {} searchable, raise the limit: --max-file-size {}MB (this computer can safely go up to about {}).", if stats.size_limited.len() == 1 { "it" } else { "them" }, wanted / 1_000_000, knowzip_indexer::human_bytes(safe));
        } else {
            println!("  The largest of these ({}) is more than this computer can safely read at once (about {} at most). Split it into smaller files to make it searchable.", knowzip_indexer::human_bytes(biggest), knowzip_indexer::human_bytes(safe));
        }
    }
    for n in &stats.notes {
        println!("  note: {n}");
    }
    for s in &stats.dropped_symlinks {
        println!("  symlink not carried over: {s}");
    }
    for s in &stats.skipped {
        println!("  left out: {} ({})", s.path, s.reason);
    }
    for (wanted, used) in &stats.renamed {
        println!("  renamed to avoid a clash: {wanted} -> {used}");
    }
}

fn mb(b: u64) -> String {
    // Decimal units, matching how model files are published.
    if b >= 1_000_000_000 { format!("{:.2} GB", b as f64 / 1e9) } else { format!("{:.0} MB", b as f64 / 1e6) }
}

fn models_cmd(dir: Option<PathBuf>, cmd: ModelsCmd) -> Result<(), Box<dyn std::error::Error>> {
    let root = dir.unwrap_or_else(mm::default_root);
    let store = mm::ModelStore::new(&root);
    let catalog = mm::Catalog::builtin();
    let hw = knowzip_hardware_detection::detect(&root);
    let find = |id: &str| catalog.get(id).cloned().ok_or_else(|| format!("unknown model {id:?} (see `knowzip models list`)"));
    match cmd {
        ModelsCmd::List => {
            let rec = mm::recommend(&catalog, &hw, 4096);
            println!("Model folder: {}  ({} free)\n", root.display(), mb(hw.free_disk_bytes));
            println!("{:<28} {:<10} {:>9} {:<11} {:<13} FIT ON THIS MACHINE", "ID", "QUANT", "DOWNLOAD", "LICENSE", "STATUS");
            for m in &catalog.models {
                let status = match store.status(m) {
                    mm::Status::NotInstalled => "not installed".to_string(),
                    mm::Status::Partial { bytes } => format!("partial {}", mb(bytes)),
                    mm::Status::Present => "present".into(),
                    mm::Status::Installed => "installed".into(),
                    mm::Status::Corrupt(_) => "CORRUPT".into(),
                };
                let fit = rec.ranked.iter().find(|a| a.id == m.id).map(|a| format!("{:?} (~{})", a.verdict, mb(a.required_bytes))).unwrap_or_else(|| "n/a".into());
                let mark = if store.active(m.kind).as_deref() == Some(&m.id) { "*" } else { " " };
                println!("{mark}{:<27} {:<10} {:>9} {:<11} {:<13} {fit}", m.id, m.quantization, mb(m.download_bytes()), m.license, status);
            }
            for c in store.custom_models() {
                println!(" {:<27} {:<10} {:>9} {:<11} {:<13}", c.id, "custom", mb(c.size_bytes), c.license, "imported");
            }
            println!("\n* = active.  Models are stored once and shared by all archives.");
        }
        ModelsCmd::Recommend { context } => {
            let r = mm::recommend(&catalog, &hw, context);
            let os = if hw.os_version.starts_with(&hw.os) { hw.os_version.clone() } else { format!("{} {}", hw.os, hw.os_version) };
            println!("{os} ({}), {} cores, {:.1} GiB RAM ({:.1} GiB free), accelerators: {:?}", hw.arch, hw.physical_cores, knowzip_hardware_detection::gib(hw.total_ram_bytes), knowzip_hardware_detection::gib(hw.available_ram_bytes), hw.accelerators);
            println!("Memory available for a model: {} ({})", mb(r.budget.bytes), r.budget.explanation);
            match &r.pick {
                Some(id) => {
                    let m = catalog.get(id).unwrap();
                    println!("\nRecommended: {} ({}, {}, {}); needs about {} at {context} tokens of context.", m.name, m.quantization, mb(m.download_bytes()), m.license, mb(mm::memory_required(m, context)));
                    println!("Install with: knowzip models download {id}");
                }
                None => println!("\nNo catalogue model fits comfortably on this machine. You can still import a smaller GGUF."),
            }
            println!("\nAll generation models, best first:");
            for a in &r.ranked {
                let m = catalog.get(&a.id).unwrap();
                println!("  {:<22} {:<9} ~{:<9} {:?}{}", a.id, m.quantization, mb(a.required_bytes), a.verdict, if a.notes.is_empty() { String::new() } else { format!("  [{}]", a.notes.join("; ")) });
            }
            println!("\nEstimates cover weights, KV cache and runtime buffers; they are not measured speeds.");
        }
        ModelsCmd::Download { ids, yes } => {
            let entries = ids.iter().map(|i| find(i)).collect::<Result<Vec<_>, _>>()?;
            if entries.is_empty() {
                return Err("name at least one model (see `knowzip models list`)".into());
            }
            let plan = mm::DownloadPlan::new(&store, entries.clone());
            println!("About to download into {}:", root.display());
            for m in &entries {
                println!("  {} ({}, license {}, from huggingface.co/{} @ {})", m.id, mb(m.download_bytes()), m.license, m.source.repo, &m.source.revision[..8]);
            }
            println!("Total to download: {}  (free space: {})", mb(plan.bytes_to_download), mb(hw.free_disk_bytes));
            if plan.bytes_to_download == 0 {
                println!("Nothing to download: already complete.");
            }
            if !yes && plan.bytes_to_download > 0 {
                eprint!("Download now? [y/N] ");
                let mut line = String::new();
                std::io::stdin().read_line(&mut line)?;
                if !line.trim().eq_ignore_ascii_case("y") {
                    return Err("cancelled: nothing was downloaded".into());
                }
            }
            let approved = plan.clone().approve(plan.bytes_to_download)?;
            let cancel = AtomicBool::new(false);
            mm::download(&store, &approved, &mut |p| eprint!("\r{:<28} {:>5.1}%  ({} of {})   ", p.file, 100.0 * p.overall_done as f64 / p.overall_total.max(1) as f64, mb(p.overall_done), mb(p.overall_total)), &cancel)?;
            eprintln!();
            println!("Downloaded and verified {} model(s).", entries.len());
        }
        ModelsCmd::Verify { ids } => {
            let targets: Vec<mm::ModelEntry> = if ids.is_empty() { catalog.models.iter().filter(|m| !matches!(store.status(m), mm::Status::NotInstalled)).cloned().collect() } else { ids.iter().map(|i| find(i)).collect::<Result<_, _>>()? };
            let mut bad = false;
            for m in targets {
                let problems = store.verify(&m)?;
                if problems.is_empty() {
                    println!("{}: OK (checksums match the catalogue)", m.id);
                } else {
                    bad = true;
                    for p in problems {
                        println!("{}: PROBLEM {p}", m.id);
                    }
                }
            }
            if bad {
                return Err("verification failed".into());
            }
        }
        ModelsCmd::Use { id } => {
            store.set_active(&catalog, &id)?;
            println!("Active model set to {id}.");
        }
        ModelsCmd::Remove { id } => {
            let freed = store.remove(&id)?;
            println!("Removed {id}, freed {}.", mb(freed));
        }
        ModelsCmd::Import { file, name } => {
            let m = store.import_gguf(&file, &name)?;
            println!("Imported {} ({}). License unknown; it is not verified against any publisher.", m.id, mb(m.size_bytes));
        }
        ModelsCmd::ExportBundle { dir, ids } => {
            let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
            store.export_bundle(&catalog, &refs, &dir)?;
            println!("Bundle written to {}.", dir.display());
        }
        ModelsCmd::ImportBundle { dir } => {
            let done = store.import_bundle(&catalog, &dir)?;
            println!("Installed from bundle: {}", done.join(", "));
        }
    }
    Ok(())
}

/// How an answer should be presented, from how well it is backed.
#[derive(Debug, PartialEq, Eq)]
enum AnswerVerdict {
    /// No answer was found.
    None,
    /// The model wrote something, but none of it is backed by the files.
    Unverified,
    /// Some statements are backed, some are not.
    Partly,
    /// The statements are backed.
    Checked,
    /// No model was used: only matching passages are shown.
    Passages,
}

fn answer_verdict(abstained: bool, used_llm: bool, level: Level) -> AnswerVerdict {
    match (abstained, used_llm, level) {
        (true, _, _) => AnswerVerdict::None,
        (false, false, _) => AnswerVerdict::Passages,
        (false, true, Level::Insufficient) => AnswerVerdict::Unverified,
        (false, true, Level::Weak) => AnswerVerdict::Partly,
        (false, true, _) => AnswerVerdict::Checked,
    }
}

fn run(cli: Cli) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let mut exit = ExitCode::SUCCESS;
    let limits = Limits::default();
    match cli.cmd {
        Cmd::Hardware => {
            let hw = knowzip_hardware_detection::detect(&mm::default_root());
            println!("{}", serde_json::to_string_pretty(&hw)?);
            let built: Vec<&str> = EmbedAccel::ALL.iter().filter(|a| a.is_built_in()).map(|a| a.label()).collect();
            let gen = knowzip_inference::generation_backends();
            println!("\nThis build can run the embedding model on: {}", built.join(", "));
            println!(
                "This build can run answer models in-process: {}",
                if !knowzip_inference::can_generate_in_process() { "no".to_string() } else if gen.is_empty() { "yes, on the processor only".to_string() } else { format!("yes, with {}", gen.join(", ")) }
            );
        }
        Cmd::Models { dir, cmd } => models_cmd(dir, cmd)?,
        Cmd::Build { mut src, out, embed, limit } => {
            let bo = build_options(&limit.max_file_size)?;
            let out = match out {
                Some(o) => o,
                // older form: `knowzip build FOLDER OUT.zip`
                None if src.len() == 2 && !src[1].exists() => src.pop().expect("two paths"),
                None => return Err("say where to save the result: knowzip build SRC... -o OUT.zip".into()),
            };
            let emb = embed.then(|| load_embedder(&cli.model_dir, cli.embed_accel.into(), None)).transpose()?;
            let e = emb.as_ref().map(|e| e as &dyn Embedder);
            let stats = run_build(&bo, |opts, reg, cancel, prog| knowzip_indexer::build_from_selection(&src, &out, opts, reg, e, cancel, prog))?;
            report(&out, &stats);
        }
        Cmd::Estimate { src, embed, in_place, out, limit } => {
            use knowzip_indexer as ix;
            let is_zip = src.len() == 1 && src[0].is_file() && src[0].extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"));
            let files = if is_zip { ix::scan_zip(&src[0])? } else { ix::scan_paths(&src)? };
            let mode = if in_place { ix::WriteMode::InPlace } else { ix::WriteMode::NewFile };
            let bo = build_options(&limit.max_file_size)?;
            let est = ix::estimate(&files, &ix::EstimateInputs { mode, embeddings: embed, raw_copy: is_zip, max_file_bytes: bo.max_index_file_size, total_ram: knowzip_hardware_detection::memory().0, ..Default::default() });
            let r = |x: ix::Range| format!("{} to {}", ix::human_bytes(x.low), ix::human_bytes(x.high));
            println!("{} files, {} in total ({} with searchable text)", est.files, ix::human_bytes(est.source_bytes), est.searchable_files);
            let (total_ram, _) = knowzip_hardware_detection::memory();
            println!("Largest searchable file: {} (this computer can safely go up to about {}; change it with --max-file-size)", ix::human_bytes(est.limit_bytes), ix::human_bytes(ix::largest_safe_file_limit(total_ram)));
            for t in &est.too_large {
                println!("  too large to search: {} ({}; would need about {} of memory)", t.name, ix::human_bytes(t.size), ix::human_bytes(t.memory_needed));
            }
            if est.peak_memory_bytes > 0 {
                println!("Memory needed:   about {} for the largest searchable file (this computer has {})", ix::human_bytes(est.peak_memory_bytes), ix::human_bytes(total_ram));
            }
            for w in &est.warnings {
                println!("warning: {w}");
            }
            println!("Passages:        {} to {}", est.passages.low, est.passages.high);
            println!("Index added:     {}", r(est.index_bytes));
            println!("Finished file:   {}", r(est.output_bytes));
            println!("Time:            {} ({} without embeddings)", ix::human_duration(est.seconds_total), ix::human_duration(est.seconds_index));
            println!("Space required:  {}", ix::human_bytes(est.required_bytes));
            let target = out.or_else(|| src.first().cloned()).unwrap_or_default();
            match ix::free_space(&target) {
                Some(free) => println!("Free space:      {} ({})", ix::human_bytes(free), if free >= est.required_bytes { "enough" } else { "NOT ENOUGH" }),
                None => println!("Free space:      unknown"),
            }
        }
        Cmd::Index { zip, out, embed, in_place, limit } => {
            let bo = build_options(&limit.max_file_size)?;
            let emb = embed.then(|| load_embedder(&cli.model_dir, cli.embed_accel.into(), None)).transpose()?;
            let e = emb.as_ref().map(|e| e as &dyn Embedder);
            if in_place {
                eprintln!("Updating {} in place (the original entries are not rewritten; a journal allows undoing a failed update).", zip.display());
                let stats = run_build(&bo, |opts, reg, cancel, prog| knowzip_indexer::index_in_place(&zip, opts, reg, e, cancel, prog))?;
                report(&zip, &stats);
            } else {
                let out = out.expect("clap requires out unless --in-place");
                let stats = run_build(&bo, |opts, reg, cancel, prog| index_existing_zip(&zip, &out, opts, reg, e, cancel, prog))?;
                report(&out, &stats);
            }
        }
        Cmd::Recover { zip } => {
            use knowzip_archive::Recovery::*;
            println!("{}", match knowzip_indexer::recover_in_place(&zip)? {
                NothingToDo => "No interrupted update found; nothing to do.",
                AlreadyOriginal => "The file was never changed; the leftover journal was removed.",
                Completed => "The update had finished and verifies; it was kept and the journal removed.",
                RolledBack => "The interrupted update was undone; the file is exactly as it was before.",
            });
        }
        Cmd::Ask { zip, question, model, gguf, backend, endpoint, openai_compatible, retrieval_only, force_llm } => {
            let status = verify(&zip, Depth::Quick, &limits)?;
            let Status::Valid(manifest) = &status else {
                return Err("archive has no valid knowledge layer (run `knowzip index` first)".into());
            };
            let cat = Catalog::open_from_archive(&zip, &limits)?;
            let embedder = manifest.embedding.as_ref().map(|e| load_embedder(&cli.model_dir, cli.embed_accel.into(), Some(&e.revision))).transpose()?;
            let searcher = match embedder.as_ref() {
                Some(e) => Some(VectorSearcher::open(&zip, &limits, e)?),
                None => None,
            };
            let native = if retrieval_only || backend == Backend::Ollama { None } else { load_native(&gguf)? };
            if backend == Backend::Native && native.is_none() && !retrieval_only {
                return Err(if cfg!(feature = "llama") {
                    "no model selected: pass --gguf FILE or run `knowzip models use <id>`".into()
                } else {
                    "this build has no native backend; rebuild with `cargo build --release --features metal -p knowzip-cli` (macOS) or `--features llama`".into()
                });
            }
            let http = if openai_compatible {
                HttpGenerator::openai_compatible(&endpoint, &model)
            } else {
                HttpGenerator::ollama(&model).with_base_url(&endpoint)
            };
            let generator: Option<&dyn knowzip_knowledge::Generator> = match (&native, retrieval_only) {
                (_, true) => None,
                (Some(n), _) => Some(n.as_ref()),
                (None, _) if http.is_available() => Some(&http),
                (None, _) => {
                    eprintln!("note: no model available (no native model selected and no local server at {endpoint}); showing passages only");
                    None
                }
            };
            let opts = AskOptions { force_llm, ..Default::default() };
            // The model's words are shown as a clearly labelled draft on stderr (only on a
            // terminal) while it writes; what goes to stdout is the checked answer, so
            // an unverified claim never looks like a result.
            use std::io::{IsTerminal, Write};
            let live = std::io::stderr().is_terminal();
            let mut printed = false;
            let ans = ask(&cat, searcher.as_ref(), generator, &question, &opts, &mut |t| {
                if live {
                    if !printed {
                        eprint!("[draft, not yet checked against your files] ");
                    }
                    eprint!("{t}");
                    let _ = std::io::stderr().flush();
                }
                printed = true;
                true
            })?;
            if printed && live {
                eprintln!();
            }
            println!("\nQuery type: {:?}{}", ans.plan.kind, if ans.used_llm { String::new() } else { " (answered with passages, no model used)".into() });
            let verdict = answer_verdict(ans.abstained, ans.used_llm, ans.evidence.level);
            match verdict {
                AnswerVerdict::None => println!("No answer: the archive does not contain enough evidence."),
                AnswerVerdict::Unverified => {
                    // Nothing the model wrote could be verified. stdout must never carry it (a script
                    // that saves stdout would save unchecked claims), so it goes to stderr.
                    println!("No verified answer: none of what the model wrote is backed by the files.");
                    eprintln!("The model wrote the following, which is NOT backed by the files:\n{}", ans.text);
                }
                AnswerVerdict::Partly => println!("\nAnswer (only part of it could be checked against the files; see the evidence line):\n{}", ans.text),
                AnswerVerdict::Checked => println!("\nAnswer (citations checked against the files):\n{}", ans.text),
                AnswerVerdict::Passages => {}
            }
            if matches!(verdict, AnswerVerdict::None | AnswerVerdict::Unverified) {
                exit = ExitCode::from(4);
            }
            println!("Evidence: {} ({})", ans.evidence.level.label(), ans.evidence.reasons.join("; "));
            for c in &ans.evidence.conflicts {
                println!("  conflict: {c}");
            }
            if let Some(v) = &ans.validation {
                println!("\nCitations:");
                for s in v.sentences.iter().flat_map(|s| s.citations.iter()) {
                    let mark = match s.support {
                        Support::Supported => "verified",
                        Support::Unsupported => "NOT supported by source",
                        Support::UnknownSource => "unknown source",
                    };
                    println!("  [S{}] {} ({}) - {mark}", s.source, s.path.as_deref().unwrap_or("?"), s.location.as_ref().map(|l| l.to_string()).unwrap_or_default());
                    if let Some(p) = &s.passage {
                        println!("       \"{}\"", p.replace('\n', " "));
                    }
                }
            } else if !ans.sources.is_empty() {
                println!("\nPassages:");
                for s in ans.sources.iter().take(5) {
                    let t = knowzip_retrieval::excerpt(&s.text, &question, 260);
                    println!("  [S{}] {} ({})\n       {t}", s.n, s.path, s.location);
                }
            }
            if let (Some(first), true) = (ans.timings.first_token_ms, ans.used_llm) {
                eprintln!("\n[retrieval {:.0} ms, first token {:.0} ms, total generation {:.0} ms, model {}]", ans.timings.retrieve_ms, first, ans.timings.generate_ms, ans.model.as_deref().unwrap_or("?"));
            }
        }
        Cmd::Summary { zip, file } => {
            if !matches!(verify(&zip, Depth::Quick, &limits)?, Status::Valid(_)) {
                return Err("archive has no valid knowledge layer (run `knowzip index` first)".into());
            }
            let cat = Catalog::open_from_archive(&zip, &limits)?;
            let all = match &file {
                Some(f) => cat.summary_for_path(f)?.into_iter().collect(),
                None => cat.summaries()?,
            };
            if all.is_empty() {
                println!("No summaries found.");
            }
            for s in all {
                println!("{}  ({} words)\n  {}", s.path, s.words, s.summary);
                if s.outline.len() > 1 {
                    println!("  Sections: {}", s.outline.join(" · "));
                }
            }
        }
        Cmd::Info { zip } => {
            let info = inspect(&zip, &limits)?;
            println!("{} files, {} bytes uncompressed", info.file_count, info.total_size);
            match verify(&zip, Depth::Quick, &limits)? {
                Status::NoKnowledgeLayer => println!("Knowledge layer: none (plain ZIP)"),
                Status::Valid(m) => println!(
                    "Knowledge layer: valid (format v{}, {} documents, {} chunks, {} entities, {} relations, id {}, embeddings: {})",
                    m.format_version, m.document_count, m.chunk_count, m.entity_count, m.relation_count, m.archive_id,
                    m.embedding.as_ref().map_or("none".to_string(), |e| format!("{} {}d", e.model, e.dimensions))
                ),
                Status::Incompatible(r) => println!("Knowledge layer: incompatible ({r})"),
                Status::Invalid(p) => println!("Knowledge layer: invalid ({})", p.join("; ")),
            }
            for e in info.original_files() {
                println!("  {:>10}  {}", e.size, e.name);
            }
        }
        Cmd::Verify { zip, full } => {
            let depth = if full { Depth::Full } else { Depth::Quick };
            match verify(&zip, depth, &limits)? {
                Status::Valid(_) => println!("OK"),
                Status::NoKnowledgeLayer => {
                    println!("No knowledge layer");
                    return Ok(ExitCode::from(2));
                }
                Status::Incompatible(r) => {
                    println!("Incompatible: {r}");
                    return Ok(ExitCode::from(3));
                }
                Status::Invalid(p) => {
                    for x in p {
                        println!("PROBLEM: {x}");
                    }
                    return Ok(ExitCode::from(1));
                }
            }
        }
        Cmd::Search { zip, query, limit, mode } => {
            if !matches!(verify(&zip, Depth::Quick, &limits)?, Status::Valid(_)) {
                return Err("archive has no valid knowledge layer (run `knowzip verify`)".into());
            }
            let cat = Catalog::open_from_archive(&zip, &limits)?;
            let status = verify(&zip, Depth::Quick, &limits)?;
            let has_vectors = matches!(&status, Status::Valid(m) if m.embedding.is_some());
            if mode == Mode::Vector && !has_vectors {
                return Err("archive has no embeddings; rebuild with --embed".into());
            }
            let lexical = mode == Mode::Keyword;
            let revision = match &status { Status::Valid(m) => m.embedding.as_ref().map(|e| e.revision.clone()), _ => None };
            let embedder = (has_vectors && !lexical).then(|| load_embedder(&cli.model_dir, cli.embed_accel.into(), revision.as_deref())).transpose()?;
            let searcher = match embedder.as_ref() {
                Some(e) => Some(VectorSearcher::open(&zip, &limits, e)?),
                None => None,
            };
            if searcher.is_none() && has_vectors && !lexical {
                eprintln!("note: keyword search only");
            }
            let hits = match (mode, searcher.as_ref()) {
                (Mode::Vector, Some(v)) => v.search(&cat, &query, limit)?,
                _ => hybrid_search(&cat, searcher.as_ref(), &query, limit)?,
            };
            if hits.is_empty() {
                if knowzip_retrieval::content_terms(&query).is_empty() {
                    println!("Nothing to search for: the query has no words in it");
                    return Ok(ExitCode::SUCCESS);
                }
                println!("No matches");
            }
            for (i, h) in hits.iter().enumerate() {
                println!("{}. {} ({})  score {:.2}\n   {}", i + 1, h.chunk.path, h.chunk.location, h.score, h.snippet.replace('\n', " "));
            }
        }
    }
    Ok(exit)
}

/// Run the command line with the process arguments and return the exit status.
pub fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {}", knowzip_archive::plain_error(&e.to_string()));
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod verdict_tests {
    use super::*;

    #[test]
    fn only_a_backed_answer_is_presented_as_one() {
        assert_eq!(answer_verdict(true, true, Level::Strong), AnswerVerdict::None);
        assert_eq!(answer_verdict(false, true, Level::Insufficient), AnswerVerdict::Unverified);
        assert_eq!(answer_verdict(false, true, Level::Weak), AnswerVerdict::Partly);
        assert_eq!(answer_verdict(false, true, Level::Moderate), AnswerVerdict::Checked);
        assert_eq!(answer_verdict(false, true, Level::Strong), AnswerVerdict::Checked);
        assert_eq!(answer_verdict(false, false, Level::Weak), AnswerVerdict::Passages);
    }
}
