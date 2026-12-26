use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    thread,
};

use knowzip_desktop::{core::Core, settings::*};
use tempfile::tempdir;

fn core_in(dir: &Path) -> Core {
    let c = Core::new(dir.join("config"));
    let mut s = c.settings();
    s.model_dir = Some(dir.join("models"));
    s.backend = Backend::Ollama;
    s.ollama_endpoint = "http://127.0.0.1:9".into(); // nothing listens here
    c.update_settings(s).unwrap();
    c
}

fn sample_folder(dir: &Path) -> PathBuf {
    let f = dir.join("docs");
    fs::create_dir_all(f.join("sub")).unwrap();
    fs::write(f.join("policy.txt"), "Full-time staff receive 27 days of annual leave.\n\nNew parents may take 16 weeks of parental leave.\n").unwrap();
    fs::write(f.join("sub/notes.md"), "# Quokkas\nThe quokka lives on Rottnest Island.\n").unwrap();
    fs::write(f.join("blob.bin"), [0u8, 1, 2, 3, 0, 255]).unwrap();
    f
}

fn plain_zip(dir: &Path) -> PathBuf {
    let p = dir.join("plain.zip");
    let mut z = zip::ZipWriter::new(fs::File::create(&p).unwrap());
    for (n, d) in [("b.txt", b"second".as_slice()), ("A.txt", b"first"), ("data.bin", &[0u8, 1, 2])] {
        z.start_file(n, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(d).unwrap();
    }
    z.finish().unwrap();
    p
}

fn nocancel() -> AtomicBool {
    AtomicBool::new(false)
}

// ------------------------------------------------------------------ settings

#[test]
fn settings_defaults_clamping_and_persistence() {
    let d = tempdir().unwrap();
    let s = Settings::default();
    assert!(s.embed_by_default && s.max_sources == 3 && s.backend == Backend::Auto);
    let wild = Settings { context_tokens: 5, max_sources: 99, max_answer_tokens: 999_999, ollama_model: "  ".into(), ..Default::default() }.sanitized();
    assert_eq!((wild.context_tokens, wild.max_sources, wild.max_answer_tokens), (400, 8, 2000));
    assert_eq!(wild.ollama_model, "qwen3:0.6b");
    // round trip, and a corrupted file falls back to defaults instead of crashing
    let c = Core::new(d.path().to_path_buf());
    let mut s = c.settings();
    s.performance = Performance::Maximum;
    c.update_settings(s).unwrap();
    assert_eq!(Core::new(d.path().to_path_buf()).settings().performance, Performance::Maximum);
    fs::write(d.path().join("settings.json"), b"{ not json").unwrap();
    assert_eq!(Core::new(d.path().to_path_buf()).settings(), Settings::default());
    // unknown or missing fields are tolerated (older/newer versions)
    fs::write(d.path().join("settings.json"), br#"{"max_sources": 5, "future_option": true}"#).unwrap();
    assert_eq!(Core::new(d.path().to_path_buf()).settings().max_sources, 5);
    let mut r = Settings::default();
    for i in 0..15 {
        r.note_recent(Path::new(&format!("/z/{i}.zip")));
    }
    r.note_recent(Path::new("/z/3.zip"));
    assert_eq!((r.recent.len(), r.recent[0].as_str()), (10, "/z/3.zip"));
    assert_eq!(r.recent.iter().filter(|x| *x == "/z/3.zip").count(), 1);
}

// ------------------------------------------------------------------ archives

#[test]
fn opens_plain_zip_and_previews_files_safely() {
    let d = tempdir().unwrap();
    let c = core_in(d.path());
    let a = c.open_archive(&plain_zip(d.path())).unwrap();
    assert_eq!((a.knowledge.status.as_str(), a.file_count), ("none", 3));
    assert_eq!(a.entries.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), ["A.txt", "b.txt", "data.bin"], "sorted case-insensitively");
    assert_eq!(c.settings().recent.len(), 1);

    assert_eq!(c.preview("b.txt").unwrap().text, "second");
    assert!(c.preview("b.txt").unwrap().summary.is_none(), "no index, so no stored summary");
    let bin = c.preview("data.bin").unwrap();
    assert_eq!((bin.kind.as_str(), bin.text.as_str()), ("binary", ""));
    assert!(c.preview("../../etc/passwd").is_err(), "only entries of the open archive can be previewed");
    assert!(c.preview("nope.txt").is_err());
    assert!(c.search("x", "keyword", 5).unwrap_err().contains("index"), "no index yet");
    assert!(c.open_archive(&d.path().join("missing.zip")).is_err());
    fs::write(d.path().join("junk.zip"), b"not a zip").unwrap();
    assert!(c.open_archive(&d.path().join("junk.zip")).unwrap_err().contains("cannot open"));
}

#[test]
fn large_previews_are_truncated() {
    let d = tempdir().unwrap();
    let c = core_in(d.path());
    let p = d.path().join("big.zip");
    let mut z = zip::ZipWriter::new(fs::File::create(&p).unwrap());
    z.start_file("big.txt", zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).unwrap();
    z.write_all("line of text\n".repeat(100_000).as_bytes()).unwrap();
    z.finish().unwrap();
    c.open_archive(&p).unwrap();
    let pv = c.preview("big.txt").unwrap();
    assert!(pv.truncated && pv.text.len() <= 200 * 1024 && pv.size == 1_300_000);
}

#[test]
fn creating_and_indexing_archives_never_touches_the_original() {
    let d = tempdir().unwrap();
    let c = core_in(d.path());
    let folder = sample_folder(d.path());
    let made = c.create_archive(std::slice::from_ref(&folder), &d.path().join("made.zip"), false, &mut |_| {}, &nocancel()).unwrap();
    assert_eq!((made.knowledge.status.as_str(), made.knowledge.documents, made.file_count), ("ready", 2, 3));
    assert!(made.knowledge.unsupported.iter().any(|u| u.path == "blob.bin"), "unsupported files are reported");
    assert!(!made.knowledge.semantic.in_archive);

    // index a plain zip: new file written, source bytes unchanged
    let plain = plain_zip(d.path());
    let before = fs::read(&plain).unwrap();
    let mut stages = vec![];
    let out = d.path().join("plain.knowzip.zip");
    let ix = c.index_archive(&plain, &out, false, &mut |p| stages.push(p.stage), &nocancel()).unwrap();
    assert_eq!(ix.knowledge.status, "ready");
    assert_eq!(fs::read(&plain).unwrap(), before);
    assert!(stages.contains(&"indexing".to_string()) && stages.contains(&"verifying".to_string()));
    // refuses to overwrite the source
    assert!(c.index_archive(&plain, &plain, false, &mut |_| {}, &nocancel()).unwrap_err().contains("never overwrites"));
    // and refuses an existing output file
    assert!(c.index_archive(&plain, &out, false, &mut |_| {}, &nocancel()).is_err());
    // cancellation leaves nothing behind
    let cancel = AtomicBool::new(true);
    let target = d.path().join("cancelled.zip");
    assert!(c.index_archive(&plain, &target, false, &mut |_| {}, &cancel).is_err());
    assert!(!target.exists());
}

#[test]
fn semantic_indexing_needs_the_embedding_model_and_says_so() {
    let d = tempdir().unwrap();
    let c = core_in(d.path()); // empty model folder
    let e = c.create_archive(&[sample_folder(d.path())], &d.path().join("x.zip"), true, &mut |_| {}, &nocancel()).unwrap_err();
    assert!(e.contains("not installed") && e.contains("Models"), "{e}");
    assert!(!d.path().join("x.zip").exists());
}

#[test]
fn keyword_search_and_modes() {
    let d = tempdir().unwrap();
    let c = core_in(d.path());
    c.create_archive(&[sample_folder(d.path())], &d.path().join("k.zip"), false, &mut |_| {}, &nocancel()).unwrap();
    let pv = c.preview("sub/notes.md").unwrap();
    assert!(pv.summary.as_deref().unwrap().contains("quokka"), "stored summary comes with the preview: {pv:?}");
    assert_eq!(pv.outline, ["Quokkas"]);
    assert!(c.open_archive(&d.path().join("k.zip")).unwrap().knowledge.entities > 0);
    let hits = c.search("quokka island", "keyword", 5).unwrap();
    assert_eq!(hits[0].path, "sub/notes.md");
    assert!(hits[0].snippet.contains("[quokka]") || hits[0].snippet.contains("[Island]") || hits[0].snippet.contains("[island]"));
    assert_eq!(hits[0].found_by, ["keyword"]);
    // hybrid degrades to keyword without embeddings; meaning-only is refused clearly
    assert_eq!(c.search("annual leave", "hybrid", 5).unwrap()[0].path, "policy.txt");
    assert!(c.search("annual leave", "meaning", 5).unwrap_err().contains("not available"));
    assert!(c.search("", "keyword", 5).unwrap().is_empty());
    assert!(c.search("\" OR NEAR(", "keyword", 5).is_ok());
}

// ------------------------------------------------------------------ Q&A

/// A minimal Ollama look-alike: /api/tags and a streaming /api/chat.
fn fake_ollama(reply: &'static str) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            thread::spawn(move || {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut tmp) { Ok(0) | Err(_) => return, Ok(n) => buf.extend_from_slice(&tmp[..n]) }
                }
                let head = String::from_utf8_lossy(&buf).to_string();
                // read the request body so the client can finish sending
                if let Some(cl) = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ").and_then(|v| v.trim().parse::<usize>().ok())) {
                    let have = buf.len() - buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap() - 4;
                    let mut rest = vec![0u8; cl.saturating_sub(have)];
                    let _ = s.read_exact(&mut rest);
                }
                let body = if head.starts_with("GET /api/tags") {
                    "{\"models\":[]}".to_string()
                } else {
                    let mut out = String::new();
                    for w in reply.split_inclusive(' ') {
                        out.push_str(&format!("{{\"message\":{{\"content\":{}}},\"done\":false}}\n", serde_json::to_string(w).unwrap()));
                    }
                    out.push_str("{\"message\":{\"content\":\"\"},\"done\":true}\n");
                    out
                };
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            });
        }
    });
    port
}

