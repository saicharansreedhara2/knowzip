#![cfg(feature = "llama")]

use std::{path::PathBuf, time::Instant};

use knowzip_inference::{LlamaGenerator, LlamaOptions};
use knowzip_knowledge::{GenerateRequest, Generator};

/// A small GGUF to test with: `$KNOWZIP_TEST_GGUF`, else the qwen3:0.6b blob
/// that Ollama already holds (read only), else skip.
fn model_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("KNOWZIP_TEST_GGUF") {
        return Some(PathBuf::from(p));
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let manifest = std::fs::read(home.join(".ollama/models/manifests/registry.ollama.ai/library/qwen3/0.6b")).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&manifest).ok()?;
    let digest = v["layers"].as_array()?.iter().find(|l| l["mediaType"].as_str().is_some_and(|m| m.ends_with("image.model")))?["digest"].as_str()?.replace(':', "-");
    Some(home.join(".ollama/models/blobs").join(digest)).filter(|p| p.is_file())
}

fn req(user: &str, max_tokens: usize) -> GenerateRequest {
    GenerateRequest { system: "Answer briefly using only the sources.".into(), user: user.into(), max_tokens, ..Default::default() }
}

#[test]
fn generates_streams_cancels_and_is_deterministic() {
    let Some(path) = model_path() else {
        eprintln!("SKIPPED: no GGUF model available");
        return;
    };
    let t = Instant::now();
    let g = LlamaGenerator::load(&path, LlamaOptions::default()).unwrap();
    eprintln!("load {:?}, id {}", t.elapsed(), g.model_id());
    let prompt = "SOURCES\n[S1] Full-time staff receive 27 days of annual leave.\nQUESTION: How many days of annual leave do staff receive? Cite like [S1].\nANSWER:";

    let (mut streamed, mut pieces) = (String::new(), 0);
    let t = Instant::now();
    let a = g.generate(&req(prompt, 60), &mut |p| { streamed.push_str(p); pieces += 1; true }).unwrap();
    eprintln!("generated {} pieces in {:?}: {a:?}", pieces, t.elapsed());
    assert!(a.contains("27"), "model should read the number from the source: {a:?}");
    assert!(pieces > 1, "output is streamed in pieces");
    assert_eq!(streamed.trim(), a.trim(), "streamed text equals the returned text");
    assert!(!a.contains("<think>") && !a.contains("</think>"), "thinking is suppressed: {a:?}");

    // greedy decoding is deterministic
    let b = g.generate(&req(prompt, 60), &mut |_| true).unwrap();
    assert_eq!(a, b);

    // cancellation stops early and still returns the text so far
    let mut n = 0;
    let c = g.generate(&req("Write a long story about a quokka.", 200), &mut |_| { n += 1; n < 4 }).unwrap();
    assert_eq!(n, 4);
    assert!(c.len() < 200);

    // max_tokens is honoured
    let short = g.generate(&req("Count from 1 to 100 separated by spaces.", 5), &mut |_| true).unwrap();
    assert!(short.split_whitespace().count() <= 12, "{short:?}");

    // multilingual text survives token-by-token UTF-8 reassembly
    let es = g.generate(&req("Translate to Spanish: The leave policy gives 22 days of vacation.", 40), &mut |_| true).unwrap();
    assert!(!es.contains('\u{fffd}'), "{es:?}");
}

#[test]
fn errors_are_clear() {
    let Some(path) = model_path() else { return };
    assert!(LlamaGenerator::load(std::path::Path::new("/nonexistent/model.gguf"), LlamaOptions::default()).is_err());
    let g = LlamaGenerator::load(&path, LlamaOptions { max_context: 512, ..Default::default() }).unwrap();
    let huge = "word ".repeat(5000);
    let e = g.generate(&req(&huge, 10), &mut |_| true).unwrap_err();
    assert!(e.0.contains("context window"), "{e}");
    // a non-GGUF file is rejected, not crashed on
    let bogus = std::env::temp_dir().join("not-a-model.gguf");
    std::fs::write(&bogus, b"this is not a model").unwrap();
    assert!(LlamaGenerator::load(&bogus, LlamaOptions::default()).is_err());
}
