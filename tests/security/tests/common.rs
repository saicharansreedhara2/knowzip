//! Shared fuzzing machinery: deterministic mutation, panic capture, a
//! watchdog that aborts on hangs, and valid seed files for every format.
#![allow(dead_code)]

#[path = "../../../benchmarks/retrieval/src/writers.rs"]
pub mod writers;

use std::{
    any::Any,
    panic::{self, AssertUnwindSafe},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, Once,
    },
    time::{Duration, Instant},
};

pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E3779B97F4A7C15) | 1)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545F4914F6CDD1D)
    }
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next_u64() % n as u64) as usize }
    }
}

const INTERESTING: &[&[u8]] = &[
    b"\x00\x00\x00\x00", b"\xff\xff\xff\xff", b"\xff\xff\xff\x7f", b"\x00\x00\x00\x80", b"\x01\x00\x00\x00", b"\xff\xff",
    b"<<<", b">>>", b"</", b"<!--", b"<![CDATA[", b"{{{{{{{{", b"[[[[[[[[", b"\\u0000", b"%s%s%s%n", b"../../../../etc/passwd", b"\r\n\r\n",
    b"99999999999999999999", b"-1", b"PK\x03\x04", b"PK\x05\x06", b"%PDF-1.7", b"\\rtf1", b"endobj", b"stream", b"xref",
];

/// One random corruption of `seed`; `others` supplies splice material.
pub fn mutate(seed: &[u8], others: &[Vec<u8>], rng: &mut Rng) -> Vec<u8> {
    let mut b = seed.to_vec();
    for _ in 0..1 + rng.below(3) {
        if b.is_empty() {
            b.push(rng.next_u64() as u8);
        }
        match rng.below(9) {
            0 => {
                for _ in 0..1 + rng.below(8) {
                    let i = rng.below(b.len());
                    b[i] ^= 1 << rng.below(8);
                }
            }
            1 => {
                let (i, n) = (rng.below(b.len()), 1 + rng.below(64));
                for k in i..(i + n).min(b.len()) {
                    b[k] = rng.next_u64() as u8;
                }
            }
            2 => b.truncate(rng.below(b.len())),
            3 => {
                let (i, n) = (rng.below(b.len()), 1 + rng.below(256));
                let end = (i + n).min(b.len());
                b.drain(i..end);
            }
            4 => {
                let (i, n) = (rng.below(b.len()), 1 + rng.below(512));
                let chunk: Vec<u8> = b[i..(i + n).min(b.len())].to_vec();
                let at = rng.below(b.len() + 1);
                b.splice(at..at, chunk);
            }
            5 => {
                let v = INTERESTING[rng.below(INTERESTING.len())];
                let at = rng.below(b.len() + 1);
                b.splice(at..at, v.iter().copied());
            }
            6 => {
                let v = INTERESTING[rng.below(INTERESTING.len())];
                let i = rng.below(b.len());
                for (k, x) in v.iter().enumerate() {
                    if i + k < b.len() {
                        b[i + k] = *x;
                    }
                }
            }
            7 if !others.is_empty() => {
                let o = &others[rng.below(others.len())];
                if !o.is_empty() {
                    let (oi, n) = (rng.below(o.len()), 1 + rng.below(300));
                    let piece = o[oi..(oi + n).min(o.len())].to_vec();
                    let at = rng.below(b.len() + 1);
                    b.splice(at..at, piece);
                }
            }
            _ => {
                let (i, n) = (rng.below(b.len()), 1 + rng.below(2000));
                let byte = [0u8, 0xFF, b'A', b'<', b'{', b'['][rng.below(6)];
                let end = (i + n).min(b.len());
                for x in &mut b[i..end] {
                    *x = byte;
                }
            }
        }
        if b.len() > 4 << 20 {
            b.truncate(4 << 20);
        }
    }
    b
}

// ------------------------------------------------------------- panic capture

static LAST_PANIC: Mutex<String> = Mutex::new(String::new());
static HOOK: Once = Once::new();

fn install_hook() {
    HOOK.call_once(|| {
        panic::set_hook(Box::new(|info| {
            let loc = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
            let msg = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
            *LAST_PANIC.lock().unwrap() = format!("{msg} at {loc}");
        }));
    });
}

// ------------------------------------------------------------------ watchdog

/// Aborts the whole test process if one case runs longer than `limit`: a hang
/// is a bug, and an infinite loop must not stall CI forever.
pub struct Watchdog {
    started: &'static AtomicU64,
    label: &'static Mutex<String>,
}

static WD_STARTED: AtomicU64 = AtomicU64::new(0);
static WD_LABEL: Mutex<String> = Mutex::new(String::new());
static WD_ONCE: Once = Once::new();

fn now_ms() -> u64 {
    static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

impl Watchdog {
    pub fn start(limit: Duration) -> Self {
        WD_ONCE.call_once(move || {
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_millis(500));
                let s = WD_STARTED.load(Ordering::Relaxed);
                if s != 0 && now_ms().saturating_sub(s) > limit.as_millis() as u64 {
                    eprintln!("WATCHDOG: case still running after {limit:?}: {}", WD_LABEL.lock().unwrap());
                    std::process::abort();
                }
            });
        });
        Self { started: &WD_STARTED, label: &WD_LABEL }
    }
    pub fn begin(&self, label: String) {
        *self.label.lock().unwrap() = label;
        self.started.store(now_ms(), Ordering::Relaxed);
    }
    pub fn end(&self) {
        self.started.store(0, Ordering::Relaxed);
    }
}

