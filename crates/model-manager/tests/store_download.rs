use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{atomic::AtomicBool, atomic::Ordering, Arc, Mutex},
    thread,
};

use knowzip_model_manager::*;
use sha2::{Digest, Sha256};
use tempfile::tempdir;

fn sha(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

fn payload(n: usize) -> Vec<u8> {
    let mut v = b"GGUF\x03\0\0\0".to_vec();
    let mut x = 0x9E3779B97F4A7C15u64;
    while v.len() < n {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.push((x >> 24) as u8);
    }
    v
}

#[derive(Clone, Default)]
struct Behavior {
    /// Drop the connection after this many body bytes on the FIRST request.
    drop_first_after: Option<usize>,
    ignore_range: bool,
    /// Serve these bytes instead of the real data (to test checksum failure).
    tamper: bool,
    /// Append junk beyond the advertised size.
    overlong: bool,
}

struct Server {
    port: u16,
    log: Arc<Mutex<Vec<String>>>,
}

fn serve(data: Vec<u8>, b: Behavior) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = Arc::new(Mutex::new(Vec::new()));
    let log2 = log.clone();
    thread::spawn(move || {
        let mut first = true;
        for stream in listener.incoming().flatten() {
            let (data, b, log) = (data.clone(), b.clone(), log2.clone());
            let drop_now = std::mem::take(&mut first);
            thread::spawn(move || handle(stream, &data, &b, &log, drop_now));
        }
    });
    Server { port, log }
}

fn handle(mut s: TcpStream, data: &[u8], b: &Behavior, log: &Mutex<Vec<String>>, is_first: bool) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        match s.read(&mut tmp) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    }
    let req = String::from_utf8_lossy(&buf).to_string();
    let range = req.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("range: bytes=").map(|r| r.trim_end_matches('-').to_string()));
    log.lock().unwrap().push(range.clone().unwrap_or_else(|| "none".into()));
    let mut body = data.to_vec();
    if b.tamper {
        body[100] ^= 0xFF;
    }
    let start: usize = if b.ignore_range { 0 } else { range.as_deref().and_then(|r| r.parse().ok()).unwrap_or(0) };
    if start > body.len() {
        let _ = s.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    let slice = &body[start..];
    let status = if start > 0 { "206 Partial Content" } else { "200 OK" };
    let mut head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n", slice.len() + if b.overlong { 10 } else { 0 });
    if start > 0 {
        head.push_str(&format!("Content-Range: bytes {start}-{}/{}\r\n", body.len() - 1, body.len()));
    }
    head.push_str("\r\n");
    let _ = s.write_all(head.as_bytes());
    match (is_first, b.drop_first_after) {
        (true, Some(n)) => {
            let _ = s.write_all(&slice[..n.min(slice.len())]);
            let _ = s.flush(); // then the connection closes early
        }
        _ => {
            let _ = s.write_all(slice);
            if b.overlong {
                let _ = s.write_all(&[0u8; 10]);
            }
        }
    }
}

fn entry(port: u16, data: &[u8]) -> ModelEntry {
    ModelEntry {
        id: "test-model".into(), kind: Kind::Generation, name: "Test".into(), publisher: "test".into(), license: "apache-2.0".into(),
        params_billion: 0.1, quantization: "Q4".into(), runtime: "llama.cpp (GGUF)".into(), tier: Tier::Optional, notes: String::new(),
        arch: Some(Arch { layers: 2, kv_heads: 2, head_dim: 16, max_context: 2048, hybrid: false }),
        files: vec![ModelFile { name: "m.gguf".into(), url: format!("http://127.0.0.1:{port}/m.gguf"), size_bytes: data.len() as u64, sha256: sha(data) }],
        source: Source { repo: "t/t".into(), revision: "r".into() }, verified: "test".into(),
    }
}

fn run(store: &ModelStore, m: &ModelEntry, cancel: &AtomicBool) -> Result<(), DownloadError> {
    let plan = DownloadPlan::new(store, vec![m.clone()]);
    let bytes = plan.bytes_to_download;
    let approved = plan.approve(bytes).unwrap();
    download(store, &approved, &mut |_| {}, cancel)
}

