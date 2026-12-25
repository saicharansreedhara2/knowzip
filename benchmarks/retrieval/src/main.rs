//! Retrieval evaluation: builds an archive from the generated corpus and
//! scores keyword, vector and hybrid retrieval on questions with known answers.

mod corpus;
mod writers;

use std::{collections::BTreeMap, path::PathBuf, sync::atomic::AtomicBool, time::Instant};

use clap::Parser;
use corpus::{Kind, Question};
use knowzip_archive::Limits;
use knowzip_answer::{ask, numbers, AskOptions, Level};
use knowzip_extractor::Registry;
use knowzip_inference::HttpGenerator;
use knowzip_indexer::{build_knowzip, BuildOptions};
use knowzip_inference::E5Embedder;
use knowzip_knowledge::{Catalog, Embedder};
use knowzip_verifier::{verify, Depth, Status};
use knowzip_retrieval::{competing_facts, entity_search, fts_search, hybrid_search_weighted, Hit, VectorSearcher, Weights};

#[derive(Parser)]
#[command(about = "Evaluate KnowZIP retrieval on a generated corpus")]
struct Args {
    /// Embedding model directory (model.onnx, tokenizer.json, config.json)
    #[arg(long, env = "KNOWZIP_MODEL_DIR")]
    model_dir: Option<PathBuf>,
    /// Write a JSON report here
    #[arg(long)]
    report: Option<PathBuf>,
    /// Keep the generated corpus and archive in this directory
    #[arg(long)]
    keep: Option<PathBuf>,
    /// Number of confusable filler documents to add (makes retrieval harder)
    #[arg(long, default_value_t = 0)]
    distractors: usize,
    /// Chunk target size in tokens (max = 1.25x, overlap = 1/8)
    #[arg(long, default_value_t = 200)]
    chunk_tokens: usize,
    /// Minimum query-term coverage for keyword hits to enter hybrid fusion
    #[arg(long, default_value_t = 0.0)]
    min_coverage: f64,
    /// Also build per-paragraph vectors
    #[arg(long)]
    paragraph_vectors: bool,
    /// Weight of the paragraph-level vector ranking in hybrid fusion
    #[arg(long, default_value_t = 0.0)]
    paragraph_weight: f64,
    /// Reuse an existing archive in --keep instead of rebuilding it
    #[arg(long)]
    reuse: bool,
    /// RRF rank constant for hybrid fusion
    #[arg(long, default_value_t = 10.0)]
    rrf_k: f64,
    /// Also evaluate generated answers with a local model (needs Ollama running)
    #[arg(long)]
    answers: bool,
    /// Local model for --answers
    #[arg(long, default_value = "qwen3:0.6b")]
    model: String,
    /// Run this GGUF in-process instead of using Ollama (needs --features metal or llama)
    #[arg(long)]
    gguf: Option<PathBuf>,
    /// Sources shown to the model in --answers mode
    #[arg(long)]
    max_sources: Option<usize>,
    /// Prompt layout: strict or direct
    #[arg(long, default_value = "direct")]
    prompt: String,
    /// Neighbor chunks added around each retrieved chunk
    #[arg(long, default_value_t = 1)]
    radius: u32,
    /// Only evaluate the first N questions in --answers mode (0 = all)
    #[arg(long, default_value_t = 0)]
    answer_limit: usize,
    /// Weight of entity/relationship retrieval in hybrid fusion (0 = off)
    #[arg(long, default_value_t = 0.0)]
    entity_weight: f64,
    /// Report how accurate entity/relationship retrieval is on its own
    #[arg(long)]
    entity_report: bool,
    /// Retrieval depth
    #[arg(long, default_value_t = 10)]
    k: usize,
    /// Sweep the keyword weight in hybrid fusion and print a comparison
    #[arg(long)]
    sweep: bool,
    /// List every question missed at rank 5 in hybrid mode
    #[arg(long)]
    show_misses: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Mode {
    Keyword,
    Vector,
    Hybrid,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Keyword => "keyword",
            Mode::Vector => "vector",
            Mode::Hybrid => "hybrid",
        }
    }
}

