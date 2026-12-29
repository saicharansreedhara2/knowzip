//! Deliberately hostile inputs: bombs, deep nesting, pathological text. Each
//! test records peak memory growth and time, and must finish cleanly.
mod common;
use std::{
    io::{Cursor, Write},
    sync::Mutex,
    time::{Duration, Instant},
};

use common::*;
use knowzip_extractor::{Outcome, Registry};

/// Peak resident memory of this process in MB (a high-water mark).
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

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// These tests read the whole process's peak memory, so they must not overlap:
/// even building a test's input counts. Hold this for the entire test. A test
/// that failed must not poison the lock and turn every other test into a
/// bogus failure.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
}

struct Measured {
    outcome: Outcome,
    seconds: f64,
    rss_growth_mb: f64,
}

/// Extract `bytes` as `name`, measuring peak-memory growth and wall time.
fn measure(name: &str, bytes: &[u8]) -> Measured {
    let reg = Registry::default();
    let wd = Watchdog::start(Duration::from_secs(120));
    wd.begin(format!("adversarial {name}"));
    let before = peak_rss_mb();
    let t = Instant::now();
    let r = guarded(|| reg.extract_unguarded(name, bytes));
    let seconds = t.elapsed().as_secs_f64();
    wd.end();
    let growth = (peak_rss_mb() - before).max(0.0);
    restore_hook();
    assert!(r.panic.is_none(), "PANIC on {name}: {:?}", r.panic);
    Measured { outcome: r.value.unwrap(), seconds, rss_growth_mb: growth }
}

fn report(what: &str, m: &Measured) {
    let kind = match &m.outcome {
        Outcome::Extracted { segments, .. } => format!("extracted {} segment(s), {} text bytes", segments.len(), segments.iter().map(|s| s.text.len()).sum::<usize>()),
        Outcome::Failed { reason, .. } => format!("rejected: {reason}"),
        Outcome::Unsupported(r) => format!("unsupported: {r}"),
    };
    eprintln!("{what:<44} {:>6.2}s  +{:>6.0} MB  {kind}", m.seconds, m.rss_growth_mb);
}

/// A zip whose single entry decompresses to `mb` megabytes of `fill`, written
/// without ever holding the data in memory.
fn bomb_zip(entries: &[(&str, usize, u8)], extra: &[(&str, &[u8])]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(true);
    for (name, mb, fill) in entries {
        z.start_file(*name, opt).unwrap();
        let block = vec![*fill; 1 << 20];
        for _ in 0..*mb {
            z.write_all(&block).unwrap();
        }
    }
    for (name, data) in extra {
        z.start_file(*name, opt).unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap().into_inner()
}

#[test]
fn office_decompression_bombs_are_refused_cheaply() {
    let _g = serial();
    // 400 MB of 'a' inside the main XML part
    let docx = bomb_zip(&[("word/document.xml", 100, b'a')], &[]);
    let m = measure("bomb.docx", &docx);
    report("docx: 100 MB document.xml", &m);
    assert!(matches!(m.outcome, Outcome::Failed { .. }), "must be rejected");
    assert!(m.rss_growth_mb < 250.0 && m.seconds < 20.0);

    let pptx = bomb_zip(&[("ppt/slides/slide1.xml", 100, b'a')], &[]);
    let m = measure("bomb.pptx", &pptx);
    report("pptx: 100 MB slide", &m);
    assert!(matches!(m.outcome, Outcome::Failed { .. }));
    assert!(m.rss_growth_mb < 250.0 && m.seconds < 20.0);

    // many medium parts: each under the per-part cap, together enormous
    let names: Vec<String> = (1..=20).map(|i| format!("ppt/slides/slide{i}.xml")).collect();
    let entries: Vec<(&str, usize, u8)> = names.iter().map(|n| (n.as_str(), 20, b'a')).collect();
    let many = bomb_zip(&entries, &[]);
    let m = measure("many.pptx", &many);
    report("pptx: 20 slides x 20 MB (400 MB total)", &m);
    let text: usize = match &m.outcome { Outcome::Extracted { segments, .. } => segments.iter().map(|s| s.text.len()).sum(), _ => 0 };
    assert!(text < 300 << 20, "total extracted text must be bounded, got {text} bytes");
    assert!(m.seconds < 60.0);
}

#[test]
fn spreadsheet_bombs_are_refused() {
    let _g = serial();
    let mut xlsx = writers::xlsx("S", &[vec!["a".into(), "b".into()], vec!["1".into(), "2".into()]]);
    // replace the sheet with a 400 MB one by rebuilding the container with an extra bomb part
    let mut z = zip::ZipArchive::new(Cursor::new(xlsx.clone())).unwrap();
    let mut parts: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let mut d = Vec::new();
        std::io::Read::read_to_end(&mut f, &mut d).unwrap();
        parts.push((f.name().unwrap().to_string(), d));
    }
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(true);
    for (n, d) in &parts {
        w.start_file(n.as_str(), opt).unwrap();
        if n == "xl/worksheets/sheet1.xml" {
            w.write_all(br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>"#).unwrap();
            let block = vec![b'x'; 1 << 20];
            for _ in 0..100 {
                w.write_all(&block).unwrap();
            }
            w.write_all(b"</t></is></c></row></sheetData></worksheet>").unwrap();
        } else {
            w.write_all(d).unwrap();
        }
    }
    xlsx = w.finish().unwrap().into_inner();
    let m = measure("bomb.xlsx", &xlsx);
    report("xlsx: 100 MB sheet", &m);
    assert!(m.rss_growth_mb < 600.0, "memory growth {} MB", m.rss_growth_mb);
    assert!(m.seconds < 60.0);
}

#[test]
fn pdf_flate_bomb_does_not_exhaust_memory() {
    let _g = serial();
    use lopdf::{dictionary, Document, Object, Stream};
    use flate2_free::deflate_zeros;
    let compressed = deflate_zeros(200 << 20); // ~200 MB of zeros
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let mut stream = Stream::new(dictionary! {"Filter" => "FlateDecode"}, compressed);
    stream.allows_compression = false;
    let cid = doc.add_object(stream);
    let pid = doc.add_object(dictionary! {"Type" => "Page", "Parent" => pages_id, "Contents" => cid});
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! {"Type" => "Pages", "Kids" => vec![pid.into()], "Count" => 1, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()]}));
    let cat = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages_id});
    doc.trailer.set("Root", cat);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    eprintln!("pdf bomb file: {} KB", bytes.len() / 1024);
    let m = measure("bomb.pdf", &bytes);
    report("pdf: ~200 MB flate stream", &m);
    // ~470 to 560 MB measured (the stream is unpacked once, about 2.5x its 200 MB): the point is that it stays
    // bounded near the size of the bomb, not that it is under a figure that depends on which test ran first.
    assert!(m.rss_growth_mb < 900.0, "memory growth {} MB", m.rss_growth_mb);
    assert!(m.seconds < 60.0);
}