fn core_with_model(dir: &Path, port: u16) -> Core {
    let c = core_in(dir);
    let mut s = c.settings();
    s.ollama_endpoint = format!("http://127.0.0.1:{port}");
    c.update_settings(s).unwrap();
    c
}

#[test]
fn asking_streams_verifies_and_reports_evidence() {
    let d = tempdir().unwrap();
    let port = fake_ollama("Full-time staff receive 27 days of annual leave [S1].");
    let c = core_with_model(d.path(), port);
    c.create_archive(&[sample_folder(d.path())], &d.path().join("q.zip"), false, &mut |_| {}, &nocancel()).unwrap();

    let mut streamed = String::new();
    let mut statuses: Vec<String> = vec![];
    let a = c.ask("How many days of annual leave do full-time staff receive?", None, &mut |s| statuses.push(s.to_string()), &mut |t| { streamed.push_str(t); true }).unwrap();
    assert_eq!(statuses, ["Looking through the files…", "Writing the answer…"], "status messages arrive in order, once each");
    assert!(a.used_model && !a.abstained);
    assert_eq!(streamed, "Full-time staff receive 27 days of annual leave [S1].");
    assert_eq!(a.evidence.level, "strong", "{:?}", a.evidence);
    assert_eq!(a.citations.len(), 1);
    assert_eq!((a.citations[0].support.as_str(), a.citations[0].path.as_deref()), ("verified", Some("policy.txt")));
    assert!(a.citations[0].passage.as_deref().unwrap().contains("27 days"));
    assert!(a.sources[0].text.contains("annual leave"));
    assert!(a.model.as_deref().unwrap().contains("ollama"));

    // a model that invents a number is flagged, not trusted
    let port = fake_ollama("Full-time staff receive 99 days of annual leave [S1].");
    let c = core_with_model(d.path(), port);
    c.open_archive(&d.path().join("q.zip")).unwrap();
    let bad = c.ask("How many days of annual leave do full-time staff receive?", None, &mut |_| {}, &mut |_| true).unwrap();
    assert_eq!(bad.evidence.level, "insufficient");
    assert_eq!(bad.citations[0].support, "unsupported");
    assert!(bad.text.contains("[S1?]"));

    // abstention
    let c = core_with_model(d.path(), fake_ollama("INSUFFICIENT_EVIDENCE"));
    c.open_archive(&d.path().join("q.zip")).unwrap();
    let none = c.ask("How many days of annual leave do full-time staff receive?", None, &mut |_| {}, &mut |_| true).unwrap();
    assert!(none.abstained && none.text.is_empty());

    // cancellation from the UI: the callback returns false
    let c = core_with_model(d.path(), fake_ollama("one two three four five six seven eight nine ten"));
    c.open_archive(&d.path().join("q.zip")).unwrap();
    let mut n = 0;
    c.ask("How many days of annual leave do full-time staff receive?", None, &mut |_| {}, &mut |_| { n += 1; n < 3 }).unwrap();
    assert_eq!(n, 3);

    assert!(c.ask("   ", None, &mut |_| {}, &mut |_| true).is_err());
}

