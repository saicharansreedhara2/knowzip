//! Up-front size, time and free-space estimates, computed from file names and
//! sizes only (nothing is read or extracted), so they are instant. They are
//! rough by design: every figure is reported as a range, and the constants
//! come from measurements (see `docs/performance.md`).

use std::path::Path;

/// One input file as the estimator sees it.
#[derive(Debug, Clone)]
pub struct SourceFile {
    pub name: String,
    pub size: u64,
    /// Stored (compressed) size when the file comes from an existing ZIP.
    pub compressed: Option<u64>,
}

/// How the result will be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteMode {
    /// A new file next to the original; the original is untouched.
    NewFile,
    /// The index is added to the existing ZIP (the original is changed).
    InPlace,
}

#[derive(Debug, Clone, Copy)]
pub struct EstimateInputs {
    pub mode: WriteMode,
    /// Embedding vectors will be created (adds a vector file, and most of the time).
    pub embeddings: bool,
    /// Dimensions of one vector (384 for the default model).
    pub dims: usize,
    /// Measured embedding speed on this machine, passages per second.
    pub embed_per_sec: f64,
    /// The source ZIP's entries can be copied without recompression.
    pub raw_copy: bool,
    /// The largest file that will be made searchable (see `BuildOptions::max_index_file_size`).
    pub max_file_bytes: u64,
    /// This computer's memory, to warn about files that could not be read safely. 0: unknown, no warning.
    pub total_ram: u64,
}

impl Default for EstimateInputs {
    fn default() -> Self {
        Self { mode: WriteMode::NewFile, embeddings: true, dims: 384, embed_per_sec: DEFAULT_EMBED_PER_SEC, raw_copy: false, max_file_bytes: crate::BuildOptions::default().max_index_file_size, total_ram: 0 }
    }
}

/// Passages per second measured for multilingual-e5-small int8 (200-token passages, spin-wait off) on an
/// 8 GB M1 MacBook Air (batch of 1). Callers with a better figure pass it in.
pub const DEFAULT_EMBED_PER_SEC: f64 = 5.0;

/// Text throughput of extraction, chunking and cataloging, bytes per second
/// (measured in release builds; debug builds are about ten times slower).
const INDEX_BYTES_PER_SEC: f64 = 4.0e6;
/// Fixed cost per file (open, hash, catalog row), seconds.
const PER_FILE_SECS: f64 = 0.002;
/// Average searchable text per passage, bytes (200-token chunks, duplicates removed).
const BYTES_PER_CHUNK: f64 = 900.0;
/// Catalog size per passage, bytes (text, full-text index, entities, summaries).
const CATALOG_BYTES_PER_CHUNK: f64 = 2600.0;
/// The catalog deflates to about this fraction inside the ZIP (measured).
const CATALOG_DEFLATE: f64 = 0.35;
/// Safety margin applied to the space requirement.
const SPACE_MARGIN: f64 = 1.10;
/// Always keep this much free on top of the estimate.
const SPACE_SLACK: u64 = 64 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Range {
    pub low: u64,
    pub high: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TooLargeFile {
    pub name: String,
    pub size: u64,
    /// Memory that making it searchable would need.
    pub memory_needed: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Estimate {
    pub files: usize,
    pub source_bytes: u64,
    /// Files whose text can be searched (by type), and an estimate of their text.
    pub searchable_files: usize,
    /// Files of a searchable type over the size limit: stored in the ZIP but not made searchable.
    pub too_large: Vec<TooLargeFile>,
    /// The limit these figures assume.
    pub limit_bytes: u64,
    /// Memory the biggest searchable file is expected to need.
    pub peak_memory_bytes: u64,
    /// Things that will cut the result short or that the person should know before starting.
    pub warnings: Vec<String>,
    pub passages: Range,
    /// Size of the index layer that is added (catalog plus vectors).
    pub index_bytes: Range,
    /// Size of the finished file.
    pub output_bytes: Range,
    /// Extra disk space needed while building, at the worst moment.
    pub required_bytes: u64,
    /// Time in seconds, keyword index only and with embeddings.
    pub seconds_index: Range,
    pub seconds_total: Range,
    pub mode: WriteMode,
}

/// Fraction of a file's bytes that becomes searchable text, by extension.
fn text_yield(name: &str) -> f64 {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "txt" | "md" | "markdown" | "csv" | "tsv" | "log" | "rst" | "tex" | "ini" | "toml" | "yaml" | "yml" => 1.0,
        "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "java" | "kt" | "c" | "h" | "cc" | "cpp" | "hpp" | "cs" | "go" | "rb"
        | "php" | "swift" | "sh" | "sql" | "css" | "scala" | "lua" | "r" => 1.0,
        "json" => 0.9,
        "xml" => 0.6,
        "html" | "htm" | "xhtml" => 0.35,
        "rtf" => 0.3,
        "docx" | "pptx" | "xlsx" | "odt" | "odp" | "ods" => 0.3,
        "xls" => 0.3,
        "pdf" => 0.15,
        _ => 0.0,
    }
}

/// Typical deflate ratio by type: text shrinks, already-compressed formats do not.
fn deflate_ratio(name: &str) -> f64 {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "zip" | "gz" | "bz2" | "xz" | "7z" | "rar" | "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "mp3" | "m4a" | "aac"
        | "mp4" | "mov" | "mkv" | "webm" | "docx" | "pptx" | "xlsx" | "odt" | "pdf" | "jar" | "apk" => 1.0,
        "txt" | "md" | "csv" | "json" | "xml" | "html" | "htm" | "log" | "rs" | "py" | "js" | "ts" | "c" | "h" | "cpp" | "java" => 0.3,
        _ => 0.7,
    }
}

