use std::{fs, io::Write, path::Path, process::Command};

use knowzip_archive::*;
use tempfile::tempdir;
use zip::{write::SimpleFileOptions, ZipWriter};

fn sample_dir(root: &Path) {
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::write(root.join("a.txt"), "hello ".repeat(500)).unwrap();
    fs::write(root.join("sub/b.bin"), [0u8, 1, 2, 3, 255]).unwrap();
}

fn build(dir: &Path, c: Compression, with_meta: bool) -> std::path::PathBuf {
    let src = dir.join("src");
    sample_dir(&src);
    let out = dir.join("out.zip");
    let mut b = ArchiveBuilder::create(&out, c).unwrap();
    b.add_dir("documents", &src).unwrap();
    if with_meta {
        b.add_knowzip_bytes("manifest.json", b"{\"v\":1}").unwrap();
    }
    b.finish().unwrap();
    out
}

fn raw_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let mut z = ZipWriter::new(fs::File::create(path).unwrap());
    for (n, d) in entries {
        z.start_file(*n, SimpleFileOptions::default()).unwrap();
        z.write_all(d).unwrap();
    }
    z.finish().unwrap();
}

/// The system `unzip` is the independent reference implementation; skip where it is not installed.
fn unzip_available() -> bool {
    Command::new("unzip").arg("-v").output().is_ok()
}

#[test]
fn system_unzip_accepts_and_extracts_originals() {
    if !unzip_available() {
        eprintln!("SKIPPED: no `unzip` command on this system");
        return;
    }
    for c in [Compression::Store, Compression::Deflate] {
        let d = tempdir().unwrap();
        let zip = build(d.path(), c, true);
        let t = Command::new("unzip").arg("-t").arg(&zip).output().unwrap();
        assert!(t.status.success(), "{}", String::from_utf8_lossy(&t.stdout));
        let dest = d.path().join("x");
        let s = Command::new("unzip").arg("-q").arg(&zip).arg("-d").arg(&dest).status().unwrap();
        assert!(s.success());
        assert_eq!(fs::read(dest.join("documents/sub/b.bin")).unwrap(), [0, 1, 2, 3, 255]);
        assert_eq!(fs::read_to_string(dest.join("documents/a.txt")).unwrap(), "hello ".repeat(500));
    }
}

#[test]
fn inspect_separates_originals_from_metadata() {
    let d = tempdir().unwrap();
    let info = inspect(&build(d.path(), Compression::Deflate, true), &Limits::default()).unwrap();
    assert!(info.has_knowzip);
    assert_eq!(info.file_count, 2);
    assert_eq!(info.total_size, 3000 + 5);
    assert_eq!(info.original_files().count(), 2);
    let plain = inspect(&build(tempdir().unwrap().path(), Compression::Store, false), &Limits::default()).unwrap();
    assert!(!plain.has_knowzip);
}

#[test]
fn extract_roundtrip_skips_metadata_by_default() {
    let d = tempdir().unwrap();
    let zip = build(d.path(), Compression::Deflate, true);
    let dest = d.path().join("o");
    let r = extract_all(&zip, &dest, &ExtractOptions::default()).unwrap();
    assert_eq!(r.files, 2);
    assert!(!dest.join(".knowzip").exists());
    let dest2 = d.path().join("o2");
    let opts = ExtractOptions { include_knowzip: true, ..Default::default() };
    extract_all(&zip, &dest2, &opts).unwrap();
    assert!(dest2.join(".knowzip/manifest.json").exists());
    assert_eq!(read_entry(&zip, ".knowzip/manifest.json", &Limits::default()).unwrap(), b"{\"v\":1}");
}

#[test]
fn builder_refuses_reserved_dir_for_originals() {
    let d = tempdir().unwrap();
    let mut b = ArchiveBuilder::create(&d.path().join("o.zip"), Compression::Store).unwrap();
    assert!(matches!(b.add_bytes(".knowzip/x", b"x"), Err(Error::ReservedPath(_))));
    assert!(matches!(b.add_bytes(".KnowZip/x", b"x"), Err(Error::ReservedPath(_))));
    assert!(matches!(b.add_bytes("../evil", b"x"), Err(Error::UnsafePath(_))));
}

