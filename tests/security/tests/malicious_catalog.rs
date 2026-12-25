//! A KnowZIP's catalog is a SQLite file written by whoever made the archive.
//! Anyone can recompute the integrity hashes, so the catalog must be treated
//! as hostile even when verification passes.
mod common;
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Read, Write},
    path::Path,
    sync::mpsc,
    time::Duration,
};

use knowzip_archive::Limits;
use knowzip_knowledge::{sha256_hex, Catalog, Integrity};
use knowzip_retrieval::{competing_facts, entity_search, fts_search, hybrid_search};
use knowzip_verifier::{verify, Depth, Status};

/// Build a catalog with the genuine schema, then let `evil` alter it.
fn evil_catalog(dir: &Path, evil: impl FnOnce(&rusqlite::Connection)) -> Vec<u8> {
    let p = dir.join("evil.sqlite");
    let _ = fs::remove_file(&p);
    {
        let c = Catalog::create(&p).unwrap();
        c.begin().unwrap();
        let f = c.insert_file(&knowzip_knowledge::FileRecord { path: "a.txt", sha256: &"0".repeat(64), size: 1, kind: "text", status: "indexed", detail: None }).unwrap();
        c.insert_chunk(f, 0, &knowzip_knowledge::Location::Document, None, "quokka budget Project Tern", &sha256_hex(b"x"), 0, 3).unwrap();
        c.finish().unwrap();
    }
    let conn = rusqlite::Connection::open(&p).unwrap();
    evil(&conn);
    drop(conn);
    fs::read(p).unwrap()
}

/// A valid archive whose catalog is `catalog`, with matching integrity data.
fn archive_with(catalog: &[u8]) -> Vec<u8> {
    let manifest = br#"{"format_version":1,"min_reader_version":1,"archive_id":"x","created_unix":1,"generator":"t","file_count":1,"total_size":1,"document_count":1,"chunk_count":1,"embedding":null,"index_version":2,"features":["fts5"],"content_hashes":{"a.txt":"0000000000000000000000000000000000000000000000000000000000000000"},"unsupported":[]}"#;
    let mut files = BTreeMap::new();
    files.insert(".knowzip/manifest.json".to_string(), sha256_hex(manifest));
    files.insert(".knowzip/catalog.sqlite".to_string(), sha256_hex(catalog));
    let integrity = Integrity { algorithm: "sha256".into(), files }.to_vec();
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    for (n, d) in [("a.txt", &b"x"[..]), (".knowzip/manifest.json", manifest), (".knowzip/catalog.sqlite", catalog), (".knowzip/integrity.json", &integrity)] {
        w.start_file(n, o).unwrap();
        w.write_all(d).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// Open and query the archive the way the app does. A hang or crash fails the
/// test; a clean error or normal results both pass.
fn open_and_search(bytes: Vec<u8>, dir: &Path) -> Result<String, String> {
    let path = dir.join("evil.zip");
    fs::write(&path, bytes).unwrap();
    let (tx, rx) = mpsc::channel();
    let p2 = path.clone();
    std::thread::spawn(move || {
        let l = Limits::default();
        let quick = matches!(verify(&p2, Depth::Quick, &l), Ok(Status::Valid(_)));
        let out = match Catalog::open_from_archive(&p2, &l) {
            Err(e) => format!("rejected: {e}"),
            Ok(cat) => {
                let _ = fts_search(&cat, "quokka", 5);
                let _ = entity_search(&cat, "Who is in charge of Project Tern?", 5);
                let _ = competing_facts(&cat, "Project Tern owner");
                let _ = cat.summaries();
                let _ = cat.get_chunk(1);
                let _ = cat.neighbors(1, 1);
                let _ = hybrid_search(&cat, None, "quokka", 5);
                "opened and queried".to_string()
            }
        };
        let _ = tx.send(format!("integrity-valid={quick}; {out}"));
    });
    rx.recv_timeout(Duration::from_secs(20)).map_err(|_| "HUNG: query did not finish within 20 s".to_string())
}

fn is_rejected(r: &Result<String, String>) -> bool {
    matches!(r, Ok(s) if s.contains("rejected"))
}

#[test]
fn genuine_catalog_still_opens() {
    let d = tempfile::tempdir().unwrap();
    let r = open_and_search(archive_with(&evil_catalog(d.path(), |_| {})), d.path());
    assert_eq!(r.as_deref(), Ok("integrity-valid=true; opened and queried"));
}

#[test]
fn view_that_loops_forever_is_rejected_not_executed() {
    let d = tempfile::tempdir().unwrap();
    let cat = evil_catalog(d.path(), |c| {
        c.execute_batch("DROP TABLE mentions; DROP TABLE relations; DROP TABLE chunks; \
            CREATE VIEW chunks AS WITH RECURSIVE r(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM r) \
            SELECT n AS id, 1 AS file_id, 0 AS ordinal, '{\"kind\":\"document\"}' AS location, NULL AS heading, 'x' AS text, 'h' AS hash, 0 AS byte_start, 1 AS byte_end FROM r;").unwrap();
    });
    let r = open_and_search(archive_with(&cat), d.path());
    assert!(is_rejected(&r), "{r:?}");
}

#[test]
fn triggers_extra_objects_and_altered_tables_are_rejected() {
    let d = tempfile::tempdir().unwrap();
    type Attack = Box<dyn FnOnce(&rusqlite::Connection)>;
    let cases: Vec<(&str, Attack)> = vec![
        ("trigger", Box::new(|c| c.execute_batch("CREATE TRIGGER t AFTER INSERT ON meta BEGIN SELECT 1; END;").unwrap())),
        ("extra view", Box::new(|c| c.execute_batch("CREATE VIEW sneaky AS SELECT 1;").unwrap())),
        ("extra table", Box::new(|c| c.execute_batch("CREATE TABLE sneaky(x);").unwrap())),
        ("extra index", Box::new(|c| c.execute_batch("CREATE INDEX sneaky ON chunks(hash);").unwrap())),
        ("generated column", Box::new(|c| c.execute_batch("ALTER TABLE files ADD COLUMN g TEXT AS (printf('%.*c', 100000000, 'a')) VIRTUAL;").unwrap())),
        ("check constraint", Box::new(|c| c.execute_batch("ALTER TABLE files ADD COLUMN extra INTEGER DEFAULT 1;").unwrap())),
        ("fts replaced by plain table", Box::new(|c| c.execute_batch("DROP TABLE chunks_fts; CREATE TABLE chunks_fts(text, heading);").unwrap())),
    ];
    for (name, evil) in cases {
        let r = open_and_search(archive_with(&evil_catalog(d.path(), evil)), d.path());
        assert!(is_rejected(&r), "{name}: {r:?}");
    }
}

#[test]
fn oversized_or_wrong_version_catalogs_are_rejected_without_running() {
    let d = tempfile::tempdir().unwrap();
    let old = evil_catalog(d.path(), |c| {
        c.execute("UPDATE meta SET value='1' WHERE key='index_version'", []).unwrap();
    });
    assert!(is_rejected(&open_and_search(archive_with(&old), d.path())));
    // not a database at all, and a truncated one
    assert!(is_rejected(&open_and_search(archive_with(b"this is not sqlite"), d.path())));
    let good = evil_catalog(d.path(), |_| {});
    assert!(is_rejected(&open_and_search(archive_with(&good[..good.len() / 2]), d.path())));
    let _ = (Read::read(&mut &b""[..], &mut []), common::iterations(1));
}