#[test]
fn full_download_is_verified_and_recorded() {
    let data = payload(2_000_000);
    let srv = serve(data.clone(), Behavior::default());
    let (d, m) = (tempdir().unwrap(), entry(srv.port, &data));
    let store = ModelStore::new(d.path());
    assert_eq!(store.status(&m), Status::NotInstalled);
    let mut last = None;
    let plan = DownloadPlan::new(&store, vec![m.clone()]);
    assert_eq!(plan.bytes_to_download, data.len() as u64);
    let approved = plan.approve(data.len() as u64).unwrap();
    download(&store, &approved, &mut |p| last = Some(p.clone()), &AtomicBool::new(false)).unwrap();
    let p = last.unwrap();
    assert_eq!((p.file_done, p.overall_done, p.overall_total), (data.len() as u64, data.len() as u64, data.len() as u64));
    assert_eq!(store.status(&m), Status::Installed);
    assert_eq!(fs::read(d.path().join("test-model/m.gguf")).unwrap(), data);
    assert!(!d.path().join("test-model/m.gguf.part").exists());
    // downloading again is a no-op and does not hit the network
    let before = srv.log.lock().unwrap().len();
    run(&store, &m, &AtomicBool::new(false)).unwrap();
    assert_eq!(srv.log.lock().unwrap().len(), before);
}

#[test]
fn consent_must_match_the_size_shown() {
    let data = payload(10_000);
    let d = tempdir().unwrap();
    let store = ModelStore::new(d.path());
    let m = entry(1, &data);
    let plan = DownloadPlan::new(&store, vec![m.clone()]);
    assert!(matches!(plan.clone().approve(0), Err(DownloadError::ConsentMismatch { .. })));
    assert!(matches!(plan.clone().approve(9_999), Err(DownloadError::ConsentMismatch { .. })));
    assert!(plan.approve(10_000).is_ok());
    // a partial download reduces the size the user is asked to approve
    fs::create_dir_all(d.path().join("test-model")).unwrap();
    fs::write(d.path().join("test-model/m.gguf.part"), &data[..4_000]).unwrap();
    assert_eq!(DownloadPlan::new(&store, vec![m]).bytes_to_download, 6_000);
}

#[test]
fn interrupted_download_resumes_with_range_requests() {
    let data = payload(1_500_000);
    let srv = serve(data.clone(), Behavior::default());
    let (d, m) = (tempdir().unwrap(), entry(srv.port, &data));
    let store = ModelStore::new(d.path());
    fs::create_dir_all(d.path().join("test-model")).unwrap();
    fs::write(d.path().join("test-model/m.gguf.part"), &data[..600_000]).unwrap();
    assert_eq!(store.status(&m), Status::Partial { bytes: 600_000 });
    run(&store, &m, &AtomicBool::new(false)).unwrap();
    assert_eq!(srv.log.lock().unwrap().as_slice(), ["600000"]);
    assert_eq!(fs::read(d.path().join("test-model/m.gguf")).unwrap(), data);
}

#[test]
fn dropped_connection_is_retried_and_resumed() {
    let data = payload(1_000_000);
    let srv = serve(data.clone(), Behavior { drop_first_after: Some(300_000), ..Default::default() });
    let (d, m) = (tempdir().unwrap(), entry(srv.port, &data));
    let store = ModelStore::new(d.path());
    run(&store, &m, &AtomicBool::new(false)).unwrap();
    let log = srv.log.lock().unwrap().clone();
    assert_eq!(log.len(), 2, "{log:?}");
    assert_eq!(log[0], "none");
    assert!(log[1].parse::<u64>().unwrap() > 0, "second request must resume: {log:?}");
    assert_eq!(store.status(&m), Status::Installed);
}

#[test]
fn server_that_ignores_range_restarts_cleanly() {
    let data = payload(800_000);
    let srv = serve(data.clone(), Behavior { ignore_range: true, ..Default::default() });
    let (d, m) = (tempdir().unwrap(), entry(srv.port, &data));
    let store = ModelStore::new(d.path());
    fs::create_dir_all(d.path().join("test-model")).unwrap();
    fs::write(d.path().join("test-model/m.gguf.part"), &data[..100_000]).unwrap();
    run(&store, &m, &AtomicBool::new(false)).unwrap();
    assert_eq!(fs::read(d.path().join("test-model/m.gguf")).unwrap(), data, "no duplicated prefix");
}

