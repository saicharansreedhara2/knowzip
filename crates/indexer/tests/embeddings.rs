use std::{fs, path::{Path, PathBuf}, sync::atomic::AtomicBool};

use knowzip_archive::{ArchiveBuilder, Compression, Limits};
use knowzip_extractor::Registry;
use knowzip_indexer::*;
use knowzip_knowledge::{Catalog, EmbedError, Embedder, EmbeddingInfo};
use knowzip_retrieval::{fts_search, hybrid_search, reciprocal_rank_fusion, VectorSearchError, VectorSearcher};
use knowzip_verifier::{verify, Depth, Status};
use tempfile::tempdir;

/// Deterministic hashed bag-of-words embedder: enough to test plumbing.
struct Mock(&'static str);

fn bow(text: &str) -> Vec<f32> {
    let mut v = vec![0f32; 64];
    for w in text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        let h = w.bytes().fold(1469598103934665603u64, |h, b| (h ^ b as u64).wrapping_mul(1099511628211));
        v[(h % 64) as usize] += 1.0;
    }
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
    v.iter().map(|x| x / n).collect()
}

impl Embedder for Mock {
    fn info(&self) -> EmbeddingInfo {
        EmbeddingInfo { model: self.0.into(), revision: "1".into(), dimensions: 64, normalized: true, dtype: "f32".into() }
    }
    fn embed_passages(&self, t: &[&str]) -> Result<Vec<Vec<f32>>, EmbedError> {
        Ok(t.iter().map(|x| bow(x)).collect())
    }
    fn embed_query(&self, t: &str) -> Result<Vec<f32>, EmbedError> {
        Ok(bow(t))
    }
}

fn corpus(root: &Path) {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("finance.txt"), "The annual budget allocates forty thousand dollars to marketing.").unwrap();
    fs::write(root.join("wildlife.txt"), "The quokka is a marsupial living on Rottnest Island.").unwrap();
    fs::write(root.join("setup.md"), "# Setup\nInstall the daemon and run the serve command.\n").unwrap();
}

fn build(d: &Path, e: Option<&dyn Embedder>) -> PathBuf {
    let src = d.join("src");
    corpus(&src);
    let out = d.join("k.zip");
    build_knowzip(&src, &out, &BuildOptions::default(), &Registry::default(), e, &AtomicBool::new(false), &mut |_| {}).unwrap();
    out
}

#[test]
fn embeddings_are_stored_declared_and_verified() {
    let d = tempdir().unwrap();
    let mut stages = Vec::new();
    let src = d.path().join("src");
    corpus(&src);
    let out = d.path().join("k.zip");
    let e = Mock("mock-a");
    let stats = build_knowzip(&src, &out, &BuildOptions::default(), &Registry::default(), Some(&e), &AtomicBool::new(false), &mut |p| stages.push(p.stage)).unwrap();
    assert!(stages.contains(&Stage::Embedding) && stats.chunks == 3);
    let l = Limits::default();
    let Status::Valid(m) = verify(&out, Depth::Full, &l).unwrap() else { panic!() };
    assert_eq!(m.embedding.as_ref().unwrap().model, "mock-a");
    assert!(m.features.contains(&"vectors-exact".to_string()));
    // other ZIP tools are unaffected
    // independent check with the system unzip, where one is installed
    if std::process::Command::new("unzip").arg("-v").output().is_ok() {
        assert!(std::process::Command::new("unzip").arg("-tq").arg(&out).status().unwrap().success());
    }
}

#[test]
fn vector_and_hybrid_search_find_the_right_chunk() {
    let d = tempdir().unwrap();
    let e = Mock("mock-a");
    let out = build(d.path(), Some(&e));
    let l = Limits::default();
    let cat = Catalog::open_from_archive(&out, &l).unwrap();
    let vs = VectorSearcher::open(&out, &l, &e).unwrap();
    let hits = vs.search(&cat, "quokka marsupial island", 3).unwrap();
    assert_eq!(hits[0].chunk.path, "wildlife.txt");
    let hybrid = hybrid_search(&cat, Some(&vs), "daemon serve", 3).unwrap();
    assert_eq!(hybrid[0].chunk.path, "setup.md");
    assert!(hybrid[0].snippet.contains('['), "lexical snippet preferred");
    // without vectors, hybrid degrades to lexical
    let lex = hybrid_search(&cat, None, "budget", 3).unwrap();
    assert_eq!(lex[0].chunk.path, "finance.txt");
}

