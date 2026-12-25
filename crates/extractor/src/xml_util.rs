use std::io::{Cursor, Read};

use quick_xml::events::BytesStart;
use zip::{result::ZipError, ZipArchive};

use crate::ExtractError;

/// Largest single XML part we will read out of an Office container.
const MAX_PART: u64 = 64 << 20;

pub(crate) fn open_zip(bytes: &[u8]) -> Result<ZipArchive<Cursor<&[u8]>>, ExtractError> {
    ZipArchive::new(Cursor::new(bytes)).map_err(|e| ExtractError(format!("not a valid Office/ZIP container: {e}")))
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
