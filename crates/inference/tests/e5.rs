use std::path::PathBuf;
use std::time::Instant;

use knowzip_inference::{E5Embedder, E5Options, EmbedAccel};
use knowzip_knowledge::Embedder;

fn model_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("KNOWZIP_E5_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache/knowzip/models/multilingual-e5-small-int8")))?;
    dir.join("model.onnx").is_file().then_some(dir)
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[test]
fn e5_embeddings_are_normalized_consistent_and_semantic() {
    let Some(dir) = model_dir() else {
        eprintln!("SKIPPED: e5 model not installed");
        return;
    };
    let t = Instant::now();
    let e = E5Embedder::load(&dir).unwrap();
    eprintln!("load: {:?}, info: {:?}", t.elapsed(), e.info());
    assert_eq!(e.info().dimensions, 384);

    let passages = [
        "The project budget is 40000 dollars for the year.",
        "The quokka is a small marsupial found on Rottnest Island.",
        "Install the daemon, then run it with the serve flag.",
    ];
    let t = Instant::now();
    let p = e.embed_passages(&passages).unwrap();
    eprintln!("3 passages: {:?}", t.elapsed());
    for v in &p {
        assert_eq!(v.len(), 384);
        assert!((dot(v, v) - 1.0).abs() < 1e-3, "normalized");
    }

    // Semantic ranking, English and cross-lingual
    for (q, want) in [
        ("How much money is allocated?", 0),
        ("What animal lives on the island?", 1),
        ("How do I start the service?", 2),
        ("Wie hoch ist das Budget?", 0),
        ("Quel petit animal vit sur une île ?", 1),
    ] {
        let qv = e.embed_query(q).unwrap();
        let best = (0..3).max_by(|&a, &b| dot(&qv, &p[a]).total_cmp(&dot(&qv, &p[b]))).unwrap();
        assert_eq!(best, want, "query {q:?}");
    }

    // Default batch size 1: a text's vector never depends on its neighbours
    let single = e.embed_passages(&[passages[1]]).unwrap().remove(0);
    assert!(dot(&single, &p[1]) > 0.99999, "batch vs single: {}", dot(&single, &p[1]));
    let reordered = e.embed_passages(&[passages[2], passages[1]]).unwrap();
    assert!(dot(&single, &reordered[1]) > 0.99999);
    // Deterministic
    let again = e.embed_passages(&[passages[1]]).unwrap().remove(0);
    assert!(dot(&single, &again) > 0.9999);
    // Very long input is truncated, not an error
    let long = "word ".repeat(5000);
    assert_eq!(e.embed_passages(&[long.as_str()]).unwrap()[0].len(), 384);
    // Query and passage prefixes differ, so identical text embeds differently
    let q = e.embed_query(passages[0]).unwrap();
    assert!(dot(&q, &p[0]) < 0.9999);
}

#[test]
fn opt_in_batching_is_close_but_not_bit_identical() {
    let Some(dir) = model_dir() else { return };
    let e = E5Embedder::load(&dir).unwrap().with_batch_size(8);
    let (a, b) = ("The quokka is a small marsupial.", "Budget for the year is 40000 dollars.");
    let alone = e.embed_passages(&[a]).unwrap().remove(0);
    let batched = e.embed_passages(&[a, b]).unwrap().remove(0);
    let sim = dot(&alone, &batched);
    assert!(sim > 0.98 && sim <= 1.0001, "batched vs single cosine similarity was {sim}");
}

#[test]
fn missing_model_files_are_reported() {
    let d = std::env::temp_dir().join("knowzip-no-model");
    std::fs::create_dir_all(&d).unwrap();
    assert!(matches!(E5Embedder::load(&d), Err(knowzip_inference::E5Error::MissingFile(_))));
}

#[test]
fn the_model_can_be_freed_and_loaded_again_with_other_thread_settings() {
    // Idle unloading drops the embedder; ONNX Runtime allows only one environment
    // per process, so a second load used to fail with "only one environment is allowed".
    let Some(dir) = model_dir() else { return eprintln!("skipped: embedding model not installed") };
    let texts = ["The quokka lives on Rottnest Island."];
    let a = {
        let e = E5Embedder::load_with(&dir, E5Options { threads: Some(1), ..Default::default() }).unwrap();
        e.embed_passages(&texts).unwrap()
    }; // dropped here
    let e2 = E5Embedder::load_with(&dir, E5Options { threads: Some(2), ..Default::default() }).unwrap();
    let b = e2.embed_passages(&texts).unwrap();
    let cos: f32 = a[0].iter().zip(&b[0]).map(|(x, y)| x * y).sum();
    assert!(cos > 0.999, "thread count must not change the vectors (cosine {cos})");
    let e3 = E5Embedder::load(&dir).unwrap(); // a third, default-configured one alongside
    assert_eq!(e3.embed_passages(&texts).unwrap()[0].len(), a[0].len());
}

#[cfg(target_os = "macos")]
#[test]
fn core_ml_option_loads_and_gives_nearly_the_same_vectors() {
    let Some(dir) = model_dir() else { return eprintln!("skipped: embedding model not installed") };
    let cache = std::env::temp_dir().join("kz-coreml-test-cache");
    let text = ["The quokka lives on Rottnest Island.", "Staff receive 27 days of annual leave."];
    let cpu = E5Embedder::load(&dir).unwrap().embed_passages(&text).unwrap();
    let ml = E5Embedder::load_with(&dir, E5Options { accel: EmbedAccel::CoreMl, coreml_cache: Some(cache), ..Default::default() }).unwrap().embed_passages(&text).unwrap();
    for (a, b) in cpu.iter().zip(&ml) {
        let cos: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
        assert!(cos > 0.98, "Core ML vectors must stay close to the processor's (cosine {cos})");
    }
}

#[test]
fn unavailable_hardware_falls_back_to_the_processor_and_says_so() {
    let Some(dir) = model_dir() else { return eprintln!("skipped: embedding model not installed") };
    for accel in EmbedAccel::ALL {
        let e = E5Embedder::load_with(&dir, E5Options { accel, ..Default::default() }).expect("must load, falling back if needed");
        let used = e.accelerator();
        if accel.is_built_in() {
            // built in: the hardware may or may not exist here, the answer must still be usable
            assert!(used == accel || used == EmbedAccel::Cpu);
        } else {
            assert_eq!(used, EmbedAccel::Cpu, "{accel:?} is not built into this binary");
        }
        assert_eq!(e.embed_passages(&["hello world"]).unwrap()[0].len(), 384);
    }
    assert!(EmbedAccel::Cpu.is_built_in());
}