#[test]
fn without_a_model_the_app_still_returns_passages() {
    let d = tempdir().unwrap();
    let c = core_in(d.path()); // Ollama endpoint points nowhere
    c.create_archive(&[sample_folder(d.path())], &d.path().join("q.zip"), false, &mut |_| {}, &nocancel()).unwrap();
    let a = c.ask("How many days of annual leave do full-time staff receive?", None, &mut |_| {}, &mut |_| panic!("no model")).unwrap();
    assert!(!a.used_model && !a.sources.is_empty());
    assert!(c.ask("anything", None, &mut |_| {}, &mut |_| true).is_ok());
    // asking before opening anything is a clear error
    let fresh = core_in(tempdir().unwrap().path());
    assert!(fresh.ask("hello there", None, &mut |_| {}, &mut |_| true).unwrap_err().contains("open a ZIP"));
    // native backend requested but this build/model is absent: an explanation, not a crash
    let mut s = c.settings();
    s.backend = Backend::Native;
    c.update_settings(s).unwrap();
    assert!(c.ask("How many days of annual leave?", None, &mut |_| {}, &mut |_| true).is_err());
}

// ------------------------------------------------------------------ models

#[test]
fn models_overview_plans_consent_and_import() {
    let d = tempdir().unwrap();
    let c = core_in(d.path());
    let m = c.models();
    assert!(m.models.iter().any(|r| r.id == "multilingual-e5-small-int8" && r.status == "not_installed" && r.kind == "embedding"));
    let gen: Vec<_> = m.models.iter().filter(|r| r.kind == "generation").collect();
    assert!(gen.len() >= 5 && gen.iter().all(|r| r.fit.is_some() && !r.license.is_empty()));
    assert!(m.hardware.ram_bytes > 0 && m.hardware.model_budget_bytes > 0 && !m.hardware.budget_explanation.is_empty());
    if let Some(rec) = &m.recommended {
        assert!(m.models.iter().find(|r| &r.id == rec).unwrap().recommended);
    }
    assert_eq!(m.native_backend, cfg!(feature = "llama"));

    // the plan shows exactly what will be fetched, and consent must match it
    let plan = c.download_plan(&["qwen3-0.6b-q4_k_m".into()]).unwrap();
    assert!(plan.bytes_to_download > 300_000_000 && plan.items[0].source.starts_with("huggingface.co/"));
    assert!(c.download_plan(&["nope".into()]).is_err());
    let e = c.download(&["qwen3-0.6b-q4_k_m".into()], plan.bytes_to_download - 1, &mut |_| {}, &nocancel()).unwrap_err();
    assert!(e.contains("confirmed"), "{e}");
    assert!(!d.path().join("models/qwen3-0.6b-q4_k_m").exists(), "nothing is created without valid consent");

    // import, activate, remove
    let gguf = d.path().join("m.gguf");
    fs::write(&gguf, b"GGUF\x03\0\0\0 pretend weights").unwrap();
    let id = c.import_gguf(&gguf, "My Test Model").unwrap();
    assert_eq!(id, "custom-my-test-model");
    c.use_model(&id).unwrap();
    let row = c.models().models.into_iter().find(|r| r.id == id).unwrap();
    assert!(row.active && row.license == "unknown" && row.status == "imported");
    assert!(c.use_model("qwen3-0.6b-q4_k_m").is_err(), "cannot activate what is not installed");
    assert!(c.remove_model(&id).unwrap() > 0);
    assert!(c.import_gguf(&d.path().join("junk.gguf"), "x").is_err());
}