fn is_hit(q: &Question, h: &Hit) -> bool {
    let (Some(file), Some(answer)) = (&q.file, &q.answer) else { return false };
    let text = h.chunk.text.to_lowercase();
    h.chunk.path == *file
        && text.contains(&answer.to_lowercase())
        && q.anchor.as_ref().is_none_or(|a| text.contains(&a.to_lowercase()))
}

#[derive(Default, Clone)]
struct Tally {
    n: usize,
    at1: usize,
    at3: usize,
    at5: usize,
    at10: usize,
    rr: f64,
}

impl Tally {
    fn add(&mut self, rank: Option<usize>) {
        self.n += 1;
        if let Some(r) = rank {
            self.at1 += usize::from(r <= 1);
            self.at3 += usize::from(r <= 3);
            self.at5 += usize::from(r <= 5);
            self.at10 += usize::from(r <= 10);
            self.rr += 1.0 / r as f64;
        }
    }
    fn pct(&self, x: usize) -> f64 {
        100.0 * x as f64 / self.n.max(1) as f64
    }
    fn json(&self) -> serde_json::Value {
        serde_json::json!({"n": self.n, "hit@1": self.pct(self.at1), "hit@3": self.pct(self.at3),
            "hit@5": self.pct(self.at5), "hit@10": self.pct(self.at10), "mrr": self.rr / self.n.max(1) as f64})
    }
}