fn span(x: f64, lo: f64, hi: f64) -> Range {
    Range { low: (x * lo).round() as u64, high: (x * hi).round().max(1.0) as u64 }
}

pub fn estimate(files: &[SourceFile], inputs: &EstimateInputs) -> Estimate {
    let source_bytes: u64 = files.iter().map(|f| f.size).sum();
    let mut text = 0.0f64;
    let mut searchable = 0usize;
    let mut too_large: Vec<TooLargeFile> = Vec::new();
    let mut peak_memory = 0u64;
    let mut memory_warnings: Vec<String> = Vec::new();
    let mut stored = 0.0f64;
    for f in files {
        let y = text_yield(&f.name);
        if y > 0.0 && f.size > inputs.max_file_bytes {
            too_large.push(TooLargeFile { name: f.name.clone(), size: f.size, memory_needed: crate::memory_needed(&f.name, f.size) });
        } else if y > 0.0 {
            let need = crate::memory_needed(&f.name, f.size);
            peak_memory = peak_memory.max(need);
            // Under the size limit, but still too much to read safely (Office and PDF files need about
            // 10 times their size). It would be skipped at build time with the same explanation.
            if inputs.total_ram > 0 && need as f64 > inputs.total_ram as f64 * 0.75 {
                memory_warnings.push(format!("{} ({}) would need about {} of memory and this computer has {}, so it will be stored but not searchable. Split it into smaller files.", f.name, human_bytes(f.size), human_bytes(need), human_bytes(inputs.total_ram)));
            }
            searchable += 1;
            text += f.size as f64 * y;
        }
        stored += match f.compressed {
            Some(c) => c as f64,
            None => f.size as f64 * deflate_ratio(&f.name),
        };
    }
    // Small files cost whole passages; big ones are capped by the index limits.
    let passages = (text / BYTES_PER_CHUNK).min(crate::derived_caps(inputs.max_file_bytes).1 as f64).max(searchable as f64);
    let passages_r = span(passages, 0.4, 1.3);
    let mut warnings: Vec<String> = memory_warnings.into_iter().take(5).collect();
    if inputs.embeddings {
        let most = crate::max_vectors(inputs.dims) as u64;
        if passages_r.high > most {
            warnings.push(format!("Search by meaning can cover at most about {most} passages in one ZIP; passages beyond that stay searchable by keyword only."));
        }
    }
    // The catalog is about 2.6 times the text plus a little per passage; the reader accepts 2 GiB.
    let catalog_high = passages_r.high as f64 * (BYTES_PER_CHUNK * 2.6 + 500.0);
    if catalog_high > knowzip_knowledge::Catalog::MAX_CATALOG_BYTES as f64 * 0.8 {
        warnings.push("The search index for this much text would be larger than KnowZIP can open, so the end of the largest files will not be searchable. Splitting them avoids this.".to_string());
    }
    let vec_bytes = if inputs.embeddings { passages * (inputs.dims as f64 * 4.0 + 16.0) } else { 0.0 };
    let index = passages * CATALOG_BYTES_PER_CHUNK * CATALOG_DEFLATE + vec_bytes * 0.9 + 64.0 * 1024.0;
    let index_r = span(index, 0.5, 1.4);

    // The finished file holds the originals (as stored) plus the index.
    let output_r = Range { low: (stored + index_r.low as f64) as u64, high: (stored + index_r.high as f64) as u64 };

    // Worst moment: the finished file plus the catalog scratch copy and the
    // vector buffer, before the original is replaced or the temp file renamed.
    let scratch = passages * CATALOG_BYTES_PER_CHUNK + vec_bytes;
    let base = match inputs.mode {
        WriteMode::NewFile => output_r.high as f64,
        // A crash-safe in-place update keeps a backup of the old central
        // directory and appends the index: roughly the index plus a margin.
        WriteMode::InPlace => index_r.high as f64,
    };
    let required = ((base + scratch) * SPACE_MARGIN) as u64 + SPACE_SLACK;

    let t_index = text / INDEX_BYTES_PER_SEC + files.len() as f64 * PER_FILE_SECS + if inputs.raw_copy { 0.0 } else { stored / 1.5e8 };
    let t_embed = if inputs.embeddings { passages / inputs.embed_per_sec.max(0.1) } else { 0.0 };
    Estimate {
        files: files.len(),
        source_bytes,
        searchable_files: searchable,
        too_large,
        limit_bytes: inputs.max_file_bytes,
        peak_memory_bytes: peak_memory,
        warnings,
        passages: passages_r,
        index_bytes: index_r,
        output_bytes: output_r,
        required_bytes: required,
        seconds_index: span(t_index, 0.5, 2.5),
        seconds_total: span(t_index + t_embed, 0.6, 2.0),
        mode: inputs.mode,
    }
}

