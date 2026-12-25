use std::{
    path::PathBuf,
    process::ExitCode,
    sync::atomic::AtomicBool,
};

use clap::{Parser, Subcommand, ValueEnum};
use knowzip_archive::{inspect, Limits};
use knowzip_extractor::Registry;
use knowzip_indexer::{build_knowzip, index_existing_zip, BuildOptions, BuildStats, Stage};
use knowzip_answer::{ask, AskOptions, Level, Support};
use knowzip_inference::{E5Embedder, HttpGenerator};
use knowzip_knowledge::{Catalog, Embedder};
use knowzip_retrieval::{hybrid_search, VectorSearcher};
use knowzip_verifier::{verify, Depth, Status};

#[derive(Parser)]
#[command(name = "knowzip", about = "ZIP archives with an embedded knowledge layer")]
struct Cli {
    /// Embedding model directory (model.onnx, tokenizer.json, config.json)
    #[arg(long, global = true, env = "KNOWZIP_MODEL_DIR")]
    model_dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

fn model_dir(opt: &Option<PathBuf>) -> PathBuf {
    opt.clone().unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache/knowzip/models/multilingual-e5-small-int8")
    })
}

fn load_embedder(opt: &Option<PathBuf>) -> Result<E5Embedder, Box<dyn std::error::Error>> {
    let dir = model_dir(opt);
    eprintln!("Loading embedding model from {}", dir.display());
    Ok(E5Embedder::load(&dir)?)
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Mode {
    Hybrid,
    Keyword,
    Vector,
}

#[derive(Subcommand)]
enum Cmd {
    /// Build a knowledge-enabled ZIP from a folder
    Build {
        src: PathBuf,
        out: PathBuf,
        /// Also compute embeddings for semantic search (uses the local model)
        #[arg(long)]
        embed: bool,
    },
    /// Add a knowledge layer to an existing ZIP (writes a new file; the original is untouched)
    Index {
        zip: PathBuf,
        out: PathBuf,
        /// Also compute embeddings for semantic search (uses the local model)
        #[arg(long)]
        embed: bool,
    },
    /// Ask a question; the answer is generated locally and cited
    Ask {
        zip: PathBuf,
        question: String,
        /// Local model name (Ollama)
        #[arg(long, default_value = "qwen3:0.6b")]
        model: String,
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

fn run_build(
    f: impl FnOnce(&BuildOptions, &Registry, &AtomicBool, &mut dyn FnMut(knowzip_indexer::Progress)) -> Result<BuildStats, knowzip_indexer::Error>,
) -> Result<BuildStats, Box<dyn std::error::Error>> {
    let cancel = AtomicBool::new(false);
    let mut last = None;
    let stats = f(&BuildOptions::default(), &Registry::default(), &cancel, &mut |p| {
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
    for s in &stats.dropped_symlinks {
        println!("  symlink not carried over: {s}");
    }
}

fn run(cli: Cli) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let limits = Limits::default();
    match cli.cmd {
        Cmd::Build { src, out, embed } => {
            let emb = embed.then(|| load_embedder(&cli.model_dir)).transpose()?;
            let e = emb.as_ref().map(|e| e as &dyn Embedder);
            let stats = run_build(|opts, reg, cancel, prog| build_knowzip(&src, &out, opts, reg, e, cancel, prog))?;
            report(&out, &stats);
        }
        Cmd::Index { zip, out, embed } => {
            let emb = embed.then(|| load_embedder(&cli.model_dir)).transpose()?;
            let e = emb.as_ref().map(|e| e as &dyn Embedder);
            let stats = run_build(|opts, reg, cancel, prog| index_existing_zip(&zip, &out, opts, reg, e, cancel, prog))?;
            report(&out, &stats);
        }
        Cmd::Ask { zip, question, model, endpoint, openai_compatible, retrieval_only, force_llm } => {
            let status = verify(&zip, Depth::Quick, &limits)?;
            let Status::Valid(manifest) = &status else {
                return Err("archive has no valid knowledge layer (run `knowzip index` first)".into());
            };
            let cat = Catalog::open_from_archive(&zip, &limits)?;
            let embedder = manifest.embedding.is_some().then(|| load_embedder(&cli.model_dir)).transpose()?;
            let searcher = match embedder.as_ref() {
                Some(e) => Some(VectorSearcher::open(&zip, &limits, e)?),
                None => None,
            };
            let generator = if openai_compatible {
                HttpGenerator::openai_compatible(&endpoint, &model)
            } else {
                HttpGenerator::ollama(&model).with_base_url(&endpoint)
            };
            let use_model = !retrieval_only && generator.is_available();
            if !retrieval_only && !use_model {
                eprintln!("note: no local model server at {endpoint}; showing passages only (start Ollama and try again)");
            }
            let opts = AskOptions { force_llm, ..Default::default() };
            let mut printed = false;
            let ans = ask(&cat, searcher.as_ref(), use_model.then_some(&generator as &dyn knowzip_knowledge::Generator), &question, &opts, &mut |t| {
                print!("{t}");
                printed = true;
                use std::io::Write;
                let _ = std::io::stdout().flush();
                true
            })?;
            if printed {
                println!();
            }
            println!("\nQuery type: {:?}{}", ans.plan.kind, if ans.used_llm { String::new() } else { " (answered with passages, no model used)".into() });
            if ans.abstained {
                println!("No answer: the archive does not contain enough evidence.");
            } else if ans.used_llm && ans.text != ans.raw.trim() {
                println!("\nAnswer with verified citations:\n{}", ans.text);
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
                    let t: String = s.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(220).collect();
                    println!("  [S{}] {} ({})\n       {t}", s.n, s.path, s.location);
                }
            }
            if let (Some(first), true) = (ans.timings.first_token_ms, ans.used_llm) {
                eprintln!("\n[retrieval {:.0} ms, first token {:.0} ms, total generation {:.0} ms, model {}]", ans.timings.retrieve_ms, first, ans.timings.generate_ms, ans.model.as_deref().unwrap_or("?"));
            }
            let _ = Level::Strong;
        }
        Cmd::Info { zip } => {
            let info = inspect(&zip, &limits)?;
            println!("{} files, {} bytes uncompressed", info.file_count, info.total_size);
            match verify(&zip, Depth::Quick, &limits)? {
                Status::NoKnowledgeLayer => println!("Knowledge layer: none (plain ZIP)"),
                Status::Valid(m) => println!(
                    "Knowledge layer: valid (format v{}, {} documents, {} chunks, id {}, embeddings: {})",
                    m.format_version, m.document_count, m.chunk_count, m.archive_id,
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
            let embedder = (has_vectors && !lexical).then(|| load_embedder(&cli.model_dir)).transpose()?;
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
                println!("No matches");
            }
            for (i, h) in hits.iter().enumerate() {
                println!("{}. {} ({})  score {:.2}\n   {}", i + 1, h.chunk.path, h.chunk.location, h.score, h.snippet.replace('\n', " "));
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}
