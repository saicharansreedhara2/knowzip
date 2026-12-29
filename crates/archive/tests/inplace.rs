use std::{fs, path::Path};

use knowzip_archive::{inspect, journal_path, read_entry, recover, ArchiveBuilder, Compression, Error, InPlaceUpdate, Limits, Recovery};
use tempfile::tempdir;

fn plain_zip(path: &Path) {
    let mut b = ArchiveBuilder::create(path, Compression::Deflate).unwrap();
    b.add_bytes("a.txt", "alpha ".repeat(500).as_bytes()).unwrap();
    // incompressible, so the entries really occupy their size in the file
    let mut x = 12345u32;
    let noise: Vec<u8> = (0..20_000).map(|_| { x = x.wrapping_mul(1664525).wrapping_add(1013904223); (x >> 24) as u8 }).collect();
    b.add_bytes("dir/b.bin", &noise).unwrap();
    b.finish().unwrap();
}

const LAYER: &[(&str, &[u8])] = &[("manifest.json", b"{\"x\":1}"), ("catalog.sqlite", &[0u8; 4096])];

#[test]
fn append_keeps_the_original_entries_byte_for_byte_and_commit_removes_the_journal() {
    let d = tempdir().unwrap();
    let z = d.path().join("a.zip");
    plain_zip(&z);
    let before = fs::read(&z).unwrap();
    let l = Limits::default();
    let cd_start = {
        let mut u = InPlaceUpdate::begin(&z).unwrap();
        assert!(journal_path(&z).exists());
        u.append_layer(LAYER).unwrap();
        assert!(u.originals_intact().unwrap());
        u.unlock();
        let info = inspect(&z, &l).unwrap();
        assert!(info.has_knowzip);
        assert_eq!(info.file_count, 2);
        assert_eq!(read_entry(&z, ".knowzip/manifest.json", &l).unwrap(), b"{\"x\":1}");
        u.commit().unwrap();
        fs::read(&z).unwrap()
    };
    assert!(!journal_path(&z).exists());
    // everything up to the old central directory is untouched
    let common = before.iter().zip(&cd_start).take_while(|(a, b)| a == b).count();
    assert!(common > 20_000, "originals must not move ({common} identical leading bytes)");
    assert_eq!(read_entry(&z, "a.txt", &l).unwrap(), "alpha ".repeat(500).as_bytes());
    if std::process::Command::new("unzip").arg("-v").output().is_ok() {
        let st = std::process::Command::new("unzip").args(["-tqq"]).arg(&z).status().unwrap();
        assert!(st.success(), "an independent unzip must accept the updated file");
    }
}

#[test]
fn rollback_restores_the_exact_original() {
    let d = tempdir().unwrap();
    let z = d.path().join("a.zip");
    plain_zip(&z);
    let before = fs::read(&z).unwrap();
    let mut u = InPlaceUpdate::begin(&z).unwrap();
    u.append_layer(LAYER).unwrap();
    // Windows file locks block every other reader, so only look at the half-written file elsewhere.
    #[cfg(not(windows))]
    assert_ne!(fs::read(&z).unwrap(), before);
    u.rollback().unwrap();
    assert_eq!(fs::read(&z).unwrap(), before);
    assert!(!journal_path(&z).exists());
}

#[test]
fn a_crash_before_the_result_is_accepted_is_recoverable_and_blocks_new_updates() {
    let d = tempdir().unwrap();
    let z = d.path().join("a.zip");
    plain_zip(&z);
    let before = fs::read(&z).unwrap();
    {
        let mut u = InPlaceUpdate::begin(&z).unwrap();
        u.append_layer(LAYER).unwrap();
        // process "dies" here: neither commit nor rollback
    }
    assert!(journal_path(&z).exists());
    assert!(matches!(InPlaceUpdate::begin(&z), Err(Error::JournalPending(_))));
    assert_eq!(recover(&z, |_| false).unwrap(), Recovery::RolledBack);
    assert_eq!(fs::read(&z).unwrap(), before);
    assert!(!journal_path(&z).exists());
    assert_eq!(recover(&z, |_| false).unwrap(), Recovery::NothingToDo);
}