#[test]
fn cache_listing_and_clearing() {
    let d = tempdir().unwrap();
    let c = core_in(d.path());
    fs::create_dir_all(d.path().join("models/some-model")).unwrap();
    fs::write(d.path().join("models/some-model/file.gguf.part"), vec![0u8; 5000]).unwrap();
    fs::write(d.path().join("models/some-model/keep.txt"), b"x").unwrap();
    c.open_archive(&plain_zip(d.path())).unwrap();
    let info = c.cache_info();
    assert_eq!((info.partial_files, info.partial_download_bytes, info.recent_archives), (1, 5000, 1));
    let after = c.clear_cache().unwrap();
    assert_eq!((after.partial_files, after.recent_archives), (0, 0));
    assert!(d.path().join("models/some-model/keep.txt").exists(), "only unfinished downloads are removed");
}

// ------------------------------------------------- memory, estimates, in place

fn installed_model_root() -> Option<PathBuf> {
    let root = knowzip_model_manager::default_root();
    let store = knowzip_model_manager::ModelStore::new(&root);
    let cat = knowzip_model_manager::Catalog::builtin();
    knowzip_model_manager::preferred_embedding(&store, &cat).map(|_| root)
}

#[test]
fn idle_models_are_unloaded_but_never_during_a_job_or_when_disabled() {
    use std::time::{Duration, Instant};
    let Some(root) = installed_model_root() else { return eprintln!("skipped: embedding model not installed") };
    let d = tempdir().unwrap();
    let c = Core::new(d.path().join("config"));
    let mut s = c.settings();
    s.model_dir = Some(root);
    s.unload_after_minutes = 2;
    c.update_settings(s).unwrap();
    let folder = sample_folder(d.path());

    // while a build runs, the embedder is in use and must refuse to unload
    let mut checked = false;
    c.create_archive(std::slice::from_ref(&folder), &d.path().join("a.zip"), true, &mut |p| {
        if p.stage == "embedding" && !checked {
            checked = true;
            assert!(c.loaded_models().0);
            assert!(!c.unload_models(), "a model in use must not be unloaded");
            assert!(!c.unload_idle(Instant::now() + Duration::from_secs(3600)));
        }
    }, &nocancel()).unwrap();
    assert!(checked, "the embedding stage was never reported");
    assert!(c.loaded_models().0, "the model stays loaded after the job for quick follow-up searches");

    // not idle long enough: kept. Idle past the limit: freed.
    assert!(!c.unload_idle(Instant::now() + Duration::from_secs(60)));
    assert!(c.loaded_models().0);
    assert!(c.unload_idle(Instant::now() + Duration::from_secs(121)));
    assert!(!c.loaded_models().0);
    assert!(!c.unload_idle(Instant::now() + Duration::from_secs(9999)), "nothing left to free");

    // it reloads transparently when needed again
    let reopened = c.open_archive(&d.path().join("a.zip")).unwrap();
    assert!(c.loaded_models().0, "{:?}", reopened.knowledge.semantic);

    // 0 means never
    let mut s = c.settings();
    s.unload_after_minutes = 0;
    c.update_settings(s).unwrap();
    assert!(!c.unload_idle(Instant::now() + Duration::from_secs(86_400)));
    assert!(c.loaded_models().0);
    // manual unload frees it immediately
    assert!(c.unload_models());
    assert!(!c.loaded_models().0);
}