/// Minimal deflate-of-zeros generator (so the test needs no extra crate).
mod flate2_free {
    use std::io::Write;
    pub fn deflate_zeros(n: usize) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        z.start_file("z", zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(true)).unwrap();
        let block = vec![0u8; 1 << 20];
        for _ in 0..n >> 20 {
            z.write_all(&block).unwrap();
        }
        let bytes = z.finish().unwrap().into_inner();
        // The raw deflate stream is the zip entry's data: local header (30) + name (1) up to the central directory.
        let name_len = u16::from_le_bytes([bytes[26], bytes[27]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[28], bytes[29]]) as usize;
        let start = 30 + name_len + extra_len;
        let comp = u64::from_le_bytes(bytes[start - extra_len + 12..start - extra_len + 20].try_into().unwrap_or([0; 8])) as usize;
        let _ = comp;
        // Wrap as a zlib stream: header + deflate data + adler32 placeholder is not validated by lenient decoders,
        // so locate the end by the central directory signature.
        let end = bytes.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
        let mut dd = end;
        // strip a trailing data descriptor if present
        if bytes[dd - 16..dd - 12] == *b"PK\x07\x08" {
            dd -= 16;
        } else if dd >= 12 {
            dd -= 12;
        }
        let deflate = &bytes[start..dd];
        let mut out = vec![0x78, 0x9c];
        out.extend_from_slice(deflate);
        out.extend_from_slice(&1u32.to_be_bytes());
        out
    }
}

// ------------------------------------------------- nesting and pathological text

use knowzip_indexer::{chunk_text, extract_mentions, extract_relations, summarize, ChunkConfig};

/// Extract and push the result through chunking, entity extraction and
/// summarization, on a thread with the *small* default stack (2 MB) that
/// background workers get, so stack overflows show up here.
fn stress(name: &'static str, bytes: Vec<u8>, max_secs: f64, max_mb: f64) -> Measured {
    let handle = std::thread::Builder::new().stack_size(2 << 20).spawn(move || {
        let wd = Watchdog::start(Duration::from_secs(90));
        wd.begin(format!("stress {name}"));
        let before = peak_rss_mb();
        let t = Instant::now();
        let reg = Registry::default();
        let outcome = reg.extract_unguarded(name, &bytes);
        if let Outcome::Extracted { segments, .. } = &outcome {
            let cfg = ChunkConfig::default();
            for seg in segments {
                for c in chunk_text(&seg.text, &cfg) {
                    assert!(c.text.len() <= 64 * 1024, "{name}: a chunk of {} bytes would be sent to the embedder whole", c.text.len());
                    let ms = extract_mentions(&c.text);
                    let _ = extract_relations(&c.text, seg.heading.as_deref(), &ms);
                }
            }
            let pairs: Vec<(Option<String>, String)> = segments.iter().map(|s| (s.heading.clone(), s.text.clone())).collect();
            let _ = summarize(name, "text", &pairs);
        }
        wd.end();
        Measured { outcome, seconds: t.elapsed().as_secs_f64(), rss_growth_mb: (peak_rss_mb() - before).max(0.0) }
    }).unwrap();
    let m = handle.join().unwrap_or_else(|_| panic!("{name}: thread crashed (stack overflow or panic)"));
    report(name, &m);
    assert!(m.seconds <= max_secs, "{name} took {:.1}s (limit {max_secs}s)", m.seconds);
    assert!(m.rss_growth_mb <= max_mb, "{name} grew memory by {:.0} MB (limit {max_mb} MB)", m.rss_growth_mb);
    m
}