/// What a selection of files and folders would contain (same rules as the builder).
pub fn scan_paths(roots: &[std::path::PathBuf]) -> Result<Vec<SourceFile>, crate::PlanError> {
    let plan = crate::plan_selection(roots, None)?;
    Ok(plan.files.into_iter().map(|f| SourceFile { name: f.rel, size: f.size, compressed: None }).collect())
}

/// Original files of an existing ZIP (central directory only, nothing is decompressed).
pub fn scan_zip(path: &Path) -> Result<Vec<SourceFile>, knowzip_archive::Error> {
    let info = knowzip_archive::inspect(path, &knowzip_archive::Limits::default())?;
    Ok(info
        .original_files()
        .filter(|e| !e.is_symlink)
        .map(|e| SourceFile { name: e.name.clone(), size: e.size, compressed: Some(e.compressed_size) })
        .collect())
}

/// Free bytes where `path` will be written, or `None` when it cannot be
/// determined (reported as "unknown", never as "full").
pub fn free_space(path: &Path) -> Option<u64> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    match knowzip_hardware_detection::free_disk_for(dir) {
        0 => None,
        n => Some(n),
    }
}

/// `Err((needed, available))` when the output location is known not to have room.
pub fn check_space(est: &Estimate, out: &Path) -> Result<(), (u64, u64)> {
    match free_space(out) {
        Some(avail) if avail < est.required_bytes => Err((est.required_bytes, avail)),
        _ => Ok(()),
    }
}

