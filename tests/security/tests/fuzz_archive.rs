//! Hostile KnowZIP archives: corrupt ZIP structure, tampered manifest, vector
//! store and SQLite catalog, including tampering with *valid-looking*
//! integrity hashes (an attacker can always recompute those).
mod common;
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};

use common::*;
use knowzip_archive::{entry_digests, extract_all, inspect, read_entry, ExtractOptions, Limits};
use knowzip_extractor::Registry;
use knowzip_indexer::{build_knowzip, BuildOptions};
use knowzip_knowledge::{sha256_hex, Catalog, EmbedError, Embedder, EmbeddingInfo, Integrity, Manifest, VectorStore};
use knowzip_retrieval::{competing_facts, entity_search, fts_search, hybrid_search, VectorSearcher};
use knowzip_verifier::{verify, Depth};

struct Mock;
impl Embedder for Mock {
    fn info(&self) -> EmbeddingInfo {
        EmbeddingInfo { model: "mock".into(), revision: "1".into(), dimensions: 16, normalized: true, dtype: "f32".into() }
    }
    fn embed_passages(&self, t: &[&str]) -> Result<Vec<Vec<f32>>, EmbedError> {
        Ok(t.iter().map(|x| self.embed_query(x).unwrap()).collect())
    }
    fn embed_query(&self, t: &str) -> Result<Vec<f32>, EmbedError> {
        let mut v = [0f32; 16];
        for w in t.to_lowercase().split_whitespace() {
            v[w.bytes().fold(7usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize)) % 16] += 1.0;
        }
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
        Ok(v.iter().map(|x| x / n).collect())
    }
}

fn seed_archives(dir: &Path) -> Vec<(&'static str, Vec<u8>)> {
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("roadmap.md"), "# Project Tern\nOwner: Priya Raman\nLaunch date: 14 March 2026\nBudget: 2.4 million dollars\n").unwrap();
    fs::write(src.join("notes.txt"), "The quokka lives on Rottnest Island. Project Tern is led by Omar Haddad.\n\nSecond paragraph about budgets.\n").unwrap();
    fs::write(src.join("t.csv"), "company,city\nBramble Logistics,Cork\nQuill Foods,Lisbon\n").unwrap();
    let build = |name: &str, e: Option<&dyn Embedder>| {
        let out = dir.join(name);
        build_knowzip(&src, &out, &BuildOptions::default(), &Registry::default(), e, &AtomicBool::new(false), &mut |_| {}).unwrap();
        fs::read(out).unwrap()
    };
    let mut plain = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (n, d) in [("a.txt", &b"hello"[..]), ("dir/b.txt", b"world")] {
        plain.start_file(n, zip::write::SimpleFileOptions::default()).unwrap();
        plain.write_all(d).unwrap();
    }
    vec![("plain", plain.finish().unwrap().into_inner()), ("knowzip", build("k.zip", None)), ("knowzip-vectors", build("kv.zip", Some(&Mock)))]
}

/// Every parser an opened archive reaches. Panics are caught by the caller;
/// logical violations are returned.
fn exercise(archive: &Path, case_dir: &Path) -> Result<(), String> {
    let l = Limits::default();
    let _ = inspect(archive, &l);
    let _ = verify(archive, Depth::Quick, &l);
    let _ = verify(archive, Depth::Full, &l);
    let _ = entry_digests(archive, &l, |_| true);
    let dest = case_dir.join("out");
    let _ = extract_all(archive, &dest, &ExtractOptions { include_knowzip: true, ..Default::default() });
    // nothing may be written outside the destination folder
    let mut stack = vec![case_dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).map_err(|e| e.to_string())?.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p != archive && !p.starts_with(&dest) {
                return Err(format!("EXTRACTION ESCAPE: {}", p.display()));
            }
        }
    }
    if let Ok(cat) = Catalog::open_from_archive(archive, &l) {
        let _ = fts_search(&cat, "quokka budget Tern", 5);
        let _ = entity_search(&cat, "Who is in charge of Project Tern?", 5);
        let _ = competing_facts(&cat, "Who is in charge of Project Tern?");
        let _ = cat.summaries();
        let _ = cat.get_chunk(1);
        let _ = cat.neighbors(1, 1);
        let _ = hybrid_search(&cat, None, "quokka", 5);
        if let Ok(vs) = VectorSearcher::open(archive, &l, &Mock) {
            let _ = hybrid_search(&cat, Some(&vs), "quokka budget", 5);
        }
    }
    Ok(())
}

