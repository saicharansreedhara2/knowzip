use std::{fs, sync::atomic::AtomicBool};

use knowzip_archive::{extract_all, ExtractOptions, Limits};
use knowzip_extractor::Registry;
use knowzip_indexer::*;
use knowzip_knowledge::{sha256_hex, Catalog};
use knowzip_verifier::{verify, Depth, Status};
use tempfile::tempdir;

fn corpus(root: &std::path::Path) {
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/guide.md"), "# Setup\nInstall the quokka daemon first.\n\n# Usage\nRun quokka --serve.\n").unwrap();
    fs::write(root.join("notes.txt"), "Meeting about budget. The budget is 40000 dollars.\n").unwrap();
    fs::write(root.join("data.csv"), "city,pop\nOslo,700000\nBergen,285000\n").unwrap();
    fs::write(root.join("pic.png"), [137, 80, 78, 71, 0, 1, 2]).unwrap();
}

#[test]
fn chunker_slices_are_exact_and_overlap() {
    let para = |i: usize| format!("{} end{i}.", "word ".repeat(120).trim());
    let text = (0..6).map(para).collect::<Vec<_>>().join("\n\n");
    let cfg = ChunkConfig { target_tokens: 400, max_tokens: 500, overlap_tokens: 200 };
    let chunks = chunk_text(&text, &cfg);
    assert!(chunks.len() >= 3);
    for c in &chunks {
        assert_eq!(&text[c.byte_start..c.byte_end], c.text);
        assert!(estimate_tokens(&c.text) <= 500);
    }
    // overlap: each chunk starts at or before the previous chunk's end
    assert!(chunks.windows(2).all(|w| w[1].byte_start < w[0].byte_end));
    // coverage: every paragraph is in some chunk
    for i in 0..6 {
        assert!(chunks.iter().any(|c| c.text.contains(&format!("end{i}."))));
    }
}

#[test]
fn chunker_splits_huge_paragraph_and_handles_unicode() {
    let text = "héllo wörld ".repeat(2000);
    let chunks = chunk_text(&text, &ChunkConfig::default());
    assert!(chunks.len() > 3);
    for c in &chunks {
        assert_eq!(&text[c.byte_start..c.byte_end], c.text);
        assert!(estimate_tokens(&c.text) <= 500);
    }
    assert!(chunk_text("  \n\n  ", &ChunkConfig::default()).is_empty());
}

#[test]
fn build_search_verify_and_extract_end_to_end() {
    let d = tempdir().unwrap();
    let src = d.path().join("src");
    corpus(&src);
    let out = d.path().join("k.zip");
    let mut stages = Vec::new();
    let stats = build_knowzip(&src, &out, &BuildOptions::default(), &Registry::default(), None, &AtomicBool::new(false), &mut |p| stages.push(p.stage)).unwrap();
    assert_eq!(stats.files, 4);
    assert_eq!(stats.indexed_files, 3);
    assert_eq!(stats.unsupported.len(), 1);
    assert_eq!(stats.unsupported[0].path, "pic.png");
    assert!(stages.contains(&Stage::Verifying));

    // Quick + full verification pass
    let l = Limits::default();
    assert!(matches!(verify(&out, Depth::Quick, &l).unwrap(), Status::Valid(_)));
    assert!(matches!(verify(&out, Depth::Full, &l).unwrap(), Status::Valid(_)));

    // Lexical search with provenance
    let cat = Catalog::open_from_archive(&out, &l).unwrap();
    let hits = knowzip_retrieval::fts_search(&cat, "quokka", 5).unwrap();
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().all(|h| h.chunk.path == "docs/guide.md"));
    assert!(hits[0].snippet.contains("[quokka]"));
    let budget = knowzip_retrieval::fts_search(&cat, "budget 40000", 5).unwrap();
    assert_eq!(budget[0].chunk.path, "notes.txt");
    assert_eq!(budget[0].chunk.hash, sha256_hex(budget[0].chunk.text.as_bytes()));
    // hostile FTS syntax is neutralised, not an error
    assert!(knowzip_retrieval::fts_search(&cat, "\" OR NEAR( * ) AND", 5).is_ok());
    assert!(knowzip_retrieval::fts_search(&cat, "   ", 5).unwrap().is_empty());

    // Originals extract byte-for-byte; metadata stays out of the way
    let dest = d.path().join("x");
    extract_all(&out, &dest, &ExtractOptions::default()).unwrap();
    assert_eq!(fs::read(dest.join("pic.png")).unwrap(), fs::read(src.join("pic.png")).unwrap());
    assert!(!dest.join(".knowzip").exists());
    // independent check with the system unzip, where one is installed
    if std::process::Command::new("unzip").arg("-v").output().is_ok() {
        assert!(std::process::Command::new("unzip").arg("-tq").arg(&out).status().unwrap().success());
    }
}