#[test]
fn performance_modes_map_to_threads_without_spin_waiting() {
    let e = Settings::embed_options(Performance::Efficient);
    assert_eq!((e.threads, e.spin_wait), (Some(1), false));
    assert_eq!(Settings::embed_options(Performance::Balanced).threads, Some(2));
    let m = Settings::embed_options(Performance::Maximum);
    assert_eq!((m.threads, m.spin_wait), (None, false));
    let wild = Settings { unload_after_minutes: 99_999, embed_per_sec: Some(f64::NAN), ..Default::default() }.sanitized();
    assert_eq!((wild.unload_after_minutes, wild.embed_per_sec), (720, None));
    assert_eq!(Settings { embed_per_sec: Some(1e9), ..Default::default() }.sanitized().embed_per_sec, Some(500.0));
}

#[test]
fn estimates_describe_folders_files_and_zips_and_catch_missing_space() {
    let d = tempdir().unwrap();
    let c = core_in(d.path());
    let folder = sample_folder(d.path());
    let e = c.estimate(std::slice::from_ref(&folder), false, false, Some(&d.path().join("out.zip"))).unwrap();
    assert_eq!((e.files, e.searchable_files), (3, 2));
    assert!(e.enough_space && !e.in_place);
    assert!(!e.output_text.is_empty() && !e.time_text.is_empty());
    // one ZIP, in place
    let z = plain_zip(d.path());
    let e = c.estimate(std::slice::from_ref(&z), true, true, None).unwrap();
    assert_eq!(e.files, 3);
    assert!(e.in_place);
    // a selection of loose files
    let e = c.estimate(&[folder.join("policy.txt"), folder.join("sub/notes.md")], false, false, None).unwrap();
    assert_eq!(e.files, 2);
    assert!(c.estimate(&[], false, false, None).is_err());
    assert!(c.estimate(&[d.path().join("missing")], false, false, None).is_err());
}