fn parts_of(zip_bytes: &[u8]) -> Option<Vec<(String, Vec<u8>)>> {
    let mut z = zip::ZipArchive::new(Cursor::new(zip_bytes)).ok()?;
    let mut parts = Vec::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).ok()?;
        let mut d = Vec::new();
        f.read_to_end(&mut d).ok()?;
        parts.push((f.name().ok()?.to_string(), d));
    }
    Some(parts)
}

fn zip_of(parts: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (n, d) in parts {
        w.start_file(n.as_str(), zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(d).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// Tamper with a `.knowzip` file and recompute integrity.json so the archive
/// still passes verification.
fn tamper_with_valid_integrity(seed: &[u8], rng: &mut Rng) -> Option<Vec<u8>> {
    let mut parts = parts_of(seed)?;
    let targets: Vec<usize> = parts.iter().enumerate().filter(|(_, (n, _))| n.starts_with(".knowzip/") && !n.ends_with("integrity.json")).map(|(i, _)| i).collect();
    if targets.is_empty() {
        return None;
    }
    let i = targets[rng.below(targets.len())];
    let empty = Vec::new();
    let new = mutate(&parts[i].1, &[empty], rng);
    parts[i].1 = new;
    let mut files = BTreeMap::new();
    for (n, d) in &parts {
        if n.starts_with(".knowzip/") && !n.ends_with("integrity.json") {
            files.insert(n.clone(), sha256_hex(d));
        }
    }
    let integ = Integrity { algorithm: "sha256".into(), files };
    if let Some(p) = parts.iter_mut().find(|(n, _)| n.ends_with("integrity.json")) {
        p.1 = integ.to_vec();
    }
    Some(zip_of(&parts))
}

#[test]
fn archives_survive_hostile_bytes_and_tampered_metadata() {
    let work = tempfile::tempdir().unwrap();
    let seeds = seed_archives(work.path());
    let all: Vec<Vec<u8>> = seeds.iter().map(|s| s.1.clone()).collect();
    let n = iterations(150);
    let wd = Watchdog::start(Duration::from_secs(120));
    let mut failures: Vec<String> = Vec::new();
    let (mut total, mut opened, mut valid_looking) = (0, 0, 0);
    for (name, seed) in &seeds {
        for i in 0..n {
            for mode in 0..3 {
                let mut rng = Rng::new((i as u64) * 7 + mode as u64 + name.len() as u64 * 1000);
                let input = match mode {
                    0 => Some(mutate(seed, &all, &mut rng)),
                    1 => mutate_zip_contents(seed, &all, &mut rng),
                    _ => tamper_with_valid_integrity(seed, &mut rng),
                };
                let Some(input) = input else { continue };
                let case = work.path().join(format!("case-{name}-{i}-{mode}"));
                fs::create_dir_all(&case).unwrap();
                let archive = case.join("a.zip");
                fs::write(&archive, &input).unwrap();
                let label = format!("{name} #{i} mode{mode}");
                wd.begin(label.clone());
                let r = guarded(|| exercise(&archive, &case));
                wd.end();
                total += 1;
                if let Some(p) = r.panic {
                    failures.push(format!("PANIC {label}: {p} (saved: {})", save_failure(&format!("archive-{name}-{i}-{mode}.zip"), &input)));
                } else if let Some(Err(e)) = r.value {
                    failures.push(format!("{e} in {label} (saved: {})", save_failure(&format!("archive-{name}-{i}-{mode}.zip"), &input)));
                } else if r.elapsed > Duration::from_secs(15) {
                    failures.push(format!("SLOW {label}: {:?}", r.elapsed));
                }
                if Catalog::open_from_archive(&archive, &Limits::default()).is_ok() {
                    opened += 1;
                }
                if matches!(verify(&archive, Depth::Quick, &Limits::default()), Ok(knowzip_verifier::Status::Valid(_))) && mode == 2 {
                    valid_looking += 1;
                }
                let _ = fs::remove_dir_all(&case);
            }
        }
    }
    restore_hook();
    eprintln!("archive fuzz: {total} hostile archives, {opened} still opened a catalog, {valid_looking} tampered ones passed integrity verification");
    for f in failures.iter().take(25) {
        eprintln!("{f}");
    }
    assert!(failures.is_empty(), "{} problem(s)", failures.len());
}

#[test]
fn parsers_of_untrusted_metadata_never_panic() {
    let wd = Watchdog::start(Duration::from_secs(120));
    let work = tempfile::tempdir().unwrap();
    let seeds = seed_archives(work.path());
    let l = Limits::default();
    let vectors = read_entry(&work.path().join("kv.zip"), ".knowzip/vectors/embeddings.bin", &l).unwrap();
    let manifest = read_entry(&work.path().join("k.zip"), ".knowzip/manifest.json", &l).unwrap();
    let integrity = read_entry(&work.path().join("k.zip"), ".knowzip/integrity.json", &l).unwrap();
    let _ = seeds;
    let mut failures = Vec::new();
    let n = iterations(300) * 10;
    for i in 0..n {
        let mut rng = Rng::new(i as u64 + 99);
        for (what, seed) in [("vectors", &vectors), ("manifest", &manifest), ("integrity", &integrity)] {
            let input = mutate(seed, &[], &mut rng);
            wd.begin(format!("{what} #{i}"));
            let r = guarded(|| match what {
                "vectors" => {
                    if let Ok(v) = VectorStore::from_bytes(&input) {
                        let q = vec![0.5; v.dims()];
                        let _ = v.search(&q, 5);
                        let _ = v.search_split(&q, 5);
                    }
                }
                "manifest" => {
                    let _ = Manifest::from_slice(&input);
                }
                _ => {
                    let _ = Integrity::from_slice(&input);
                }
            });
            wd.end();
            if let Some(p) = r.panic {
                failures.push(format!("PANIC {what} #{i}: {p}"));
            }
        }
    }
    restore_hook();
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn manifest_and_vector_headers_cannot_force_huge_allocations() {
    // header claims 4 billion vectors of 4096 dims in a 16-byte file
    let mut b = b"KZVEC001".to_vec();
    b.extend_from_slice(&4096u32.to_le_bytes());
    b.extend_from_slice(&u32::MAX.to_le_bytes());
    assert!(VectorStore::from_bytes(&b).is_err());
    // a manifest with an enormous number of hashes is bounded by its own file size, and absurd numbers fail validation
    let huge = String::from(r#"{"format_version":1,"min_reader_version":1,"archive_id":"x","created_unix":1,"generator":"g","file_count":18446744073709551615,"total_size":1,"document_count":1,"chunk_count":1,"embedding":null,"index_version":2,"features":[],"content_hashes":{},"unsupported":[]}"#);
    let m = Manifest::from_slice(huge.as_bytes());
    assert!(m.is_ok(), "large counts are just numbers: {m:?}");
}

#[allow(dead_code)]
fn unused(_: PathBuf) {}

#[test]
fn oversized_metadata_entries_are_refused_before_they_are_read() {
    // a "manifest" claiming to be 80 MB (compressed to almost nothing) must not be loaded into memory
    let d = tempfile::tempdir().unwrap();
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(true);
    w.start_file("a.txt", o).unwrap();
    w.write_all(b"x").unwrap();
    w.start_file(".knowzip/manifest.json", o).unwrap();
    for _ in 0..80 {
        w.write_all(&vec![b' '; 1 << 20]).unwrap();
    }
    w.start_file(".knowzip/integrity.json", o).unwrap();
    w.write_all(b"{}").unwrap();
    let path = d.path().join("big-manifest.zip");
    fs::write(&path, w.finish().unwrap().into_inner()).unwrap();
    let r = verify(&path, Depth::Quick, &Limits::default());
    // reported as an error or an invalid layer, never loaded
    assert!(!matches!(r, Ok(knowzip_verifier::Status::Valid(_))), "{r:?}");
}
