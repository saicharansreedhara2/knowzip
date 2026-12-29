//! Several model copies embedding different passages at once (one text per forward pass, so vectors are unchanged).
//! `cargo run --release -p knowzip-inference --example embed_parallel_bench -- <model dir> <text file> <passages> <workers> <threads per worker>`
use std::time::Instant;

use knowzip_inference::{E5Embedder, E5Options};
use knowzip_knowledge::Embedder;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let n: usize = a[3].parse().unwrap();
    let workers: usize = a[4].parse().unwrap();
    let threads: usize = a[5].parse().unwrap();
    let text = std::fs::read_to_string(&a[2]).unwrap();
    let mut texts: Vec<String> = Vec::new();
    let mut cur = String::new();
    for line in text.lines() {
        cur.push_str(line);
        cur.push(' ');
        if cur.len() > 700 {
            texts.push(std::mem::take(&mut cur));
        }
    }
    texts.truncate(n);
    let embs: Vec<E5Embedder> = (0..workers).map(|_| E5Embedder::load_with(a[1].as_ref(), E5Options { threads: Some(threads), accel: if std::env::var_os("KZ_COREML").is_some() { knowzip_inference::EmbedAccel::CoreMl } else { Default::default() }, coreml_cache: Some(std::env::temp_dir().join("kz-cm-cache")), ..Default::default() }).unwrap()).collect();
    for e in &embs {
        e.embed_passages(&[texts[0].as_str(), texts[1].as_str()]).unwrap();
    }
    let t = Instant::now();
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for e in &embs {
            let (texts, next) = (&texts, &next);
            s.spawn(move || loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if i >= texts.len() {
                    break;
                }
                e.embed_passages(&[texts[i].as_str()]).unwrap();
            });
        }
    });
    let secs = t.elapsed().as_secs_f64();
    println!("workers={workers} threads/worker={threads}  {:.1} passages/s", texts.len() as f64 / secs);
}