#[test]
fn failed_build_leaves_no_partial_archive() {
    let d = tempdir().unwrap();
    let out = d.path().join("o.zip");
    {
        let mut b = ArchiveBuilder::create(&out, Compression::Store).unwrap();
        b.add_bytes("a", b"a").unwrap();
    }
    assert!(!out.exists());
    assert!(!d.path().join("o.zip.tmp").exists());
}

#[test]
fn zip_slip_is_rejected() {
    for evil in ["../evil.txt", "a/../../evil.txt", "/abs/evil.txt", "..\\evil.txt", "C:\\evil.txt"] {
        let d = tempdir().unwrap();
        let zip = d.path().join("evil.zip");
        raw_zip(&zip, &[("ok.txt", b"ok"), (evil, b"pwn")]);
        assert!(matches!(inspect(&zip, &Limits::default()), Err(Error::UnsafePath(_))), "{evil}");
        let dest = d.path().join("dest");
        assert!(extract_all(&zip, &dest, &ExtractOptions::default()).is_err());
        assert!(!d.path().join("evil.txt").exists());
        assert!(!dest.join("ok.txt").exists(), "nothing written before validation");
    }
}

#[test]
fn duplicate_entries_rejected() {
    let d = tempdir().unwrap();
    let zip = d.path().join("dup.zip");
    raw_zip(&zip, &[("a.txt", b"1"), ("A.TXT", b"2")]);
    assert!(matches!(inspect(&zip, &Limits::default()), Err(Error::DuplicateEntry(_))));
}

#[test]
fn zip_bomb_ratio_and_size_limits() {
    let d = tempdir().unwrap();
    let zip = d.path().join("bomb.zip");
    let mut z = ZipWriter::new(fs::File::create(&zip).unwrap());
    let o = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    z.start_file("zeros.bin", o).unwrap();
    z.write_all(&vec![0u8; 64 << 20]).unwrap();
    z.finish().unwrap();
    assert!(matches!(inspect(&zip, &Limits::default()), Err(Error::LimitExceeded(_))));
    let small = Limits { max_entry_size: 1 << 20, max_ratio: u64::MAX, ..Default::default() };
    assert!(matches!(inspect(&zip, &small), Err(Error::LimitExceeded(_))));
    let many = Limits { max_entries: 0, ..Default::default() };
    assert!(matches!(inspect(&build(d.path(), Compression::Store, false), &many), Err(Error::LimitExceeded(_))));
}

#[test]
fn corrupt_archives_error_cleanly() {
    let d = tempdir().unwrap();
    let zip = build(d.path(), Compression::Store, false);
    let mut bytes = fs::read(&zip).unwrap();
    let mid = bytes.len() / 4;
    bytes[mid] ^= 0xFF; // flip a data byte: CRC must catch it
    let bad = d.path().join("bad.zip");
    fs::write(&bad, &bytes).unwrap();
    assert!(extract_all(&bad, &d.path().join("o"), &ExtractOptions::default()).is_err());
    let trunc = d.path().join("trunc.zip");
    fs::write(&trunc, &bytes[..bytes.len() / 2]).unwrap();
    assert!(inspect(&trunc, &Limits::default()).is_err());
    fs::write(d.path().join("junk.zip"), b"not a zip").unwrap();
    assert!(inspect(&d.path().join("junk.zip"), &Limits::default()).is_err());
}

#[test]
fn extract_never_overwrites() {
    let d = tempdir().unwrap();
    let zip = build(d.path(), Compression::Store, false);
    let dest = d.path().join("o");
    extract_all(&zip, &dest, &ExtractOptions::default()).unwrap();
    assert!(matches!(extract_all(&zip, &dest, &ExtractOptions::default()), Err(Error::AlreadyExists(_))));
}

#[test]
fn entry_prefix_is_bounded_and_flags_truncation() {
    let d = tempdir().unwrap();
    let zip = build(d.path(), Compression::Deflate, false);
    let (all, cut) = read_entry_prefix(&zip, "documents/a.txt", 1 << 20).unwrap();
    assert_eq!((all.len(), cut), (3000, false));
    let (head, cut) = read_entry_prefix(&zip, "documents/a.txt", 100).unwrap();
    assert_eq!((head.len(), cut), (100, true));
    assert!(matches!(read_entry_prefix(&zip, "nope.txt", 10), Err(Error::NotFound(_))));
    assert!(matches!(read_entry_prefix(&zip, "../x", 10), Err(Error::UnsafePath(_))));
}
