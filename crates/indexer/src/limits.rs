//! How large a file may be and still be made searchable, and how that is
//! chosen. One knob, the largest file, drives the rest (text allowed per file,
//! passages allowed), and it is tied to the memory of the computer: a limit
//! that cannot fit in memory would end in a crash instead of a clear message.

use crate::estimate::human_bytes;

const MIB: u64 = 1 << 20;

/// The ZIP safety limit for one entry (see `knowzip_archive::Limits`); the file
/// limit cannot go above it.
pub const HARD_FILE_CEILING: u64 = 4_000_000_000;

/// Fixed overhead of a build (index, models, working buffers).
const BASE_MEMORY: u64 = 64 * MIB;

/// Share of the computer's memory a single file may be allowed to need.
const MEMORY_SHARE: f64 = 0.75;

/// The memory a file is expected to need while it is read and turned into
/// text, as a multiple of its size. Measured: JSON 6.4x (101 MB file, 654 MB
/// peak); plain text and CSV about 3x on top of the file itself. Office and PDF
/// files are unpacked and parsed, so they get a larger, cautious figure.
pub fn memory_factor(name: &str) -> f64 {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "json" | "xml" => 7.0,
        "html" | "htm" => 6.0,
        "docx" | "pptx" | "xlsx" | "pdf" => 10.0,
        _ => 4.0,
    }
}

/// Expected peak memory to make `name` (of `size` bytes) searchable.
pub fn memory_needed(name: &str, size: u64) -> u64 {
    (size as f64 * memory_factor(name)) as u64 + BASE_MEMORY
}

/// The limit used when the person has not chosen one: a 32nd of the computer's
/// memory rounded down to 64, 128, 256, 512 MB or 1, 2, 4 GB. 256 MB on an 8 GB machine, 2 GB on 64 GB.
pub fn default_file_limit(total_ram: u64) -> u64 {
    // Round down to a figure people recognise (and that the Settings list offers).
    const STEPS: [u64; 7] = [64_000_000, 128_000_000, 256_000_000, 512_000_000, 1_000_000_000, 2_000_000_000, 4_000_000_000];
    if total_ram == 0 {
        return 256_000_000;
    }
    let wanted = total_ram / 32;
    STEPS.iter().rev().copied().find(|s| *s <= wanted).unwrap_or(STEPS[0])
}

/// The largest limit this computer can safely be asked to use: even the most
/// memory-hungry common type (JSON, 7x) must fit in `MEMORY_SHARE` of its memory.
pub fn largest_safe_file_limit(total_ram: u64) -> u64 {
    if total_ram == 0 {
        return 256_000_000;
    }
    let budget = (total_ram as f64 * MEMORY_SHARE) as u64;
    let by_memory = (budget.saturating_sub(BASE_MEMORY) as f64 / 7.0) as u64;
    by_memory.min(HARD_FILE_CEILING)
}

/// Check a limit the person asked for. `Err` carries a plain explanation with numbers.
pub fn check_requested_limit(requested: u64, total_ram: u64) -> Result<(), String> {
    if requested > HARD_FILE_CEILING {
        return Err(format!(
            "{} is above the {} that KnowZIP can read from a ZIP entry. Split the file into smaller ones.",
            human_bytes(requested),
            human_bytes(HARD_FILE_CEILING)
        ));
    }
    let safe = largest_safe_file_limit(total_ram);
    if total_ram > 0 && requested > safe {
        return Err(format!(
            "A limit of {} could need about {} of memory for a JSON file that size, and this computer has {}. The most it can safely handle is about {}. Choose a smaller limit, or split the file.",
            human_bytes(requested),
            human_bytes((requested as f64 * 7.0) as u64 + BASE_MEMORY),
            human_bytes(total_ram),
            human_bytes(safe)
        ));
    }
    Ok(())
}

