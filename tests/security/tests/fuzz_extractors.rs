mod common;
use std::time::Duration;

use common::*;
use knowzip_extractor::{Outcome, Registry};
use knowzip_indexer::{chunk_text, extract_mentions, extract_relations, summarize, ChunkConfig};

fn hash(s: &str) -> u64 {
    s.bytes().fold(1469598103934665603u64, |h, b| (h ^ b as u64).wrapping_mul(1099511628211))
}

/// Everything downstream of extraction must hold its invariants on whatever
/// text a hostile file produced.
fn check_downstream(segments: &[knowzip_extractor::Segment], what: &str, failures: &mut Vec<String>) {
    let cfg = ChunkConfig::default();
    for seg in segments {
        for c in chunk_text(&seg.text, &cfg) {
            if seg.text.get(c.byte_start..c.byte_end) != Some(c.text.as_str()) {
                failures.push(format!("CHUNK SLICE MISMATCH {what}"));
                return;
            }
            let ms = extract_mentions(&c.text);
            for m in &ms {
                if c.text.get(m.start..m.end) != Some(m.value.as_str()) && c.text.get(m.start..m.end).map(str::trim) != Some(m.value.as_str()) {
                    failures.push(format!("MENTION OFFSET MISMATCH {what}: {m:?}"));
                    return;
                }
            }
            let _ = extract_relations(&c.text, seg.heading.as_deref(), &ms);
        }
    }
    let pairs: Vec<(Option<String>, String)> = segments.iter().map(|s| (s.heading.clone(), s.text.clone())).collect();
    let _ = summarize("x.bin", "text", &pairs);
}

#[test]
fn extractors_survive_mutated_files() {
    let reg = Registry::default();
    let seeds = seeds();
    let all: Vec<Vec<u8>> = seeds.iter().map(|s| s.1.clone()).collect();
    let n = iterations(300);
    let wd = Watchdog::start(Duration::from_secs(120));
    let mut failures: Vec<String> = Vec::new();
    let mut slowest = (Duration::ZERO, String::new());
    let (mut ok, mut failed_cleanly, mut total) = (0usize, 0usize, 0usize);

    // The unmutated seeds must extract, otherwise the fuzzing proves nothing.
    for (name, seed) in &seeds {
        let o = reg.extract_unguarded(name, seed);
        assert!(matches!(o, Outcome::Extracted { ref segments, .. } if !segments.is_empty()), "seed {name} must extract, got {o:?}");
    }
    for (name, seed) in &seeds {
        for i in 0..n {
            let mut rng = Rng::new(hash(name).wrapping_add(i as u64));
            let input = mutate(seed, &all, &mut rng);
            let label = format!("{name} #{i}");
            wd.begin(label.clone());
            let r = guarded(|| reg.extract_unguarded(name, &input));
            wd.end();
            total += 1;
            if r.elapsed > slowest.0 {
                slowest = (r.elapsed, label.clone());
            }
            if let Some(p) = r.panic {
                failures.push(format!("PANIC {label}: {p} (input saved: {})", save_failure(&format!("{name}-{i}.bin"), &input)));
                continue;
            }
            if r.elapsed > Duration::from_secs(10) {
                failures.push(format!("SLOW {label}: {:?} (saved: {})", r.elapsed, save_failure(&format!("{name}-{i}.bin"), &input)));
            }
            match r.value.unwrap() {
                Outcome::Extracted { segments, .. } => {
                    ok += 1;
                    let out: usize = segments.iter().map(|s| s.text.len()).sum();
                    if out > input.len() * 200 + (1 << 20) {
                        failures.push(format!("AMPLIFICATION {label}: {} input bytes became {out} text bytes", input.len()));
                    }
                    let d = guarded(|| {
                        let mut f = Vec::new();
                        check_downstream(&segments, &label, &mut f);
                        f
                    });
                    match d.panic {
                        Some(p) => failures.push(format!("DOWNSTREAM PANIC {label}: {p} (saved: {})", save_failure(&format!("{name}-{i}.bin"), &input))),
                        None => failures.extend(d.value.unwrap()),
                    }
                }
                Outcome::Failed { .. } | Outcome::Unsupported(_) => failed_cleanly += 1,
            }
        }
    }
    eprintln!("extractor fuzz: {total} cases, {ok} extracted, {failed_cleanly} rejected cleanly, slowest {:?} ({})", slowest.0, slowest.1);
    restore_hook();
    for f in failures.iter().take(25) {
        eprintln!("{f}");
    }
    assert!(failures.is_empty(), "{} problem(s):\n{}", failures.len(), failures.iter().take(25).cloned().collect::<Vec<_>>().join("\n"));
}

#[test]
fn office_xml_parsers_survive_corrupted_contents() {
    let reg = Registry::default();
    let seeds: Vec<(&'static str, Vec<u8>)> = seeds().into_iter().filter(|(n, _)| n.ends_with(".docx") || n.ends_with(".pptx") || n.ends_with(".xlsx")).collect();
    let others: Vec<Vec<u8>> = seeds.iter().map(|s| s.1.clone()).collect();
    let n = iterations(300) * 3;
    let wd = Watchdog::start(Duration::from_secs(120));
    let mut failures: Vec<String> = Vec::new();
    let (mut total, mut extracted) = (0, 0);
    for (name, seed) in &seeds {
        for i in 0..n {
            let mut rng = Rng::new(hash(name).wrapping_add(0xABCD + i as u64));
            let Some(input) = mutate_zip_contents(seed, &others, &mut rng) else { continue };
            let label = format!("{name} (xml) #{i}");
            wd.begin(label.clone());
            let r = guarded(|| reg.extract_unguarded(name, &input));
            wd.end();
            total += 1;
            if let Some(p) = r.panic {
                failures.push(format!("PANIC {label}: {p} (saved: {})", save_failure(&format!("{name}-xml-{i}.bin"), &input)));
                continue;
            }
            if r.elapsed > Duration::from_secs(10) {
                failures.push(format!("SLOW {label}: {:?}", r.elapsed));
            }
            if let Some(Outcome::Extracted { segments, .. }) = r.value {
                extracted += 1;
                let out: usize = segments.iter().map(|s| s.text.len()).sum();
                if out > input.len() * 200 + (1 << 20) {
                    failures.push(format!("AMPLIFICATION {label}: {} -> {out}", input.len()));
                }
            }
        }
    }
    eprintln!("office xml fuzz: {total} cases, {extracted} still extracted");
    restore_hook();
    for f in failures.iter().take(25) {
        eprintln!("{f}");
    }
    assert!(failures.is_empty(), "{} problem(s)", failures.len());
}