fn count_files(dir: &std::path::Path) -> std::io::Result<usize> {
    let mut n = 0;
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        n += if e.file_type()?.is_dir() { count_files(&e.path())? } else { 1 };
    }
    Ok(n)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let tmp = tempfile::tempdir()?;
    let root = args.keep.clone().unwrap_or_else(|| tmp.path().to_path_buf());
    let corpus_dir = root.join("corpus");
    if corpus_dir.exists() {
        std::fs::remove_dir_all(&corpus_dir)?;
    }
    let questions = corpus::generate(&corpus_dir, args.distractors)?;
    let answerable = questions.iter().filter(|q| q.kind != Kind::Unanswerable).count();
    println!("Corpus: {} files, {} questions ({} answerable)", count_files(&corpus_dir)?, questions.len(), answerable);

    let model_dir = args.model_dir.clone().unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache/knowzip/models/multilingual-e5-small-int8")
    });
    let embedder = model_dir.join("model.onnx").is_file().then(|| E5Embedder::load(&model_dir)).transpose()?;
    if embedder.is_none() {
        println!("No embedding model at {}: running keyword only", model_dir.display());
    }

    let archive = root.join("eval.zip");
    let reuse = args.reuse && archive.is_file();
    if !reuse {
        let _ = std::fs::remove_file(&archive);
    }
    let t = Instant::now();
    let stats = if reuse {
        let Status::Valid(m) = verify(&archive, Depth::Quick, &Limits::default())? else { return Err("cannot reuse invalid archive".into()) };
        knowzip_indexer::BuildStats { chunks: m.chunk_count, archive_bytes: std::fs::metadata(&archive)?.len(), ..Default::default() }
    } else { build_knowzip(
        &corpus_dir,
        &archive,
        &BuildOptions {
            chunking: knowzip_indexer::ChunkConfig { target_tokens: args.chunk_tokens, max_tokens: args.chunk_tokens * 5 / 4, overlap_tokens: args.chunk_tokens / 8 },
            paragraph_vectors: args.paragraph_vectors,
            ..Default::default()
        },
        &Registry::default(),
        embedder.as_ref().map(|e| e as &dyn Embedder),
        &AtomicBool::new(false),
        &mut |_| {},
    )? };
    let build_time = t.elapsed();
    println!(
        "Built archive: {} chunks in {:.2?} ({} bytes){}",
        stats.chunks, build_time, stats.archive_bytes,
        if embedder.is_some() { " including embeddings" } else { "" }
    );
    if !stats.unsupported.is_empty() {
        return Err(format!("corpus files not indexed: {:?}", stats.unsupported).into());
    }

    let limits = Limits::default();
    let cat = Catalog::open_from_archive(&archive, &limits)?;
    let searcher = embedder.as_ref().map(|e| VectorSearcher::open(&archive, &limits, e)).transpose()?;
    let modes: Vec<Mode> = if searcher.is_some() { vec![Mode::Keyword, Mode::Vector, Mode::Hybrid] } else { vec![Mode::Keyword] };

    let mut tallies: BTreeMap<(Mode, &str), Tally> = BTreeMap::new();
    let mut overall: BTreeMap<Mode, Tally> = BTreeMap::new();
    let mut latency: BTreeMap<Mode, Vec<f64>> = BTreeMap::new();
    let (mut ans_top, mut unans_top) = (vec![], vec![]);
    let mut misses = vec![];

    for q in &questions {
        for &mode in &modes {
            let t = Instant::now();
            let hits = match mode {
                Mode::Keyword => fts_search(&cat, &q.text, args.k)?,
                Mode::Vector => searcher.as_ref().unwrap().search(&cat, &q.text, args.k)?,
                Mode::Hybrid => hybrid_search_weighted(&cat, searcher.as_ref(), &q.text, args.k, Weights { min_coverage: args.min_coverage, paragraph: args.paragraph_weight, rrf_k: args.rrf_k, entity: args.entity_weight, ..Default::default() })?,
            };
            latency.entry(mode).or_default().push(t.elapsed().as_secs_f64() * 1000.0);
            if q.kind == Kind::Unanswerable {
                if mode == Mode::Vector {
                    unans_top.push(hits.first().map_or(0.0, |h| h.score));
                }
                continue;
            }
            if mode == Mode::Vector {
                ans_top.push(hits.first().map_or(0.0, |h| h.score));
            }
            let rank = hits.iter().position(|h| is_hit(q, h)).map(|p| p + 1);
            tallies.entry((mode, q.kind.name())).or_default().add(rank);
            overall.entry(mode).or_default().add(rank);
            if mode == Mode::Hybrid && rank.is_none_or(|r| r > 5) {
                misses.push(format!(
                    "  #{:<3} [{}] {}\n       want {:?} in {:?}; got {:?}",
                    q.id, q.kind.name(), q.text, q.answer.as_deref().unwrap_or(""), q.file.as_deref().unwrap_or(""),
                    hits.iter().take(3).map(|h| h.chunk.path.as_str()).collect::<Vec<_>>()
                ));
            }
        }
    }

    println!("\n{:<9} {:<14} {:>4} {:>7} {:>7} {:>7} {:>8} {:>6}", "mode", "kind", "n", "hit@1", "hit@3", "hit@5", "hit@10", "MRR");
    for &mode in &modes {
        let row = |label: &str, t: &Tally| {
            println!("{:<9} {:<14} {:>4} {:>6.1}% {:>6.1}% {:>6.1}% {:>7.1}% {:>6.3}", mode.name(), label, t.n, t.pct(t.at1), t.pct(t.at3), t.pct(t.at5), t.pct(t.at10), t.rr / t.n.max(1) as f64);
        };
        for k in [Kind::Keyword, Kind::Paraphrase, Kind::Numeric, Kind::CrossLingual] {
            if let Some(t) = tallies.get(&(mode, k.name())) {
                row(k.name(), t);
            }
        }
        row("ALL", &overall[&mode]);
        println!();
    }
    for &mode in &modes {
        let l = &latency[&mode];
        let mut s = l.clone();
        s.sort_by(f64::total_cmp);
        println!("{:<8} query latency: mean {:.1} ms, p95 {:.1} ms", mode.name(), l.iter().sum::<f64>() / l.len() as f64, s[(s.len() as f64 * 0.95) as usize - 1]);
    }
    if !ans_top.is_empty() {
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
        println!(
            "\nTop vector similarity: answerable mean {:.3} (min {:.3}) vs unanswerable mean {:.3} (max {:.3})",
            mean(&ans_top), ans_top.iter().cloned().fold(f64::MAX, f64::min), mean(&unans_top), unans_top.iter().cloned().fold(f64::MIN, f64::max)
        );
        println!("(vector similarity alone is a weak abstention signal if these ranges overlap)");
    }
    if args.entity_report {
        let (mut fired, mut top1, mut top3) = (0, 0, 0);
        let mut wrong = vec![];
        for q in questions.iter().filter(|q| q.kind != Kind::Unanswerable) {
            let hits = entity_search(&cat, &q.text, 10)?;
            if hits.is_empty() { continue; }
            fired += 1;
            let rank = hits.iter().position(|h| is_hit(q, h)).map(|p| p + 1);
            top1 += usize::from(rank == Some(1));
            top3 += usize::from(rank.is_some_and(|r| r <= 3));
            if rank != Some(1) {
                wrong.push(format!("  #{:<3} {}\n       want {:?}; {} hit(s), top: {:?} / {:?}", q.id, q.text, q.answer.as_deref().unwrap_or(""), hits.len(), hits[0].chunk.path, hits[0].snippet.chars().take(70).collect::<String>()));
            }
        }
        println!("\nEntity retrieval alone: fired on {fired} of {answerable} questions; top-1 correct {top1} ({:.0}%), top-3 {top3} ({:.0}%)", 100.0 * top1 as f64 / fired.max(1) as f64, 100.0 * top3 as f64 / fired.max(1) as f64);
        if args.show_misses { println!("{}", wrong.join("\n")); }
    }
    if args.answers {
        answer_eval(&args, &questions, &cat, searcher.as_ref())?;
    }
    if args.sweep {
        if let Some(sv) = searcher.as_ref() {
            println!("\nHybrid fusion grid (lexical weight 1.0, chunk-vector weight 1.0):");
            println!("{:>5} {:>6} {:>5} | {:>6} {:>6} {:>6} {:>6} | hit@1 keyword paraphr numeric x-lingual", "k", "para_w", "cov", "hit@1", "hit@3", "hit@5", "MRR");
            for rrf_k in [5.0, 10.0, 20.0, 60.0] {
                for paragraph in [0.0, 0.25, 0.5, 1.0] {
                    for min_coverage in [0.0, 0.5] {
                        let mut all = Tally::default();
                        let mut per: BTreeMap<&str, Tally> = BTreeMap::new();
                        for q in questions.iter().filter(|q| q.kind != Kind::Unanswerable) {
                            let hits = hybrid_search_weighted(&cat, Some(sv), &q.text, args.k, Weights { lexical: 1.0, vector: 1.0, min_coverage, paragraph, rrf_k, entity: args.entity_weight })?;
                            let rank = hits.iter().position(|h| is_hit(q, h)).map(|p| p + 1);
                            all.add(rank);
                            per.entry(q.kind.name()).or_default().add(rank);
                        }
                        println!(
                            "{:>5} {:>6.2} {:>5.1} | {:>5.1}% {:>5.1}% {:>5.1}% {:>6.3} | {:>12.1}% {:>5.1}% {:>5.1}% {:>7.1}%",
                            rrf_k, paragraph, min_coverage, all.pct(all.at1), all.pct(all.at3), all.pct(all.at5), all.rr / all.n as f64,
                            per["keyword"].pct(per["keyword"].at1), per["paraphrase"].pct(per["paraphrase"].at1),
                            per["numeric"].pct(per["numeric"].at1), per["cross-lingual"].pct(per["cross-lingual"].at1)
                        );
                    }
                }
            }
        }
    }
    if args.show_misses && !misses.is_empty() {
        println!("\nHybrid misses at rank 5:\n{}", misses.join("\n"));
    } else if !misses.is_empty() {
        println!("\n{} hybrid misses at rank 5 (use --show-misses)", misses.len());
    }

    if let Some(path) = &args.report {
        let mut modes_json = serde_json::Map::new();
        for &mode in &modes {
            let mut kinds = serde_json::Map::new();
            for k in [Kind::Keyword, Kind::Paraphrase, Kind::Numeric, Kind::CrossLingual] {
                if let Some(t) = tallies.get(&(mode, k.name())) {
                    kinds.insert(k.name().into(), t.json());
                }
            }
            modes_json.insert(mode.name().into(), serde_json::json!({"overall": overall[&mode].json(), "by_kind": kinds,
                "mean_latency_ms": latency[&mode].iter().sum::<f64>() / latency[&mode].len() as f64}));
        }
        let report = serde_json::json!({
            "questions": questions.len(), "answerable": answerable, "chunks": stats.chunks,
            "build_seconds": build_time.as_secs_f64(), "embedding": embedder.as_ref().map(|e| e.info().model),
            "embedding_revision": embedder.as_ref().map(|e| e.info().revision), "k": args.k, "modes": modes_json,
        });
        std::fs::create_dir_all(path.parent().unwrap_or(std::path::Path::new(".")))?;
        std::fs::write(path, serde_json::to_vec_pretty(&report)?)?;
        let qs: String = questions
            .iter()
            .map(|q| serde_json::json!({"id": q.id, "kind": q.kind.name(), "question": q.text, "file": q.file, "answer": q.answer, "anchor": q.anchor}).to_string() + "\n")
            .collect();
        std::fs::write(path.with_file_name("questions.jsonl"), qs)?;
        println!("\nReport: {}", path.display());
    }
    Ok(())
}