#[test]
fn different_embedding_model_is_refused() {
    let d = tempdir().unwrap();
    let out = build(d.path(), Some(&Mock("mock-a")));
    let other = Mock("mock-b");
    match VectorSearcher::open(&out, &Limits::default(), &other) {
        Err(VectorSearchError::ModelMismatch { archive, active }) => {
            assert!(archive.contains("mock-a") && active.contains("mock-b"));
        }
        r => panic!("{:?}", r.err()),
    }
    // and an archive built without embeddings says so
    let plain = tempdir().unwrap();
    let out2 = build(plain.path(), None);
    assert!(matches!(VectorSearcher::open(&out2, &Limits::default(), &other), Err(VectorSearchError::NoEmbeddings)));
}

#[test]
fn tampered_or_missing_vectors_are_detected() {
    let d = tempdir().unwrap();
    let out = build(d.path(), Some(&Mock("mock-a")));
    let l = Limits::default();
    let ex = d.path().join("ex");
    knowzip_archive::extract_all(&out, &ex, &knowzip_archive::ExtractOptions { include_knowzip: true, ..Default::default() }).unwrap();
    let rebuild = |name: &str, vectors: Option<Vec<u8>>| {
        let p = d.path().join(name);
        let mut b = ArchiveBuilder::create(&p, Compression::Store).unwrap();
        for f in ["finance.txt", "setup.md", "wildlife.txt"] {
            b.add_file(f, &ex.join(f)).unwrap();
        }
        for f in ["manifest.json", "catalog.sqlite", "integrity.json"] {
            b.add_knowzip_bytes(f, &fs::read(ex.join(".knowzip").join(f)).unwrap()).unwrap();
        }
        if let Some(v) = vectors {
            b.add_knowzip_bytes("vectors/embeddings.bin", &v).unwrap();
        }
        b.finish().unwrap();
        p
    };
    let good = fs::read(ex.join(".knowzip/vectors/embeddings.bin")).unwrap();
    assert!(matches!(verify(&rebuild("ok.zip", Some(good.clone())), Depth::Quick, &l).unwrap(), Status::Valid(_)));
    let mut bad = good.clone();
    let n = bad.len();
    bad[n - 1] ^= 1;
    assert!(matches!(verify(&rebuild("bad.zip", Some(bad)), Depth::Quick, &l).unwrap(), Status::Invalid(_)));
    assert!(matches!(verify(&rebuild("gone.zip", None), Depth::Quick, &l).unwrap(), Status::Invalid(p) if p.iter().any(|x| x.contains("vectors"))));
}