#[test]
fn duplicates_and_cancellation() {
    let d = tempdir().unwrap();
    let src = d.path().join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.txt"), "Confidential footer text here").unwrap();
    fs::write(src.join("b.txt"), "confidential   FOOTER text here").unwrap();
    let out = d.path().join("k.zip");
    let s = build_knowzip(&src, &out, &BuildOptions::default(), &Registry::default(), None, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!((s.chunks, s.duplicate_chunks_skipped), (1, 1));

    let out2 = d.path().join("c.zip");
    let r = build_knowzip(&src, &out2, &BuildOptions::default(), &Registry::default(), None, &AtomicBool::new(true), &mut |_| {});
    assert!(matches!(r, Err(Error::Cancelled)));
    assert!(!out2.exists() && !d.path().join("c.zip.tmp").exists());
}

#[test]
fn tampering_and_staleness_are_detected_and_plain_zip_recognised() {
    let d = tempdir().unwrap();
    let src = d.path().join("src");
    corpus(&src);
    let out = d.path().join("k.zip");
    build_knowzip(&src, &out, &BuildOptions::default(), &Registry::default(), None, &AtomicBool::new(false), &mut |_| {}).unwrap();
    let l = Limits::default();

    // Rebuild the zip with one original changed but the old metadata kept
    let tampered = d.path().join("t.zip");
    let tmp = d.path().join("ex");
    extract_all(&out, &tmp, &ExtractOptions { include_knowzip: true, ..Default::default() }).unwrap();
    fs::write(tmp.join("notes.txt"), "changed").unwrap();
    let mut b = knowzip_archive::ArchiveBuilder::create(&tampered, knowzip_archive::Compression::Store).unwrap();
    b.add_dir("", &tmp).unwrap_err(); // reserved dir refused for originals
    drop(b);
    let mut b = knowzip_archive::ArchiveBuilder::create(&tampered, knowzip_archive::Compression::Store).unwrap();
    for f in ["data.csv", "notes.txt", "pic.png", "docs/guide.md"] {
        b.add_file(f, &tmp.join(f)).unwrap();
    }
    for f in ["manifest.json", "catalog.sqlite", "integrity.json"] {
        b.add_knowzip_bytes(f, &fs::read(tmp.join(".knowzip").join(f)).unwrap()).unwrap();
    }
    b.finish().unwrap();
    assert!(matches!(verify(&tampered, Depth::Quick, &l).unwrap(), Status::Valid(_)));
    match verify(&tampered, Depth::Full, &l).unwrap() {
        Status::Invalid(p) => assert!(p.iter().any(|x| x.contains("notes.txt")), "{p:?}"),
        s => panic!("{s:?}"),
    }

    // Corrupt catalog caught by integrity hashes even in quick mode
    let mut b = knowzip_archive::ArchiveBuilder::create(&d.path().join("c.zip"), knowzip_archive::Compression::Store).unwrap();
    b.add_bytes("a.txt", b"x").unwrap();
    b.add_knowzip_bytes("manifest.json", &fs::read(tmp.join(".knowzip/manifest.json")).unwrap()).unwrap();
    b.add_knowzip_bytes("catalog.sqlite", b"garbage").unwrap();
    b.add_knowzip_bytes("integrity.json", &fs::read(tmp.join(".knowzip/integrity.json")).unwrap()).unwrap();
    b.finish().unwrap();
    assert!(matches!(verify(&d.path().join("c.zip"), Depth::Quick, &l).unwrap(), Status::Invalid(_)));

    // Plain zip
    let mut b = knowzip_archive::ArchiveBuilder::create(&d.path().join("p.zip"), knowzip_archive::Compression::Store).unwrap();
    b.add_bytes("a.txt", b"x").unwrap();
    b.finish().unwrap();
    assert_eq!(verify(&d.path().join("p.zip"), Depth::Quick, &l).unwrap(), Status::NoKnowledgeLayer);
}

#[test]
fn index_existing_plain_zip_preserves_content_and_leaves_source_untouched() {
    use knowzip_archive::{ArchiveBuilder, Compression};
    let d = tempdir().unwrap();
    let plain = d.path().join("plain.zip");
    let mut b = ArchiveBuilder::create(&plain, Compression::Deflate).unwrap();
    b.add_bytes("notes/a.txt", b"The quokka lives on Rottnest Island").unwrap();
    b.add_bytes("blob.bin", &[9u8; 5000]).unwrap();
    b.finish().unwrap();
    let before = fs::read(&plain).unwrap();

    let out = d.path().join("indexed.zip");
    let s = index_existing_zip(&plain, &out, &BuildOptions::default(), &Registry::default(), None, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!((s.files, s.indexed_files), (2, 1));
    assert_eq!(fs::read(&plain).unwrap(), before, "source untouched");
    let l = Limits::default();
    assert!(matches!(verify(&out, Depth::Full, &l).unwrap(), Status::Valid(_)));
    assert_eq!(knowzip_archive::read_entry(&out, "blob.bin", &l).unwrap(), vec![9u8; 5000]);
    let cat = Catalog::open_from_archive(&out, &l).unwrap();
    assert_eq!(knowzip_retrieval::fts_search(&cat, "Rottnest", 3).unwrap().len(), 1);

    // Re-indexing an already indexed archive replaces the layer, no duplicates
    let again = d.path().join("again.zip");
    let s2 = index_existing_zip(&out, &again, &BuildOptions::default(), &Registry::default(), None, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(s2.files, 2);
    assert!(matches!(verify(&again, Depth::Full, &l).unwrap(), Status::Valid(_)));
    // never overwrite an existing output
    assert!(matches!(
        index_existing_zip(&plain, &again, &BuildOptions::default(), &Registry::default(), None, &AtomicBool::new(false), &mut |_| {}),
        Err(Error::OutputExists(_))
    ));
}

#[test]
fn oversized_files_stream_through_unindexed_and_cancel_cleans_up() {
    let d = tempdir().unwrap();
    let src = d.path().join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("big.txt"), "x ".repeat(5000)).unwrap();
    fs::write(src.join("small.txt"), "tiny quokka note").unwrap();
    let out = d.path().join("k.zip");
    let opts = BuildOptions { max_index_file_size: 1000, ..Default::default() };
    let s = build_knowzip(&src, &out, &opts, &Registry::default(), None, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(s.unsupported.len(), 1);
    assert!(s.unsupported[0].reason.contains("index limit"));
    let l = Limits::default();
    // hash recorded for the streamed file matches its real content
    assert!(matches!(verify(&out, Depth::Full, &l).unwrap(), Status::Valid(_)));
    assert_eq!(knowzip_archive::read_entry(&out, "big.txt", &l).unwrap().len(), 10000);

    let plain = out.clone();
    let cancelled = d.path().join("c.zip");
    let r = index_existing_zip(&plain, &cancelled, &BuildOptions::default(), &Registry::default(), None, &AtomicBool::new(true), &mut |_| {});
    assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
    assert!(!cancelled.exists() && !d.path().join("c.zip.tmp").exists());
}

#[test]
fn degenerate_text_cannot_produce_giant_chunks_and_big_files_are_capped_and_reported() {
    use knowzip_indexer::MAX_CHUNK_BYTES;
    // a 3 MB "word" and a multibyte run with no whitespace
    for text in ["a".repeat(3 << 20), "é€漢".repeat(400_000), format!("{} tail", "x".repeat(100_000))] {
        let chunks = chunk_text(&text, &ChunkConfig::default());
        assert!(chunks.iter().all(|c| c.text.len() <= MAX_CHUNK_BYTES), "oversized chunk");
        assert!(chunks.iter().all(|c| text.get(c.byte_start..c.byte_end) == Some(c.text.as_str())), "exact slices (and valid UTF-8 boundaries)");
        let covered: usize = chunks.iter().map(|c| c.text.len()).sum();
        assert!(covered >= text.len() - chunks.len() * 2, "nothing is dropped");
    }
    // normal text is unaffected (cap sits far above normal chunk size)
    let normal = "word ".repeat(2000);
    assert!(chunk_text(&normal, &ChunkConfig::default()).iter().all(|c| c.text.len() < 2000));

    // a file with more passages than the limit is archived whole, searchable up to the limit, and reported
    let d = tempdir().unwrap();
    let src = d.path().join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("big.txt"), (0..400).map(|i| format!("Paragraph {i} about quokkas.")).collect::<Vec<_>>().join("\n\n")).unwrap();
    let opts = BuildOptions { chunking: ChunkConfig { target_tokens: 10, max_tokens: 12, overlap_tokens: 0 }, max_chunks_per_file: 50, ..Default::default() };
    let out = d.path().join("k.zip");
    let s = build_knowzip(&src, &out, &opts, &Registry::default(), None, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(s.chunks, 50);
    assert!(s.unsupported.iter().any(|u| u.path == "big.txt" && u.reason.contains("first 50 passages")), "{:?}", s.unsupported);
    assert!(matches!(verify(&out, Depth::Full, &Limits::default()).unwrap(), Status::Valid(_)));
}

#[test]
fn existing_zip_entries_are_copied_as_stored_with_dates_and_permissions() {
    use std::io::{Read, Write};
    use zip::{write::SimpleFileOptions, CompressionMethod, DateTime, ZipArchive, ZipWriter};

    let d = tempdir().unwrap();
    let src = d.path().join("src.zip");
    let when = DateTime::from_date_and_time(2001, 2, 3, 4, 5, 6).unwrap();
    {
        let mut z = ZipWriter::new(fs::File::create(&src).unwrap());
        let text = "The quokka lives on Rottnest Island. ".repeat(200);
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated).last_modified_time(when).unix_permissions(0o750);
        z.start_file("docs/a.txt", deflated).unwrap();
        z.write_all(text.as_bytes()).unwrap();
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored).last_modified_time(when).unix_permissions(0o640);
        z.start_file("raw.bin", stored).unwrap();
        z.write_all(&[7u8; 3000]).unwrap();
        z.add_directory("empty/", SimpleFileOptions::default()).unwrap();
        z.finish().unwrap();
    }
    let l = Limits::default();
    let raw_entry = |p: &std::path::Path, name: &str| {
        let mut z = ZipArchive::new(fs::File::open(p).unwrap()).unwrap();
        let mut e = z.get_raw_by_raw_name(name.as_bytes()).unwrap();
        let (m, t, mode, size, c) = (e.compression(), e.last_modified(), e.unix_mode(), e.size(), e.compressed_size());
        let mut bytes = Vec::new();
        e.read_to_end(&mut bytes).unwrap();
        (format!("{m:?}"), t, mode, size, c, bytes)
    };

    let kept = d.path().join("kept.zip");
    let opts = BuildOptions::default();
    let s = index_existing_zip(&src, &kept, &opts, &Registry::default(), None, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!((s.files, s.indexed_files), (2, 1));
    assert!(matches!(verify(&kept, Depth::Full, &l).unwrap(), Status::Valid(_)));
    for name in ["docs/a.txt", "raw.bin"] {
        assert_eq!(raw_entry(&src, name), raw_entry(&kept, name), "{name}: stored bytes, date and permissions must be identical");
    }
    assert_eq!(raw_entry(&kept, "raw.bin").2, Some(0o100640));
    let names: Vec<String> = ZipArchive::new(fs::File::open(&kept).unwrap()).unwrap().file_names().map(|n| n.unwrap().into_owned()).collect();
    assert!(!names.iter().any(|n| n.starts_with("empty")), "directory entries are not carried over: {names:?}");
    let cat = Catalog::open_from_archive(&kept, &l).unwrap();
    assert!(!knowzip_retrieval::fts_search(&cat, "Rottnest", 3).unwrap().is_empty());

    // The old behaviour is still available: entries are rewritten and still verify.
    let rewritten = d.path().join("rewritten.zip");
    let opts = BuildOptions { preserve_entries: false, ..BuildOptions::default() };
    index_existing_zip(&src, &rewritten, &opts, &Registry::default(), None, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert!(matches!(verify(&rewritten, Depth::Full, &l).unwrap(), Status::Valid(_)));
    assert_eq!(knowzip_archive::read_entry(&rewritten, "raw.bin", &l).unwrap(), vec![7u8; 3000]);
}

#[test]
fn in_place_indexing_adds_only_the_layer_and_is_fully_verified() {
    use knowzip_archive::{journal_path, ArchiveBuilder, Compression};
    let d = tempdir().unwrap();
    let z = d.path().join("plain.zip");
    let mut b = ArchiveBuilder::create(&z, Compression::Deflate).unwrap();
    b.add_bytes("notes/a.txt", b"The quokka lives on Rottnest Island").unwrap();
    let mut x = 7u32;
    let noise: Vec<u8> = (0..50_000).map(|_| { x = x.wrapping_mul(1664525).wrapping_add(1013904223); (x >> 24) as u8 }).collect();
    b.add_bytes("blob.bin", &noise).unwrap();
    b.finish().unwrap();
    let before = fs::read(&z).unwrap();
    let l = Limits::default();

    let s = index_in_place(&z, &BuildOptions::default(), &Registry::default(), None, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!((s.files, s.indexed_files), (2, 1));
    assert!(!journal_path(&z).exists());
    let after = fs::read(&z).unwrap();
    assert!(after.len() > before.len());
    let same = before.iter().zip(&after).take_while(|(a, b)| a == b).count();
    assert!(same > 50_000, "the original entries must stay where they were ({same})");
    assert!(matches!(verify(&z, Depth::Full, &l).unwrap(), Status::Valid(_)));
    assert_eq!(knowzip_archive::read_entry(&z, "blob.bin", &l).unwrap(), noise);
    let cat = Catalog::open_from_archive(&z, &l).unwrap();
    assert_eq!(knowzip_retrieval::fts_search(&cat, "Rottnest", 3).unwrap().len(), 1);

    // A ZIP that already has an index is refused and left exactly as it was.
    let indexed = fs::read(&z).unwrap();
    assert!(matches!(
        index_in_place(&z, &BuildOptions::default(), &Registry::default(), None, &AtomicBool::new(false), &mut |_| {}),
        Err(Error::AlreadyIndexed)
    ));
    assert_eq!(fs::read(&z).unwrap(), indexed);
    assert!(!journal_path(&z).exists());
}

#[test]
fn cancelling_an_in_place_run_never_touches_the_file() {
    use knowzip_archive::{journal_path, ArchiveBuilder, Compression};
    let d = tempdir().unwrap();
    let z = d.path().join("plain.zip");
    let mut b = ArchiveBuilder::create(&z, Compression::Deflate).unwrap();
    for i in 0..5 {
        b.add_bytes(&format!("f{i}.txt"), format!("file number {i} about quokkas").as_bytes()).unwrap();
    }
    b.finish().unwrap();
    let before = fs::read(&z).unwrap();
    let cancel = AtomicBool::new(false);
    let r = index_in_place(&z, &BuildOptions::default(), &Registry::default(), None, &cancel, &mut |p| {
        if p.stage == Stage::Indexing && p.done == 2 {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
    assert!(matches!(r, Err(Error::Cancelled)));
    assert_eq!(fs::read(&z).unwrap(), before);
    assert!(!journal_path(&z).exists());
}

#[test]
fn zips_with_symlink_entries_can_be_updated_in_place_and_still_verify() {
    use std::io::Write;
    use zip::{write::SimpleFileOptions, ZipWriter};
    let d = tempdir().unwrap();
    let z = d.path().join("links.zip");
    {
        let mut w = ZipWriter::new(fs::File::create(&z).unwrap());
        w.start_file("real.txt", SimpleFileOptions::default()).unwrap();
        w.write_all(b"The quokka lives on Rottnest Island").unwrap();
        w.add_symlink("link.txt", "real.txt", SimpleFileOptions::default()).unwrap();
        w.finish().unwrap();
    }
    let before = fs::read(&z).unwrap();
    let r = index_in_place(&z, &BuildOptions::default(), &Registry::default(), None, &AtomicBool::new(false), &mut |_| {});
    match r {
        Ok(_) => assert!(matches!(verify(&z, Depth::Full, &Limits::default()).unwrap(), Status::Valid(_))),
        Err(_) => assert_eq!(fs::read(&z).unwrap(), before, "a failed update must leave the original bytes"),
    }
    assert!(!knowzip_archive::journal_path(&z).exists());
}