#[test]
fn corrupted_or_oversized_downloads_are_rejected() {
    let data = payload(500_000);
    let srv = serve(data.clone(), Behavior { tamper: true, ..Default::default() });
    let (d, m) = (tempdir().unwrap(), entry(srv.port, &data));
    let store = ModelStore::new(d.path());
    let err = run(&store, &m, &AtomicBool::new(false)).unwrap_err();
    assert!(matches!(err, DownloadError::Store(StoreError::ChecksumMismatch { .. })), "{err}");
    assert!(!d.path().join("test-model/m.gguf").exists() && !d.path().join("test-model/m.gguf.part").exists());
    assert_eq!(store.status(&m), Status::NotInstalled);

    let srv = serve(data.clone(), Behavior { overlong: true, ..Default::default() });
    let m2 = entry(srv.port, &data);
    let d2 = tempdir().unwrap();
    assert!(run(&ModelStore::new(d2.path()), &m2, &AtomicBool::new(false)).is_err());
    assert!(!d2.path().join("test-model/m.gguf").exists());
}

#[test]
fn cancel_keeps_progress_and_a_second_run_finishes() {
    let data = payload(3_000_000);
    let srv = serve(data.clone(), Behavior::default());
    let (d, m) = (tempdir().unwrap(), entry(srv.port, &data));
    let store = ModelStore::new(d.path());
    let cancel = AtomicBool::new(false);
    let plan = DownloadPlan::new(&store, vec![m.clone()]);
    let approved = plan.approve(data.len() as u64).unwrap();
    let r = download(&store, &approved, &mut |p| { if p.file_done > 500_000 { cancel.store(true, Ordering::Relaxed); } }, &cancel);
    assert!(matches!(r, Err(DownloadError::Cancelled)));
    let Status::Partial { bytes } = store.status(&m) else { panic!("{:?}", store.status(&m)) };
    assert!(bytes > 0 && bytes < data.len() as u64);
    run(&store, &m, &AtomicBool::new(false)).unwrap();
    assert_eq!(srv.log.lock().unwrap().last().unwrap(), &bytes.to_string());
    assert_eq!(store.status(&m), Status::Installed);
}

#[test]
fn insecure_remote_urls_are_refused() {
    let data = payload(1000);
    let d = tempdir().unwrap();
    let mut m = entry(1, &data);
    m.files[0].url = "http://example.com/resolve/abc/m.gguf".into();
    let r = run(&ModelStore::new(d.path()), &m, &AtomicBool::new(false));
    assert!(matches!(r, Err(DownloadError::InsecureUrl(_))), "{r:?}");
}

// ------------------------------------------------------------------ store

fn install_directly(store: &ModelStore, m: &ModelEntry, data: &[u8]) {
    let dir = store.model_dir(&m.id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(&m.files[0].name), data).unwrap();
}

#[test]
fn store_status_verify_remove_and_active() {
    let data = payload(50_000);
    let (d, m) = (tempdir().unwrap(), entry(1, &data));
    let store = ModelStore::new(d.path());
    let catalog = Catalog { schema: 1, generated: String::new(), models: vec![m.clone()] };
    assert!(store.set_active(&catalog, "test-model").is_err(), "cannot activate what is not installed");
    assert!(matches!(store.set_active(&catalog, "nope"), Err(StoreError::UnknownModel(_))));

    install_directly(&store, &m, &data);
    assert_eq!(store.status(&m), Status::Present, "files placed by hand are not yet verified");
    assert!(store.verify(&m).unwrap().is_empty());
    assert_eq!(store.status(&m), Status::Installed);
    store.set_active(&catalog, "test-model").unwrap();
    assert_eq!(store.active(Kind::Generation).as_deref(), Some("test-model"));
    assert!(store.primary_file(&catalog, "test-model").unwrap().ends_with("m.gguf"));
    assert_eq!(store.usage()[0].0, "test-model");

    // same size, different bytes: caught by verify, record removed
    let mut bad = data.clone();
    bad[1000] ^= 1;
    fs::write(d.path().join("test-model/m.gguf"), &bad).unwrap();
    let problems = store.verify(&m).unwrap();
    assert!(problems[0].contains("does not match"), "{problems:?}");
    assert_eq!(store.status(&m), Status::Present);
    // wrong size is reported as corrupt without hashing
    fs::write(d.path().join("test-model/m.gguf"), &data[..10]).unwrap();
    assert!(matches!(store.status(&m), Status::Corrupt(_)));

    install_directly(&store, &m, &data);
    store.verify(&m).unwrap();
    assert!(store.remove("test-model").unwrap() > 0);
    assert_eq!(store.status(&m), Status::NotInstalled);
    assert_eq!(store.active(Kind::Generation), None, "removing the active model clears the selection");
    assert!(store.remove("../x").is_err());
    assert_eq!(store.remove("never-installed").unwrap(), 0);
}