#[test]
fn updating_a_zip_in_place_and_recovering_an_interrupted_update() {
    let d = tempdir().unwrap();
    let c = core_in(d.path());
    let z = plain_zip(d.path());
    let before = fs::read(&z).unwrap();
    let a = c.index_archive_in_place(&z, false, &mut |_| {}, &nocancel()).unwrap();
    assert_eq!(a.knowledge.status, "ready");
    assert_eq!(a.path, z.to_string_lossy());
    assert!(fs::read(&z).unwrap().len() > before.len());
    assert!(!knowzip_archive::journal_path(&z).exists());
    // a second in-place update is refused and the file is left alone
    let after = fs::read(&z).unwrap();
    assert!(c.index_archive_in_place(&z, false, &mut |_| {}, &nocancel()).is_err());
    assert_eq!(fs::read(&z).unwrap(), after);

    // simulate a crash mid-update on a fresh ZIP
    let z2 = d.path().join("second.zip");
    fs::copy(plain_zip(&d.path().join("..").canonicalize().unwrap_or(d.path().to_path_buf())), &z2).ok();
    let z2 = if z2.exists() { z2 } else { let p = d.path().join("second.zip"); fs::write(&p, &before).unwrap(); p };
    let original = fs::read(&z2).unwrap();
    let mut u = knowzip_archive::InPlaceUpdate::begin(&z2).unwrap();
    u.append_layer(&[("manifest.json", b"{}")]).unwrap();
    drop(u); // "crash"
    let err = c.open_archive(&z2).unwrap_err();
    assert!(err.starts_with("[needs-recovery]"), "{err}");
    assert!(c.recover_archive(&z2).unwrap().contains("undone"));
    assert_eq!(fs::read(&z2).unwrap(), original);
    c.open_archive(&z2).unwrap();
}

#[test]
fn resources_report_power_and_loaded_models() {
    let d = tempdir().unwrap();
    let c = core_in(d.path());
    let r = c.resources();
    assert!(!r.embedding_loaded && !r.generation_loaded);
    assert!(["mains", "battery", "unknown"].contains(&r.power_source.as_str()));
    assert!(!c.unload_models());
}