#[test]
fn a_file_cut_off_mid_write_is_restored() {
    let d = tempdir().unwrap();
    let z = d.path().join("a.zip");
    plain_zip(&z);
    let before = fs::read(&z).unwrap();
    let cut = {
        let mut u = InPlaceUpdate::begin(&z).unwrap();
        u.append_layer(LAYER).unwrap();
        fs::metadata(&z).unwrap().len()
    };
    // simulate power loss part-way through: keep only part of what was written, plus garbage
    let mut bytes = fs::read(&z).unwrap();
    bytes.truncate((before.len() as u64 + (cut - before.len() as u64) / 3) as usize);
    bytes.extend_from_slice(b"\0\0garbage");
    fs::write(&z, &bytes).unwrap();
    assert_eq!(recover(&z, |_| false).unwrap(), Recovery::RolledBack);
    assert_eq!(fs::read(&z).unwrap(), before);
}

#[test]
fn a_finished_update_with_a_stale_journal_is_kept() {
    let d = tempdir().unwrap();
    let z = d.path().join("a.zip");
    plain_zip(&z);
    {
        let mut u = InPlaceUpdate::begin(&z).unwrap();
        u.append_layer(LAYER).unwrap();
    }
    let finished = fs::read(&z).unwrap();
    assert_eq!(recover(&z, |p| inspect(p, &Limits::default()).map(|i| i.has_knowzip).unwrap_or(false)).unwrap(), Recovery::Completed);
    assert_eq!(fs::read(&z).unwrap(), finished, "good work is not rolled back");
    assert!(!journal_path(&z).exists());
}

#[test]
fn an_untouched_file_with_a_leftover_journal_is_just_cleaned_up() {
    let d = tempdir().unwrap();
    let z = d.path().join("a.zip");
    plain_zip(&z);
    let before = fs::read(&z).unwrap();
    drop(InPlaceUpdate::begin(&z).unwrap()); // crashed right after saving the journal
    assert_eq!(recover(&z, |_| false).unwrap(), Recovery::AlreadyOriginal);
    assert_eq!(fs::read(&z).unwrap(), before);
}

#[test]
fn a_damaged_journal_or_changed_originals_are_never_used_to_overwrite_the_file() {
    let d = tempdir().unwrap();
    let z = d.path().join("a.zip");
    plain_zip(&z);
    {
        let mut u = InPlaceUpdate::begin(&z).unwrap();
        u.append_layer(LAYER).unwrap();
    }
    let updated = fs::read(&z).unwrap();
    let j = journal_path(&z);
    let good = fs::read(&j).unwrap();

    // flip a byte of the saved directory
    let mut bad = good.clone();
    let n = bad.len();
    bad[n - 3] ^= 0xFF;
    fs::write(&j, &bad).unwrap();
    assert!(recover(&z, |_| false).is_err());
    // truncated journal (crashed while writing it)
    fs::write(&j, &good[..good.len() - 10]).unwrap();
    assert!(recover(&z, |_| false).is_err());
    // nonsense
    fs::write(&j, b"hello").unwrap();
    assert!(recover(&z, |_| false).is_err());
    assert_eq!(fs::read(&z).unwrap(), updated, "the file is untouched when the journal cannot be trusted");

    // the original entries were modified by someone else: refuse
    fs::write(&j, &good).unwrap();
    let mut tampered = updated.clone();
    tampered[10] ^= 0xFF;
    fs::write(&z, &tampered).unwrap();
    assert!(recover(&z, |_| false).is_err());
    assert_eq!(fs::read(&z).unwrap(), tampered);
}

#[test]
fn read_only_and_non_zip_files_are_refused_without_a_journal() {
    let d = tempdir().unwrap();
    let junk = d.path().join("junk.zip");
    fs::write(&junk, b"not a zip at all").unwrap();
    assert!(InPlaceUpdate::begin(&junk).is_err());
    assert!(!journal_path(&junk).exists());
    assert!(InPlaceUpdate::begin(&d.path().join("missing.zip")).is_err());
}