#[test]
fn import_local_gguf_models() {
    let d = tempdir().unwrap();
    let store = ModelStore::new(d.path().join("models"));
    let catalog = Catalog { schema: 1, generated: String::new(), models: vec![] };
    let good = d.path().join("my model.gguf");
    fs::write(&good, payload(4096)).unwrap();
    let m = store.import_gguf(&good, "My Model 7B!").unwrap();
    assert_eq!(m.id, "custom-my-model-7b");
    assert_eq!(m.license, "unknown", "licenses of imported models are never assumed");
    assert_eq!(store.custom_models(), vec![m.clone()]);
    store.set_active(&catalog, &m.id).unwrap();
    assert!(store.primary_file(&catalog, &m.id).unwrap().is_file());
    // not a GGUF
    let bad = d.path().join("x.bin");
    fs::write(&bad, b"hello world, not a model").unwrap();
    assert!(store.import_gguf(&bad, "x").is_err());
    fs::write(&bad, b"GGUF\x63\0\0\0rest").unwrap();
    assert!(store.import_gguf(&bad, "x").is_err(), "unsupported version");
    fs::write(&bad, b"GG").unwrap();
    assert!(store.import_gguf(&bad, "x").is_err());
    assert!(store.import_gguf(&good, "!!!").is_err(), "name must contain something usable");
    // removable like any other model
    assert!(store.remove(&m.id).unwrap() > 0);
    assert!(store.custom_models().is_empty());
}

#[test]
fn offline_bundles_round_trip_and_reject_tampering() {
    let data = payload(80_000);
    let m = entry(1, &data);
    let catalog = Catalog { schema: 1, generated: String::new(), models: vec![m.clone()] };
    let (a, b, bundle) = (tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap());
    let src = ModelStore::new(a.path());
    install_directly(&src, &m, &data);
    src.export_bundle(&catalog, &["test-model"], bundle.path()).unwrap();
    assert!(bundle.path().join("bundle.json").is_file());

    let dst = ModelStore::new(b.path());
    assert_eq!(dst.import_bundle(&catalog, bundle.path()).unwrap(), ["test-model"]);
    assert_eq!(dst.status(&m), Status::Installed);

    // a modified file in the bundle is rejected against the CATALOGUE checksum
    let c = tempdir().unwrap();
    let evil = bundle.path().join("test-model/m.gguf");
    let mut bytes = fs::read(&evil).unwrap();
    bytes[500] ^= 0xFF;
    fs::write(&evil, bytes).unwrap();
    assert!(matches!(ModelStore::new(c.path()).import_bundle(&catalog, bundle.path()), Err(StoreError::ChecksumMismatch { .. })));
    assert_eq!(ModelStore::new(c.path()).status(&m), Status::NotInstalled);
    // bundles cannot smuggle in models that are not in the catalogue
    fs::write(bundle.path().join("bundle.json"), br#"{"schema":1,"models":["../../etc"]}"#).unwrap();
    assert!(matches!(ModelStore::new(c.path()).import_bundle(&catalog, bundle.path()), Err(StoreError::UnknownModel(_))));
    // exporting something not installed fails
    assert!(ModelStore::new(c.path()).export_bundle(&catalog, &["test-model"], &c.path().join("out")).is_err());
    let _: &Path = c.path();
}