#[test]
fn a_selection_of_files_and_folders_is_previewed_and_built_with_that_exact_layout() {
    let d = tempdir().unwrap();
    let c = core_in(d.path());
    let folder = sample_folder(d.path());
    let loose = d.path().join("loose.txt");
    fs::write(&loose, "A loose note about quokkas.").unwrap();
    fs::write(folder.join(".DS_Store"), "junk").unwrap();
    let out = d.path().join("mix.zip");
    let sources = [folder.clone(), loose.clone()];

    let plan = c.plan_selection(&sources, Some(&out)).unwrap();
    assert_eq!(plan.total_files, 4);
    let tops: Vec<String> = plan.top_level.iter().map(|t| format!("{}:{}", t.name, t.files)).collect();
    assert_eq!(tops, ["docs/:3", "loose.txt:1"]);
    assert_eq!(plan.skipped.len(), 1);
    assert!(plan.skipped[0].reason.contains("clutter"));
    assert!(plan.files.iter().any(|f| f.path == "docs/sub/notes.md"));

    let e = c.estimate(&sources, false, false, Some(&out)).unwrap();
    assert_eq!(e.files, plan.total_files, "the estimate and the preview must agree");

    let made = c.create_archive(&sources, &out, false, &mut |_| {}, &nocancel()).unwrap();
    let names: Vec<&str> = made.entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(names, ["docs/blob.bin", "docs/policy.txt", "docs/sub/notes.md", "loose.txt"]);
    assert_eq!(made.knowledge.status, "ready");
    // originals untouched
    assert_eq!(fs::read_to_string(&loose).unwrap(), "A loose note about quokkas.");
    assert!(folder.join("policy.txt").exists());
    // never overwrites an existing result
    assert!(c.create_archive(&sources, &out, false, &mut |_| {}, &nocancel()).is_err());
}

#[test]
fn acceleration_overview_lists_what_is_built_in_and_the_selection() {
    let d = tempdir().unwrap();
    let c = core_in(d.path());
    let a = c.acceleration();
    assert_eq!(a.embedding.len(), 4);
    let cpu = a.embedding.iter().find(|o| o.id == "cpu").unwrap();
    assert!(cpu.built_in && cpu.detected && cpu.selected);
    assert!(a.embedding.iter().filter(|o| o.selected).count() == 1);
    // ids are the lowercase names the settings file and the CLI use
    let ids: Vec<&str> = a.embedding.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(ids, ["cpu", "coreml", "cuda", "directml"]);
    assert!(!a.embedding.iter().find(|o| o.id == "directml").unwrap().built_in || cfg!(feature = "directml"));
    // choosing hardware the build lacks is stored, and the model still loads on the processor
    let mut s = c.settings();
    s.embed_accel = knowzip_inference::EmbedAccel::Cuda;
    c.update_settings(s).unwrap();
    assert!(c.acceleration().embedding.iter().find(|o| o.id == "cuda").unwrap().selected);
    let reloaded = Settings::load(&d.path().join("config"));
    assert_eq!(reloaded.embed_accel, knowzip_inference::EmbedAccel::Cuda);
}