fn answer_is_correct(q: &Question, text: &str) -> bool {
    let Some(expected) = &q.answer else { return false };
    let (t, e) = (text.to_lowercase(), expected.to_lowercase());
    if t.contains(&e) {
        return true;
    }
    // Numeric answers: every number in the expected string appears in the reply.
    let (en, tn) = (numbers(&e), numbers(&t));
    if !en.is_empty() {
        // keep any non-numeric key words from the expected answer too (e.g. "weeks")
        let words: Vec<&str> = e.split(|c: char| !c.is_alphabetic()).filter(|w| w.len() > 3).collect();
        return en.iter().all(|n| tn.contains(n)) && (words.is_empty() || words.iter().any(|w| t.contains(w)) || en.len() == tn.len());
    }
    // Text answers: all significant words appear.
    let words: Vec<&str> = e.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 3).collect();
    !words.is_empty() && words.iter().all(|w| t.contains(w))
}

fn answer_eval(
    args: &Args,
    questions: &[Question],
    cat: &Catalog,
    searcher: Option<&VectorSearcher<'_>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let http = HttpGenerator::ollama(&args.model);
    let native: Option<Box<dyn knowzip_knowledge::Generator>> = match &args.gguf {
        #[cfg(feature = "llama")]
        Some(p) => Some(Box::new(knowzip_inference::LlamaGenerator::load(p, knowzip_inference::LlamaOptions::default())?)),
        #[cfg(not(feature = "llama"))]
        Some(_) => return Err("this build has no native backend; rebuild with --features metal".into()),
        None => None,
    };
    if native.is_none() && !http.is_available() {
        return Err("no local model server: start Ollama (`ollama serve`) and pull the model, or pass --gguf".into());
    }
    let generator: &dyn knowzip_knowledge::Generator = match &native {
        Some(n) => n.as_ref(),
        None => &http,
    };
    let style = if args.prompt == "direct" { knowzip_answer::PromptStyle::Direct } else { knowzip_answer::PromptStyle::Strict };
    let opts = AskOptions { force_llm: true, max_sources: args.max_sources, prompt: style, neighbor_radius: args.radius, ..Default::default() };
    let n = if args.answer_limit == 0 { questions.len() } else { args.answer_limit.min(questions.len()) };
    println!("\nAnswer evaluation: {} on {n} questions (prompt {}, radius {}, up to {} sources)", args.model, args.prompt, args.radius, args.max_sources.map_or("plan default".to_string(), |m| m.to_string()));
    let (mut correct, mut wrong_abstain, mut wrong_answer, mut answerable) = (0, 0, 0, 0);
    let (mut unans, mut unans_abstained, mut unans_confident) = (0, 0, 0);
    let mut by_level: BTreeMap<(bool, u8), usize> = BTreeMap::new();
    let (mut ttft, mut total_ms) = (vec![], vec![]);
    let (mut cit_total, mut cit_valid) = (0, 0);
    // (answerable, correct, flagged Weak-or-lower) for questions the archive answers consistently vs. with conflicting statements
    let (mut plain, mut conflicted) = ((0usize, 0usize, 0usize), (0usize, 0usize, 0usize));
    let mut bad = vec![];
    for q in questions.iter().take(n) {
        let ans = ask(cat, searcher, Some(generator), &q.text, &opts, &mut |_| true)?;
        let level = ans.evidence.level;
        if let Some(t) = ans.timings.first_token_ms {
            ttft.push(t);
        }
        total_ms.push(ans.timings.generate_ms);
        if let Some(v) = &ans.validation {
            cit_total += v.total_citations;
            cit_valid += v.valid_citations;
        }
        if q.kind == Kind::Unanswerable {
            unans += 1;
            unans_abstained += usize::from(ans.abstained);
            unans_confident += usize::from(!ans.abstained && level >= Level::Moderate);
            if !ans.abstained {
                bad.push(format!("  #{:<3} [unanswerable] {}\n       answered ({}): {}", q.id, q.text, level.label(), ans.raw.replace('\n', " ")));
            }
            continue;
        }
        answerable += 1;
        let ok = !ans.abstained && answer_is_correct(q, &ans.raw);
        let has_conflict = !competing_facts(cat, &q.text)?.is_empty();
        let g = if has_conflict { &mut conflicted } else { &mut plain };
        g.0 += 1;
        g.1 += usize::from(ok);
        g.2 += usize::from(level <= Level::Weak);
        correct += usize::from(ok);
        wrong_abstain += usize::from(ans.abstained);
        wrong_answer += usize::from(!ans.abstained && !ok);
        *by_level.entry((ok, level as u8)).or_default() += 1;
        if !ok {
            bad.push(format!("  #{:<3} [{}] {}\n       want {:?}; got ({}): {}", q.id, q.kind.name(), q.text, q.answer.as_deref().unwrap_or(""), level.label(), ans.raw.replace('\n', " ").chars().take(160).collect::<String>()));
        }
    }
    let pct = |a: usize, b: usize| 100.0 * a as f64 / b.max(1) as f64;
    println!("  correct:            {correct}/{answerable} ({:.1}%)", pct(correct, answerable));
    println!("  wrongly abstained:  {wrong_abstain} ({:.1}%)", pct(wrong_abstain, answerable));
    println!("  wrong answers:      {wrong_answer} ({:.1}%)", pct(wrong_answer, answerable));
    println!("  unanswerable:       {unans_abstained}/{unans} abstained; {unans_confident} answered with evidence >= Moderate");
    println!("  questions whose entity the archive describes consistently: {} -> {} correct ({:.0}%), {} rated Weak or lower", plain.0, plain.1, pct(plain.1, plain.0), plain.2);
    println!("  questions where the archive contradicts itself:            {} -> {} correct ({:.0}%), {} rated Weak or lower ({:.0}%)", conflicted.0, conflicted.1, pct(conflicted.1, conflicted.0), conflicted.2, pct(conflicted.2, conflicted.0));
    println!("  citations verified: {cit_valid}/{cit_total} ({:.1}%)", pct(cit_valid, cit_total));
    println!("  evidence level vs correctness (answerable questions):");
    for (label, lv) in [("Strong", Level::Strong), ("Moderate", Level::Moderate), ("Weak", Level::Weak), ("Insufficient", Level::Insufficient)] {
        let (right, wrong) = (by_level.get(&(true, lv as u8)).copied().unwrap_or(0), by_level.get(&(false, lv as u8)).copied().unwrap_or(0));
        if right + wrong > 0 {
            println!("    {label:<13} correct {right:>3}, incorrect {wrong:>3}  ({:.0}% correct)", pct(right, right + wrong));
        }
    }
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
    println!("  latency: first token mean {:.0} ms, full answer mean {:.0} ms", mean(&ttft), mean(&total_ms));
    if !bad.is_empty() {
        println!("\nFailures:\n{}", bad.join("\n"));
    }
    Ok(())
}
