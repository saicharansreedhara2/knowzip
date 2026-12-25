//! Time must grow roughly linearly with input size: a quadratic path is a
//! denial-of-service even when each individual input looks small.
mod common;
use std::time::Instant;

use knowzip_extractor::{Outcome, Registry};
use knowzip_indexer::{chunk_text, extract_mentions, extract_relations, ChunkConfig};

fn pipeline_seconds(name: &str, bytes: &[u8]) -> f64 {
    let t = Instant::now();
    if let Outcome::Extracted { segments, .. } = Registry::default().extract(name, bytes) {
        for s in &segments {
            for c in chunk_text(&s.text, &ChunkConfig::default()) {
                let m = extract_mentions(&c.text);
                let _ = extract_relations(&c.text, s.heading.as_deref(), &m);
            }
        }
    }
    t.elapsed().as_secs_f64()
}

#[test]
fn processing_time_grows_linearly_with_input_size() {
    type Make = Box<dyn Fn(usize) -> Vec<u8>>;
    let cases: Vec<(&str, Make)> = vec![
        ("rows.csv", Box::new(|n| "k,v\n".to_string().into_bytes().into_iter().chain("1,2\n".repeat(n).into_bytes()).collect())),
        ("prose.txt", Box::new(|n| "The quick brown fox, Priya Raman, jumps over 14 March 2026 for $5. ".repeat(n / 4).into_bytes())),
        ("lines.txt", Box::new(|n| "x\n\n".repeat(n).into_bytes())),
        ("many.md", Box::new(|n| "# h\ntext\n".repeat(n / 2).into_bytes())),
        ("flat.html", Box::new(|n| format!("<body>{}</body>", "<p>hello <b>w</b></p>".repeat(n / 8)).into_bytes())),
        ("flat.xml", Box::new(|n| format!("<r>{}</r>", "<a k=\"v\">x</a>".repeat(n / 4)).into_bytes())),
        ("a.json", Box::new(|n| format!("[{}]", (0..n / 8).map(|i| format!("{{\"a\":{i}}}")).collect::<Vec<_>>().join(",")).into_bytes())),
    ];
    let mut report = Vec::new();
    for (name, make) in &cases {
        let (small, big) = (40_000, 320_000);
        let t1 = pipeline_seconds(name, &make(small)).max(0.005);
        let t2 = pipeline_seconds(name, &make(big));
        let ratio = t2 / t1;
        eprintln!("{name:<10} n={small}: {t1:>6.2}s   n={big}: {t2:>6.2}s   8x input -> {ratio:>5.1}x time");
        report.push((*name, ratio));
    }
    // 8x the input should cost about 8x; allow generous noise, fail on quadratic (64x).
    for (name, ratio) in report {
        assert!(ratio < 25.0, "{name}: 8x the input took {ratio:.0}x the time (super-linear)");
    }
}
