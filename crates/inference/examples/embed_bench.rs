//! Measures embedding speed for a thread count and spin-wait setting.
//! `cargo run --release -p knowzip-inference --example embed_bench -- <model dir> <text dir> <threads|auto> <spin|nospin> [passages]`
use std::{fs, time::Instant};

use knowzip_inference::{E5Embedder, E5Options};
use knowzip_knowledge::Embedder;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let threads = if a[3] == "auto" { None } else { Some(a[3].parse().unwrap()) };
    let n: usize = a.get(5).map_or(120, |x| x.parse().unwrap());
    let mut texts = Vec::new();
    for e in walk(&a[2]) {
        if let Ok(s) = fs::read_to_string(&e) {
            for c in s.as_bytes().chunks(900) {
                if let Ok(t) = std::str::from_utf8(c) {
                    if t.split_whitespace().count() > 40 {
                        texts.push(t.to_string());
                    }
                }
            }
        }
        if texts.len() >= n {
            break;
        }
    }
    texts.truncate(n);
    let emb = E5Embedder::load_with(a[1].as_ref(), E5Options { threads, spin_wait: a[4] == "spin", accel: if std::env::var_os("KZ_COREML").is_some() { knowzip_inference::EmbedAccel::CoreMl } else { Default::default() }, coreml_cache: Some(std::env::temp_dir().join("kz-coreml-cache")) }).unwrap();
    let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
    emb.embed_passages(&refs[..4]).unwrap(); // warm up
    let t = Instant::now();
    emb.embed_passages(&refs).unwrap();
    let s = t.elapsed().as_secs_f64();
    println!("threads={} {} coreml={} passages={} {:.1}/s", a[3], a[4], std::env::var_os("KZ_COREML").is_some(), refs.len(), refs.len() as f64 / s);
}

fn walk(d: &str) -> Vec<std::path::PathBuf> {
    let mut v = Vec::new();
    let mut stack = vec![std::path::PathBuf::from(d)];
    while let Some(p) = stack.pop() {
        if let Ok(rd) = fs::read_dir(&p) {
            for e in rd.flatten() {
                let q = e.path();
                if q.is_dir() { stack.push(q) } else if q.extension().is_some_and(|x| x == "rs" || x == "md") { v.push(q) }
            }
        }
    }
    v.sort();
    v
}