/// "1.4 GB", "820 MB", "3 KB".
pub fn human_bytes(n: u64) -> String {
    knowzip_extractor::human_size(n)
}

/// "about 2 to 5 minutes", "under a minute".
pub fn human_duration(r: Range) -> String {
    fn one(s: u64) -> (u64, &'static str) {
        if s < 90 { (s, "second") } else if s < 5400 { ((s + 30) / 60, "minute") } else { ((s + 1800) / 3600, "hour") }
    }
    if r.high < 45 {
        return "under a minute".into();
    }
    let (lo, hi) = (one(r.low.max(1)), one(r.high));
    let unit = |(n, u): (u64, &str)| if n == 1 { u.to_string() } else { format!("{u}s") };
    if lo.1 == hi.1 {
        if lo.0 == hi.0 { format!("about {} {}", hi.0, unit(hi)) } else { format!("about {} to {} {}", lo.0, hi.0, unit(hi)) }
    } else {
        format!("about {} {} to {} {}", lo.0, unit(lo), hi.0, unit(hi))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(name: &str, size: u64) -> SourceFile {
        SourceFile { name: name.into(), size, compressed: None }
    }

    #[test]
    fn photos_add_almost_no_index_but_all_the_bytes() {
        let e = estimate(&[f("a.jpg", 5 << 20), f("b.mp4", 500 << 20)], &EstimateInputs::default());
        assert_eq!(e.searchable_files, 0);
        assert!(e.index_bytes.high < 1 << 20);
        assert!(e.output_bytes.low > 500 << 20);
    }

    #[test]
    fn text_scales_and_in_place_needs_only_the_index() {
        let files = vec![f("notes.txt", 100 << 20)];
        let new = estimate(&files, &EstimateInputs::default());
        let inplace = estimate(&files, &EstimateInputs { mode: WriteMode::InPlace, ..Default::default() });
        assert!(new.passages.low > 40_000);
        assert!(inplace.required_bytes < new.required_bytes);
        assert_eq!(inplace.output_bytes.high, new.output_bytes.high);
    }

    #[test]
    fn embeddings_dominate_time_and_are_optional() {
        let files = vec![f("a.md", 10 << 20)];
        let with = estimate(&files, &EstimateInputs::default());
        let without = estimate(&files, &EstimateInputs { embeddings: false, ..Default::default() });
        assert!(with.seconds_total.low > without.seconds_total.high);
        assert!(without.index_bytes.high < with.index_bytes.high);
    }

    #[test]
    fn nothing_is_claimed_when_space_is_unknown() {
        let e = estimate(&[f("a.txt", 1)], &EstimateInputs::default());
        assert!(check_space(&e, Path::new("/definitely/not/a/real/place/out.zip")).is_ok() || free_space(Path::new("/")).is_some());
    }

    #[test]
    fn an_impossible_job_is_refused_before_anything_is_written() {
        let mut e = estimate(&[f("a.txt", 1)], &EstimateInputs::default());
        e.required_bytes = u64::MAX;
        match free_space(Path::new(".")) {
            Some(_) => assert_eq!(check_space(&e, Path::new("./out.zip")).unwrap_err().0, u64::MAX),
            None => assert!(check_space(&e, Path::new("./out.zip")).is_ok()),
        }
    }

    #[test]
    fn readable_figures() {
        assert_eq!(human_bytes(1_400_000_000), "1.4 GB");
        assert_eq!(human_bytes(820_000_000), "820 MB");
        assert_eq!(human_duration(Range { low: 1, high: 10 }), "under a minute");
        assert_eq!(human_duration(Range { low: 120, high: 300 }), "about 2 to 5 minutes");
        assert_eq!(human_duration(Range { low: 7200, high: 14400 }), "about 2 to 4 hours");
    }
}