#[test]
fn extracting_goes_to_a_new_folder_never_touches_existing_files_and_can_take_a_selection() {
    let d = tempfile::tempdir().unwrap();
    let c = core_in(d.path());
    let folder = sample_folder(d.path());
    let zip = d.path().join("docs-archive.zip");
    c.create_archive(std::slice::from_ref(&folder), &zip, false, &mut |_| {}, &nocancel()).unwrap();
    c.open_archive(&zip).unwrap();
    let out = d.path().join("Downloads");
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("keep.txt"), "mine").unwrap();

    let mut seen = vec![];
    let r = c.extract(&out, None, &mut |done, total| seen.push((done, total)), &nocancel()).unwrap();
    assert_eq!(r.folder, out.join("docs-archive").to_string_lossy());
    assert_eq!(r.files, 3);
    assert_eq!(seen.last(), Some(&(3, 3)));
    assert_eq!(fs::read_to_string(out.join("docs-archive/sub/notes.md")).unwrap(), fs::read_to_string(folder.join("sub/notes.md")).unwrap());
    assert!(!out.join("docs-archive/.knowzip").exists(), "the index is not part of the extracted files");
    assert_eq!(fs::read_to_string(out.join("keep.txt")).unwrap(), "mine");

    // a second extraction never mixes with the first
    let r2 = c.extract(&out, None, &mut |_, _| {}, &nocancel()).unwrap();
    assert_eq!(r2.folder, out.join("docs-archive (2)").to_string_lossy());

    // a selection: one file, and a folder's contents
    let one = c.extract(&out, Some(&["policy.txt".to_string()]), &mut |_, _| {}, &nocancel()).unwrap();
    assert_eq!(one.files, 1);
    assert!(std::path::Path::new(&one.folder).join("policy.txt").exists());
    let sub = c.extract(&out, Some(&["sub".to_string()]), &mut |_, _| {}, &nocancel()).unwrap();
    assert_eq!(sub.files, 1);
    assert!(std::path::Path::new(&sub.folder).join("sub/notes.md").exists());

    // an unknown name or a cancel leaves no half-made folder behind
    let before = fs::read_dir(&out).unwrap().count();
    assert!(c.extract(&out, Some(&["nope.txt".to_string()]), &mut |_, _| {}, &nocancel()).is_err());
    let cancel = AtomicBool::new(true);
    let e = c.extract(&out, None, &mut |_, _| {}, &cancel).unwrap_err();
    assert!(e.contains("cancelled"), "{e}");
    assert_eq!(fs::read_dir(&out).unwrap().count(), before);
    // nothing open: a plain message
    c.close_archive();
    assert!(c.extract(&out, None, &mut |_, _| {}, &nocancel()).is_err());
}

#[test]
fn search_by_meaning_survives_the_model_being_freed_while_an_archive_is_open() {
    let Some(root) = installed_model_root() else { return eprintln!("skipped: embedding model not installed") };
    let d = tempdir().unwrap();
    let c = Core::new(d.path().join("config"));
    let mut s = c.settings();
    s.model_dir = Some(root);
    c.update_settings(s).unwrap();
    let zip = d.path().join("a.zip");
    c.create_archive(&[sample_folder(d.path())], &zip, true, &mut |_| {}, &nocancel()).unwrap();
    let a = c.open_archive(&zip).unwrap();
    assert!(a.knowledge.semantic.available, "{:?}", a.knowledge.semantic);
    assert!(!c.search("how many vacation days do employees get", "meaning", 3).unwrap().is_empty());
    assert!(c.unload_models(), "the model was loaded");
    assert!(!c.loaded_models().0);
    // the open archive must still offer search by meaning: the model reloads on demand
    let hits = c.search("how many vacation days do employees get", "meaning", 3).unwrap();
    assert!(!hits.is_empty());
    assert!(c.loaded_models().0, "reloaded for the query");
    // an archive made with a model that is not installed says which one to install
    let models = c.models();
    assert_eq!(models.models.iter().filter(|m| m.kind == "embedding" && m.preferred).count(), 1);
}

#[test]
fn the_suggested_save_location_is_next_to_the_originals_and_never_an_existing_file() {
    let d = tempdir().unwrap();
    let c = core_in(d.path());
    let folder = sample_folder(d.path());
    let t = c.suggest_target(std::slice::from_ref(&folder), false).unwrap();
    assert_eq!(t, d.path().join("docs.zip").to_string_lossy());
    fs::write(d.path().join("docs.zip"), "taken").unwrap();
    assert_eq!(c.suggest_target(std::slice::from_ref(&folder), false).unwrap(), d.path().join("docs (2).zip").to_string_lossy());
    // several items: named KnowZIP, beside their common folder
    let multi = c.suggest_target(&[folder.join("policy.txt"), folder.join("sub/notes.md")], false).unwrap();
    assert_eq!(multi, folder.join("KnowZIP.zip").to_string_lossy());
    // adding an index to a ZIP: name.knowzip.zip beside it
    let z = plain_zip(d.path());
    assert_eq!(c.suggest_target(&[z], true).unwrap(), d.path().join("plain.knowzip.zip").to_string_lossy());
    assert!(c.suggest_target(&[], false).is_err());
}