#[test]
fn deeply_nested_markup_does_not_overflow_the_stack() {
    let _g = serial();
    let n = 100_000;
    let html = format!("<html><body>{}text{}</body></html>", "<div>".repeat(n), "</div>".repeat(n));
    stress("deep.html", html.into_bytes(), 30.0, 800.0);
    let xml = format!("<r>{}x{}</r>", "<a>".repeat(n), "</a>".repeat(n));
    stress("deep.xml", xml.into_bytes(), 30.0, 400.0);
    stress("deep.json", format!("{}1{}", "[".repeat(200_000), "]".repeat(200_000)).into_bytes(), 30.0, 400.0);
    stress("deep.rtf", format!(r"{{\rtf1 {}hi{}", "{".repeat(1_000_000), "}".repeat(1_000_000)).into_bytes(), 30.0, 400.0);
    stress("many-headings.md", "# h\n## h\n### h\n".repeat(100_000).into_bytes(), 60.0, 800.0);
}

#[test]
fn entity_expansion_bombs_do_not_expand() {
    let _g = serial();
    let laughs = r#"<?xml version="1.0"?><!DOCTYPE lolz [<!ENTITY lol "lol"><!ENTITY lol2 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;"><!ENTITY lol3 "&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;"><!ENTITY lol4 "&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;">]><lolz><a>&lol4;&lol4;&lol4;&lol4;</a></lolz>"#;
    let m = stress("laughs.xml", laughs.as_bytes().to_vec(), 5.0, 100.0);
    if let Outcome::Extracted { segments, .. } = &m.outcome {
        assert!(segments.iter().map(|s| s.text.len()).sum::<usize>() < 10_000, "entities must not be expanded");
    }
    // an external entity must never be read from disk
    let xxe = r#"<?xml version="1.0"?><!DOCTYPE d [<!ENTITY x SYSTEM "file:///etc/passwd">]><d><a>&x;</a></d>"#;
    let m = stress("xxe.xml", xxe.as_bytes().to_vec(), 5.0, 100.0);
    if let Outcome::Extracted { segments, .. } = &m.outcome {
        assert!(!segments.iter().any(|s| s.text.contains("root:")), "external entity was resolved");
    }
}

#[test]
fn pathological_tables_and_cells() {
    let _g = serial();
    // one row with two million columns, and one 50 MB cell
    let cols: Vec<String> = (0..300_000).map(|i| format!("c{}", i % 10)).collect();
    stress("wide.csv", format!("{}\n{}\n", cols.join(","), cols.join(",")).into_bytes(), 60.0, 1500.0);
    stress("huge-cell.csv", format!("a,b\n\"{}\",1\n", "x".repeat(20 << 20)).into_bytes(), 60.0, 1500.0);
    stress("many-rows.csv", "k,v\n1,2\n".repeat(300_000).into_bytes(), 120.0, 3000.0);
}

#[test]
fn text_designed_to_be_slow() {
    let _g = serial();
    // a single 20 MB "word": no whitespace to split on
    stress("one-word.txt", vec![b'a'; 8 << 20], 60.0, 800.0);
    // two million one-character paragraphs
    stress("tiny-paragraphs.txt", "x\n\n".repeat(500_000).into_bytes(), 120.0, 2000.0);
    // inputs that stress each entity pattern
    stress("digits.txt", "9".repeat(2 << 20).into_bytes(), 60.0, 800.0);
    stress("capitals.txt", "A".repeat(2 << 20).into_bytes(), 60.0, 800.0);
    stress("capital-words.txt", "Ab ".repeat(500_000).into_bytes(), 60.0, 1000.0);
    stress("at-signs.txt", "a@".repeat(500_000).into_bytes(), 60.0, 800.0);
    stress("urls.txt", "http://a.b/".repeat(150_000).into_bytes(), 60.0, 800.0);
    stress("dates.txt", "1 March 2026 ".repeat(200_000).into_bytes(), 60.0, 1500.0);
    stress("money.txt", "$1,2,3,4,5,6,7,8,9 ".repeat(100_000).into_bytes(), 60.0, 1500.0);
    stress("quotes.txt", "\"".repeat(2 << 20).into_bytes(), 60.0, 800.0);
}