/// Parse "512MB", "2GB", "1.5 GiB", "300000000" (bytes). Decimal for MB/GB, binary for MiB/GiB.
pub fn parse_size(text: &str) -> Result<u64, String> {
    let t = text.trim();
    let split = t.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(t.len());
    let (num, unit) = t.split_at(split);
    let value: f64 = num.parse().map_err(|_| format!("\"{text}\" is not a size; try something like 512MB or 2GB"))?;
    let mult: f64 = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1.0,
        "kb" | "k" => 1e3,
        "mb" | "m" => 1e6,
        "gb" | "g" => 1e9,
        "kib" => 1024.0,
        "mib" => 1048576.0,
        "gib" => 1073741824.0,
        _ => return Err(format!("\"{text}\" is not a size; try something like 512MB or 2GB")),
    };
    let bytes = value * mult;
    if !bytes.is_finite() || bytes < 1.0 {
        return Err(format!("\"{text}\" is not a usable size"));
    }
    Ok(bytes as u64)
}

/// Vectors one archive may hold: what `MAX_VECTOR_BYTES` allows (16-byte header, then an 8-byte id and `dims` f32 per vector).
pub fn max_vectors(dims: usize) -> usize {
    ((knowzip_knowledge::MAX_VECTOR_BYTES - 16) / (8 + dims as u64 * 4)) as usize
}

/// What a limit means for the other caps: the text one file may produce
/// (a quarter more than the file, since flattened JSON can outgrow its source,
/// and never below 128 MB) and the passages one file or the archive may hold.
pub fn derived_caps(max_file: u64) -> (usize, usize) {
    let text = ((max_file + max_file / 4).max(128 * MIB)) as usize;
    let chunks = (text / 800).max(500_000);
    (text, chunks)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    #[test]
    fn defaults_scale_with_memory() {
        assert_eq!(default_file_limit(8 * GIB), 256_000_000);
        assert_eq!(default_file_limit(8_600_000_000), 256_000_000, "this Mac: 8.6 GB reads as 256 MB, not 268 MB");
        assert_eq!(default_file_limit(64 * GIB), 2_000_000_000);
        assert_eq!(default_file_limit(512 * GIB), HARD_FILE_CEILING);
        assert_eq!(default_file_limit(GIB), 64_000_000);
        assert_eq!(default_file_limit(0), 256_000_000);
    }

    #[test]
    fn requested_limits_are_checked_against_memory() {
        let eight = 8 * GIB;
        assert!(check_requested_limit(512 * MIB, eight).is_ok());
        let e = check_requested_limit(2 * GIB, eight).unwrap_err();
        assert!(e.contains("8.6 GB") || e.contains("GB"), "{e}");
        assert!(check_requested_limit(2 * GIB, 64 * GIB).is_ok());
        assert!(check_requested_limit(6 * GIB, 512 * GIB).unwrap_err().contains("Split"));
        assert!(check_requested_limit(4_100_000_000, 512 * GIB).is_err() && check_requested_limit(4_000_000_000, 512 * GIB).is_ok());
        assert!(largest_safe_file_limit(8 * GIB) > 700 * MIB && largest_safe_file_limit(8 * GIB) < 900 * MIB);
    }

    #[test]
    fn sizes_parse() {
        assert_eq!(parse_size("512MB").unwrap(), 512_000_000);
        assert_eq!(parse_size("2 GB").unwrap(), 2_000_000_000);
        assert_eq!(parse_size("1.5GiB").unwrap(), 1610612736);
        assert_eq!(parse_size("1000").unwrap(), 1000);
        assert!(parse_size("lots").is_err() && parse_size("5XB").is_err() && parse_size("0").is_err() && parse_size("").is_err());
    }

    #[test]
    fn derived_caps_never_shrink_the_defaults() {
        assert_eq!(derived_caps(64 * MIB), (128 * MIB as usize, 500_000));
        let (text, chunks) = derived_caps(HARD_FILE_CEILING);
        assert!(text >= 5_000_000_000 && chunks > 6_000_000);
    }

    #[test]
    fn memory_needs_follow_the_file_type() {
        assert!(memory_needed("a.json", 100 * MIB) > memory_needed("a.txt", 100 * MIB));
        assert!(memory_needed("a.pdf", 100 * MIB) > memory_needed("a.json", 100 * MIB));
    }
}
