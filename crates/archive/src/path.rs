use crate::{Error, Result};

/// Reserved top-level directory holding KnowZIP metadata.
pub const KNOWZIP_DIR: &str = ".knowzip";

/// Validate and normalize a ZIP entry name to a forward-slash relative path.
///
/// Rejects absolute paths, drive letters, `..` components, NUL bytes and
/// backslash-based traversal (Windows tools treat `\` as a separator). A
/// trailing `/` (directory marker) is preserved.
pub fn normalize_entry_name(raw: &str) -> Result<String> {
    let bad = || Error::UnsafePath(raw.to_string());
    if raw.is_empty() || raw.contains('\0') {
        return Err(bad());
    }
    let unified = raw.replace('\\', "/");
    if unified.starts_with('/') {
        return Err(bad());
    }
    let bytes = unified.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(bad());
    }
    let is_dir = unified.ends_with('/');
    let mut parts = Vec::new();
    for comp in unified.split('/') {
        match comp {
            "" | "." => continue,
            ".." => return Err(bad()),
            c => parts.push(c),
        }
    }
    if parts.is_empty() {
        return Err(bad());
    }
    let mut out = parts.join("/");
    if is_dir {
        out.push('/');
    }
    Ok(out)
}

/// True if the (normalized) path is the reserved directory or inside it.
pub fn is_knowzip_path(name: &str) -> bool {
    let first = name.split('/').next().unwrap_or("");
    first.eq_ignore_ascii_case(KNOWZIP_DIR)
}
