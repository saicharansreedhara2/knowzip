use std::io::{Cursor, Read};

use quick_xml::events::BytesStart;
use zip::{result::ZipError, ZipArchive};

use crate::ExtractError;

/// Largest single XML part we will read out of an Office container.
const MAX_PART: u64 = 64 << 20;

/// Limits on an Office container as a whole, judged from the ZIP directory
/// before any parser runs (declared sizes; readers enforce them again).
const MAX_PARTS: usize = 20_000;
const MAX_TOTAL_UNPACKED: u64 = 256 << 20;

/// Refuse containers that would unpack into something enormous. Parsers such
/// as the spreadsheet reader load a whole sheet into memory, so the check has
/// to happen first. Also used for spreadsheets, which are ZIPs too.
pub(crate) fn check_container(zip: &mut ZipArchive<Cursor<&[u8]>>) -> Result<(), ExtractError> {
    if zip.len() > MAX_PARTS {
        return Err(ExtractError(format!("container has {} parts (limit {MAX_PARTS})", zip.len())));
    }
    let mut total = 0u64;
    for i in 0..zip.len() {
        let f = zip.by_index_raw(i).map_err(|e| ExtractError(format!("bad container entry: {e}")))?;
        if f.size() > MAX_PART {
            return Err(ExtractError(format!("a part is larger than {MAX_PART} bytes unpacked (decompression bomb?)")));
        }
        total = total.saturating_add(f.size());
        if total > MAX_TOTAL_UNPACKED {
            return Err(ExtractError(format!("container unpacks to more than {MAX_TOTAL_UNPACKED} bytes (decompression bomb?)")));
        }
    }
    Ok(())
}

pub(crate) fn open_zip(bytes: &[u8]) -> Result<ZipArchive<Cursor<&[u8]>>, ExtractError> {
    let mut z = ZipArchive::new(Cursor::new(bytes)).map_err(|e| ExtractError(format!("not a valid Office/ZIP container: {e}")))?;
    check_container(&mut z)?;
    Ok(z)
}

pub(crate) fn read_part(
    zip: &mut ZipArchive<Cursor<&[u8]>>,
    name: &str,
) -> Result<Option<String>, ExtractError> {
    let f = match zip.by_name(name) {
        Ok(f) => f,
        Err(ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(ExtractError(e.to_string())),
    };
    if f.size() > MAX_PART {
        return Err(ExtractError(format!("{name} is larger than {MAX_PART} bytes")));
    }
    let mut s = String::new();
    f.take(MAX_PART + 1)
        .read_to_string(&mut s)
        .map_err(|e| ExtractError(format!("{name}: {e}")))?;
    if s.len() as u64 > MAX_PART {
        return Err(ExtractError(format!("{name} exceeded its declared size")));
    }
    Ok(Some(s))
}

/// Value of the attribute whose local name is `local` (namespace prefix ignored).
pub(crate) fn attr_local(e: &BytesStart<'_>, local: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == local)
        .map(|a| a.value.to_string())
}

/// Resolve the content of an `&...;` reference (between `&` and `;`).
pub(crate) fn resolve_ref(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            let n = name.strip_prefix('#')?;
            let code = match n.strip_prefix(['x', 'X']) {
                Some(h) => u32::from_str_radix(h, 16).ok()?,
                None => n.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

/// Maximum element nesting accepted in HTML and XML documents. Browsers stop
/// at 512; real documents are far shallower. Pathologically deep input makes
/// tree builders and path-tracking code slow (quadratic), so it is refused
/// before any parser runs.
pub(crate) const MAX_NESTING: usize = 1024;

const VOID: &[&[u8]] = &[b"area", b"base", b"br", b"col", b"embed", b"hr", b"img", b"input", b"link", b"meta", b"param", b"source", b"track", b"wbr"];

/// Cheap single-pass estimate of the deepest element nesting. Counts opening
/// tags and closing tags; ignores comments, CDATA, processing instructions,
/// self-closing tags, HTML void elements, and the raw text of script/style.
pub(crate) fn check_nesting(bytes: &[u8], html: bool) -> Result<(), ExtractError> {
    let (mut depth, mut max, mut i) = (0usize, 0usize, 0usize);
    let n = bytes.len();
    let find = |from: usize, pat: &[u8]| bytes[from..].windows(pat.len()).position(|w| w == pat).map(|p| from + p);
    while i < n {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let Some(&next) = bytes.get(i + 1) else { break };
        match next {
            b'/' => {
                depth = depth.saturating_sub(1);
                i += 2;
            }
            b'!' => {
                let skip_to = if bytes[i..].starts_with(b"<!--") { find(i + 4, b"-->").map(|p| p + 3) } else if bytes[i..].starts_with(b"<![CDATA[") { find(i + 9, b"]]>").map(|p| p + 3) } else { find(i, b">").map(|p| p + 1) };
                i = skip_to.unwrap_or(n);
            }
            b'?' => i = find(i, b"?>").map_or(n, |p| p + 2),
            _ => {
                let end = bytes[i..].iter().position(|&b| b == b'>').map_or(n, |p| i + p);
                let tag = &bytes[i + 1..end.min(n)];
                let self_closing = tag.last() == Some(&b'/');
                let name_end = tag.iter().position(|b| b.is_ascii_whitespace() || *b == b'/').unwrap_or(tag.len());
                let name = tag[..name_end].to_ascii_lowercase();
                i = end + 1;
                if self_closing || (html && VOID.contains(&name.as_slice())) {
                    continue;
                }
                if html && (name == b"script" || name == b"style") {
                    let close: &[u8] = if name == b"script" { b"</script" } else { b"</style" };
                    let lower: Vec<u8> = bytes[i.min(n)..].iter().take(8 << 20).map(u8::to_ascii_lowercase).collect();
                    i = lower.windows(close.len()).position(|w| w == close).map_or(n, |p| i + p);
                    continue;
                }
                depth += 1;
                max = max.max(depth);
                if max > MAX_NESTING {
                    return Err(ExtractError(format!("markup is nested more than {MAX_NESTING} levels deep")));
                }
            }
        }
    }
    Ok(())
}