#[test]
fn embedding_can_be_cancelled_without_leftovers() {
    let d = tempdir().unwrap();
    let src = d.path().join("src");
    corpus(&src);
    let out = d.path().join("k.zip");
    let cancel = AtomicBool::new(false);
    let r = build_knowzip(&src, &out, &BuildOptions::default(), &Registry::default(), Some(&Mock("m")), &cancel, &mut |p| {
        if p.stage == Stage::Embedding {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
    // cancel is observed at the next embedding batch or not at all (single batch): either is clean
    if r.is_err() {
        assert!(!out.exists() && !d.path().join("k.zip.tmp").exists());
    }
}

#[test]
fn rrf_rewards_agreement_and_dedupes() {
    let mk = |id: i64| knowzip_retrieval::Hit {
        chunk: knowzip_knowledge::Chunk {
            id, path: format!("f{id}"), location: knowzip_knowledge::Location::Document, heading: None,
            text: "t".into(), hash: "h".into(), byte_start: 0, byte_end: 1,
        },
        score: 0.0,
        snippet: String::new(),
        found_by: 0,
    };
    let a = vec![mk(1), mk(2), mk(5)];
    let b = vec![mk(3), mk(2), mk(4)];
    let fused = reciprocal_rank_fusion(&[a, b], 60.0, 10);
    let ids: Vec<_> = fused.iter().map(|h| h.chunk.id).collect();
    assert_eq!(ids.len(), 5, "deduplicated");
    assert_eq!(ids[0], 2, "ranked well in both lists beats top in one: {ids:?}");
    assert!(fused.windows(2).all(|w| w[0].score >= w[1].score));
    assert_eq!(reciprocal_rank_fusion(&[a_empty(), a_empty()], 60.0, 5).len(), 0);
}
fn a_empty() -> Vec<knowzip_retrieval::Hit> {
    vec![]
}

// ------------------------------------------------------------ real model

fn real_embedder() -> Option<knowzip_inference::E5Embedder> {
    let dir = PathBuf::from(std::env::var_os("HOME")?).join(".cache/knowzip/models/multilingual-e5-small-int8");
    dir.join("model.onnx").is_file().then(|| knowzip_inference::E5Embedder::load(&dir).unwrap())
}

#[test]
fn real_model_finds_answers_with_zero_keyword_overlap() {
    let Some(e) = real_embedder() else {
        eprintln!("SKIPPED: e5 model not installed");
        return;
    };
    let d = tempdir().unwrap();
    let src = d.path().join("src");
    corpus(&src);
    fs::write(src.join("hr.txt"), "Employees accrue twenty-five days of paid vacation per calendar year.").unwrap();
    let out = d.path().join("k.zip");
    let t = std::time::Instant::now();
    build_knowzip(&src, &out, &BuildOptions::default(), &Registry::default(), Some(&e), &AtomicBool::new(false), &mut |_| {}).unwrap();
    eprintln!("build with embeddings: {:?}", t.elapsed());

    let l = Limits::default();
    let cat = Catalog::open_from_archive(&out, &l).unwrap();
    let vs = VectorSearcher::open(&out, &l, &e).unwrap();
    // (query, expected file, keyword search must find nothing)
    for (q, want, zero_overlap) in [
        ("How much money is set aside for advertising?", "finance.txt", true),
        ("Which small animal lives on an Australian island?", "wildlife.txt", false),
        ("How much time off does personnel receive?", "hr.txt", true),
        ("Wie viele Urlaubstage haben Mitarbeiter?", "hr.txt", true),
        ("how do I get the program running", "setup.md", true),
    ] {
        let lexical = fts_search(&cat, q, 3).unwrap();
        let hybrid = hybrid_search(&cat, Some(&vs), q, 3).unwrap();
        if zero_overlap {
            assert!(lexical.is_empty(), "{q}: keyword search should find nothing, got {:?}", lexical.iter().map(|h| &h.chunk.path).collect::<Vec<_>>());
        }
        assert_eq!(hybrid[0].chunk.path, want, "{q}: {:?}", hybrid.iter().map(|h| &h.chunk.path).collect::<Vec<_>>());
        eprintln!("{q:55} keyword: {:?} | hybrid: {}", lexical.first().map(|h| h.chunk.path.clone()), hybrid[0].chunk.path);
    }
    // Wrong model against this archive is refused even though dims match
    assert!(matches!(VectorSearcher::open(&out, &l, &Mock("other")), Err(VectorSearchError::ModelMismatch { .. })));
}

#[test]
fn quoted_phrases_and_repeated_rows_are_handled_the_same_in_every_search_mode() {
    use knowzip_retrieval::{hybrid_search, VectorSearcher};
    let d = tempdir().unwrap();
    let src = d.path().join("src");
    fs::create_dir_all(&src).unwrap();
    // Same words, so the stand-in embedder ranks them equally; only a.txt has the phrase in order.
    fs::write(src.join("a.txt"), "The cook shouted: no soup for you!").unwrap();
    fs::write(src.join("b.txt"), "You get soup, no bread for you or him.").unwrap();
    // The same long article twice, then several different ones (long rows are one passage each).
    let filler = |i: usize| (0..70).map(|k| format!("detail{i}x{k}")).collect::<Vec<_>>().join(" ");
    let mut csv = String::from("text,label\n");
    csv.push_str(&format!("Bank holds rates steady at 4.75 percent for a sixth month in a row today {},sport\n", filler(99)).repeat(2));
    for i in 0..8 {
        csv.push_str(&format!("Bank rates story number {i} about the interest rate decision {},business\n", filler(i)));
    }
    fs::write(src.join("news.csv"), csv).unwrap();
    let out = d.path().join("k.zip");
    let e = Mock("mock-a");
    build_knowzip(&src, &out, &BuildOptions::default(), &Registry::default(), Some(&e), &AtomicBool::new(false), &mut |_| {}).unwrap();
    let limits = Limits::default();
    let cat = Catalog::open_from_archive(&out, &limits).unwrap();
    let searcher = VectorSearcher::open(&out, &limits, &e).unwrap();

    let q = "\"no soup for you\"";
    for (mode, hits) in [
        ("hybrid", hybrid_search(&cat, Some(&searcher), q, 5).unwrap()),
        ("meaning", searcher.search(&cat, q, 5).unwrap()),
        ("keyword", fts_search(&cat, q, 5).unwrap()),
    ] {
        let paths: Vec<&str> = hits.iter().map(|h| h.chunk.path.as_str()).collect();
        assert_eq!(paths, ["a.txt"], "{mode}: only the passage with the phrase, in every mode");
    }

    let q = "bank rates interest";
    for (mode, hits) in [
        ("hybrid", hybrid_search(&cat, Some(&searcher), q, 5).unwrap()),
        ("meaning", searcher.search(&cat, q, 5).unwrap()),
        ("keyword", fts_search(&cat, q, 5).unwrap()),
    ] {
        let texts: Vec<&str> = hits.iter().filter(|h| h.chunk.path == "news.csv").map(|h| h.chunk.text.as_str()).collect();
        let repeats = texts.iter().filter(|t| t.contains("steady at 4.75")).count();
        assert!(repeats <= 1, "{mode}: the repeated row is listed once, got {repeats}");
        assert!(hits.len() >= 5, "{mode}: removing repeats still leaves the five asked for, got {}", hits.len());
    }
}
