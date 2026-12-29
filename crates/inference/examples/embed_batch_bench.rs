//! Speed and vector drift of batched embedding versus one text at a time.
//! `cargo run --release -p knowzip-inference --example embed_batch_bench -- <model dir> <text file> <passages> <batch sizes, e.g. 1,4,8,16> [sort]`
use std::time::Instant;

use knowzip_inference::{E5Embedder, E5Options};
use knowzip_knowledge::Embedder;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let n: usize = a[3].parse().unwrap();
    let text = std::fs::read_to_string(&a[2]).unwrap();
    // Passages of roughly the size the indexer makes: whole lines grouped to ~700-1500 characters.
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
    let sort = a.get(5).is_some_and(|s| s == "sort");
    let mut order: Vec<usize> = (0..texts.len()).collect();
    if sort {
        order.sort_by_key(|&i| texts[i].len());
    }
    let refs: Vec<&str> = order.iter().map(|&i| texts[i].as_str()).collect();
    let mut base: Option<Vec<Vec<f32>>> = None;
    for b in a[4].split(',').map(|x| x.parse::<usize>().unwrap()) {
        let emb = E5Embedder::load_with(a[1].as_ref(), E5Options::default()).unwrap().with_batch_size(b);
        emb.embed_passages(&refs[..4.min(refs.len())]).unwrap();
        let t = Instant::now();
        let v = emb.embed_passages(&refs).unwrap();
        let s = t.elapsed().as_secs_f64();
        let drift = match &base {
            None => String::from("(reference)"),
            Some(r) => {
                let cos: Vec<f32> = v.iter().zip(r).map(|(x, y)| x.iter().zip(y).map(|(p, q)| p * q).sum()).collect();
                format!("min cosine {:.5}, mean {:.5}", cos.iter().cloned().fold(1.0, f32::min), cos.iter().sum::<f32>() / cos.len() as f32)
            }
        };
        println!("batch={b:<3} {:>6.1} passages/s  {drift}", refs.len() as f64 / s);
        if base.is_none() {
            base = Some(v);
        }
    }
}
