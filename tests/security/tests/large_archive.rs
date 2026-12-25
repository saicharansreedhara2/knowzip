//! Memory must stay flat while processing archives much larger than RAM
//! budgets allow holding. Entries are incompressible (stored), so the ratio
//! guards do not apply and the streaming paths are what is being tested.
mod common;
use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::Path,
    sync::atomic::AtomicBool,
    time::Instant,
};

use knowzip_archive::{entry_digests, extract_all, inspect, ExtractOptions, Limits};
use knowzip_extractor::Registry;
use knowzip_indexer::{build_knowzip, index_existing_zip, BuildOptions};
use knowzip_verifier::{verify, Depth, Status};

#[cfg(unix)]
fn peak_rss_mb() -> f64 {
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
    let raw = ru.ru_maxrss as f64;
    if cfg!(target_os = "macos") { raw / 1e6 } else { raw / 1e3 }
}

/// Memory is not measured off Unix; the memory assertions then hold trivially.
#[cfg(not(unix))]
fn peak_rss_mb() -> f64 {
    0.0
}

/// Write `n` blocks of 1 MB of cheap pseudo-random bytes (not compressible).
fn write_random(w: &mut impl Write, mb: usize, seed: u64) {
    let mut x = seed | 1;
    let mut block = vec![0u8; 1 << 20];
    for _ in 0..mb {
        for chunk in block.chunks_mut(8) {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            chunk.copy_from_slice(&x.to_le_bytes()[..chunk.len()]);
        }
        w.write_all(&block).unwrap();
    }
}

fn big_zip(path: &Path, files: &[(&str, usize)]) {
    let mut z = zip::ZipWriter::new(BufWriter::new(File::create(path).unwrap()));
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored).large_file(true);
    for (i, (name, mb)) in files.iter().enumerate() {
        z.start_file(*name, o).unwrap();
        write_random(&mut z, *mb, 1000 + i as u64);
    }
    z.start_file("notes.txt", o).unwrap();
    z.write_all(b"A small searchable note about quokkas.").unwrap();
    z.finish().unwrap();
}

#[test]
fn big_archives_are_processed_in_bounded_memory() {
    let d = tempfile::tempdir().unwrap();
    let zip = d.path().join("big.zip");
    big_zip(&zip, &[("a.bin", 120), ("b.bin", 120), ("c.bin", 120)]);
    let size_mb = fs::metadata(&zip).unwrap().len() / 1_000_000;
    eprintln!("archive: {size_mb} MB");
    let l = Limits::default();
    let base = peak_rss_mb();
    let growth = |what: &str, t: Instant| {
        let g = peak_rss_mb() - base;
        eprintln!("{what:<34} {:>6.1}s  peak memory +{:>5.0} MB", t.elapsed().as_secs_f64(), g.max(0.0));
        g
    };

    let t = Instant::now();
    let info = inspect(&zip, &l).unwrap();
    assert_eq!(info.file_count, 4);
    assert!(growth("inspect (central directory only)", t) < 60.0);

    let t = Instant::now();
    assert!(matches!(verify(&zip, Depth::Quick, &l).unwrap(), Status::NoKnowledgeLayer));
    assert!(growth("verify quick", t) < 60.0);

    let t = Instant::now();
    let digests = entry_digests(&zip, &l, |_| true).unwrap();
    assert_eq!(digests.len(), 4);
    assert!(growth("hash every entry (streaming)", t) < 80.0);

    let t = Instant::now();
    let r = extract_all(&zip, &d.path().join("out"), &ExtractOptions::default()).unwrap();
    assert_eq!(r.files, 4);
    assert!(growth("extract everything to disk", t) < 80.0);
    fs::remove_dir_all(d.path().join("out")).unwrap();

    // indexing an existing ZIP: files over the index limit are streamed, never loaded whole
    let t = Instant::now();
    let out = d.path().join("indexed.zip");
    let opts = BuildOptions { max_index_file_size: 16 << 20, ..Default::default() };
    let stats = index_existing_zip(&zip, &out, &opts, &Registry::default(), None, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(stats.files, 4);
    assert_eq!(stats.unsupported.len(), 3, "the three big files are archived but not text-indexed: {:?}", stats.unsupported);
    assert!(growth("index existing ZIP (3 x 120 MB)", t) < 150.0);
    assert!(matches!(verify(&out, Depth::Full, &l).unwrap(), Status::Valid(_)), "result verifies, with every big file re-hashed");

    // and the same for a folder
    let src = d.path().join("src");
    fs::create_dir_all(&src).unwrap();
    for (n, seed) in [("x.bin", 5u64), ("y.bin", 6)] {
        write_random(&mut BufWriter::new(File::create(src.join(n)).unwrap()), 100, seed);
    }
    fs::write(src.join("n.txt"), "quokka note").unwrap();
    let t = Instant::now();
    let out2 = d.path().join("built.zip");
    build_knowzip(&src, &out2, &opts, &Registry::default(), None, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert!(growth("build from folder (2 x 100 MB)", t) < 150.0);
}