pub struct CaseResult<T> {
    pub value: Option<T>,
    pub panic: Option<String>,
    pub elapsed: Duration,
}

/// Run `f`, containing a panic and recording how long it took.
pub fn guarded<T>(f: impl FnOnce() -> T) -> CaseResult<T> {
    install_hook();
    let t = Instant::now();
    match panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(v) => CaseResult { value: Some(v), panic: None, elapsed: t.elapsed() },
        Err(e) => {
            let _: &Box<dyn Any + Send> = &e;
            CaseResult { value: None, panic: Some(LAST_PANIC.lock().unwrap().clone()), elapsed: t.elapsed() }
        }
    }
}

/// Put the normal panic hook back so a failing assertion prints its message.
pub fn restore_hook() {
    let _ = panic::take_hook();
}

pub fn iterations(default: usize) -> usize {
    std::env::var("KZ_FUZZ_ITERS").ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// Save a failing input so it can be replayed.
pub fn save_failure(name: &str, data: &[u8]) -> String {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/fuzz-failures");
    let _ = std::fs::create_dir_all(&dir);
    let p = dir.join(name);
    let _ = std::fs::write(&p, data);
    p.display().to_string()
}

// -------------------------------------------------------------------- seeds

pub fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    use writers::*;
    let blocks = vec![
        Block::Heading(1, "Report".into()), Block::Para("The budget is 2.4 million dollars.".into()),
        Block::Heading(2, "Table".into()), Block::Row(vec!["a".into(), "b".into()]), Block::Row(vec!["1".into(), "2".into()]),
    ];
    let slides = vec![("Project Tern".to_string(), vec!["Owner: Priya Raman".to_string(), "Budget: 2.4 million dollars".to_string()]), ("Second".to_string(), vec!["x".to_string()])];
    let rows: Vec<Vec<String>> = (0..8).map(|r| (0..4).map(|c| if r == 0 { format!("col{c}") } else { format!("{}", r * 10 + c) }).collect()).collect();
    let pages: Vec<Vec<String>> = (1..=4).map(|p| vec!["ACME".to_string(), format!("Page {p} text about quokkas."), format!("Page {p} of 4")]).collect();
    vec![
        ("a.docx", docx(&blocks)),
        ("a.pptx", pptx(&slides)),
        ("a.xlsx", xlsx("Sheet", &rows)),
        ("a.pdf", pdf(&pages)),
        ("a.rtf", br"{\rtf1\ansi{\fonttbl{\f0 Arial;}}\f0 Hello \b bold\b0 \par caf\'e9 \u8364? done\par}".to_vec()),
        ("a.html", b"<html><head><title>t</title><style>p{}</style></head><body><nav>x</nav><h1>Guide</h1><p>Hello <b>world</b></p><table><tr><td>a</td><td>b</td></tr></table><script>1</script></body></html>".to_vec()),
        ("a.xml", br#"<?xml version="1.0"?><root><item id="1"><name>A &amp; B</name></item><item id="2"/></root>"#.to_vec()),
        ("a.json", br#"{"a":{"b":[1,2,{"c":"d"}]},"list":[{"x":1},{"y":2}]}"#.to_vec()),
        ("a.csv", b"name,age\nAda,36\nBob,41\n\"Quote, Inc\",5\n".to_vec()),
        ("a.md", b"# Title\n\nIntro\n\n## Sub\n```\n# not heading\n```\ntext\n".to_vec()),
        ("a.txt", "Plain text about Project Tern, led by Priya Raman, budget $2.4 million.\n\nSecond paragraph.\n".repeat(20).into_bytes()),
    ]
}

// ------------------------------------------------- structure-aware (zip) fuzz

/// Open a ZIP container, corrupt the *contents* of one or two entries with
/// `mutate`, and write a valid ZIP again, so parsers behind the compression
/// layer (the XML readers) actually see hostile data.
pub fn mutate_zip_contents(zip_bytes: &[u8], others: &[Vec<u8>], rng: &mut Rng) -> Option<Vec<u8>> {
    use std::io::{Cursor, Read, Write};
    let mut z = zip::ZipArchive::new(Cursor::new(zip_bytes)).ok()?;
    let mut parts: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).ok()?;
        let mut data = Vec::new();
        f.read_to_end(&mut data).ok()?;
        parts.push((f.name().ok()?.to_string(), data));
    }
    let n = parts.len();
    for _ in 0..1 + rng.below(2) {
        let i = rng.below(n);
        let new = mutate(&parts[i].1, others, rng);
        parts[i].1 = new;
    }
    if rng.below(10) == 0 {
        let i = rng.below(n);
        parts[i].0 = ["../evil.xml", "/abs.xml", "a/../../b.xml", "", "x\0y.xml", "word/document.xml"][rng.below(6)].to_string();
    }
    if rng.below(12) == 0 {
        parts.remove(rng.below(n));
    }
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts {
        w.start_file(name, zip::write::SimpleFileOptions::default()).ok()?;
        w.write_all(&data).ok()?;
    }
    Some(w.finish().ok()?.into_inner())
}
