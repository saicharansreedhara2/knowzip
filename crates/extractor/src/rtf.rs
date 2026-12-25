use knowzip_knowledge::Location;

use crate::{ExtractError, Extractor, Segment};

/// RTF: plain text with paragraph breaks. Formatting, fonts, colours,
/// embedded pictures and other "destinations" are skipped; `\'hh` bytes
/// (Windows-1252) and `\uN` Unicode escapes are decoded.
pub struct Rtf;

/// Windows-1252 for 0x80..=0x9F (the part that differs from Latin-1).
const CP1252: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

fn cp1252(b: u8) -> char {
    if (0x80..=0x9F).contains(&b) { CP1252[(b - 0x80) as usize] } else { b as char }
}

/// Destinations whose content is never document text.
const SKIP: &[&str] = &[
    "fonttbl", "colortbl", "stylesheet", "info", "pict", "header", "footer", "headerl", "headerr", "footerl", "footerr", "footnote", "object",
    "themedata", "colorschememapping", "latentstyles", "datastore", "listtable", "listoverridetable", "rsidtbl", "generator", "expandedcolortbl",
    "fldinst", "xmlnstbl", "private", "revtbl", "mmathPr", "wgrffmtfilter", "pgdsctbl", "listtext",
];

impl Extractor for Rtf {
    fn kind(&self) -> &'static str {
        "rtf"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["rtf"]
    }
    fn extract(&self, bytes: &[u8]) -> Result<Vec<Segment>, ExtractError> {
        if !bytes.starts_with(b"{\\rtf") {
            return Err(ExtractError("not an RTF document (missing {\\rtf header)".into()));
        }
        let mut out = String::new();
        // One entry per open group: is its content being skipped?
        let mut stack: Vec<bool> = vec![false];
        let mut uc_skip = 0usize; // fallback characters to ignore after \uN
        let mut uc_count = 1usize;
        let mut i = 0;
        let mut pending_dest = false; // just saw "\*" in this group
        while i < bytes.len() {
            let b = bytes[i];
            let skipping = *stack.last().unwrap_or(&false);
            match b {
                b'{' => {
                    stack.push(skipping);
                    pending_dest = false;
                    i += 1;
                }
                b'}' => {
                    if stack.len() > 1 {
                        stack.pop();
                    }
                    i += 1;
                }
                b'\\' => {
                    i += 1;
                    let Some(&c) = bytes.get(i) else { break };
                    match c {
                        b'\\' | b'{' | b'}' => {
                            if !skipping && uc_skip == 0 {
                                out.push(c as char);
                            }
                            uc_skip = uc_skip.saturating_sub(1);
                            i += 1;
                        }
                        b'\'' => {
                            let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                            if let Some(v) = hex {
                                if !skipping && uc_skip == 0 {
                                    out.push(cp1252(v));
                                }
                                uc_skip = uc_skip.saturating_sub(1);
                            }
                            i += 3;
                        }
                        b'*' => {
                            pending_dest = true;
                            if let Some(top) = stack.last_mut() {
                                *top = true; // ignorable destination: skip unless we know it
                            }
                            i += 1;
                        }
                        b'~' => {
                            if !skipping {
                                out.push(' ');
                            }
                            i += 1;
                        }
                        b'-' | b'_' => {
                            if !skipping && c == b'_' {
                                out.push('-');
                            }
                            i += 1;
                        }
                        b'\n' | b'\r' => {
                            if !skipping {
                                out.push_str("\n\n");
                            }
                            i += 1;
                        }
                        c if c.is_ascii_alphabetic() => {
                            let start = i;
                            while bytes.get(i).is_some_and(u8::is_ascii_alphabetic) {
                                i += 1;
                            }
                            let word = std::str::from_utf8(&bytes[start..i]).unwrap_or("");
                            let mut neg = false;
                            if bytes.get(i) == Some(&b'-') {
                                neg = true;
                                i += 1;
                            }
                            let num_start = i;
                            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                                i += 1;
                            }
                            let param: Option<i64> = std::str::from_utf8(&bytes[num_start..i]).ok().and_then(|n| n.parse().ok()).map(|n: i64| if neg { -n } else { n });
                            if bytes.get(i) == Some(&b' ') {
                                i += 1; // the delimiter space belongs to the control word
                            }
                            if SKIP.contains(&word) {
                                if let Some(top) = stack.last_mut() {
                                    *top = true;
                                }
                                pending_dest = false;
                                continue;
                            }
                            if pending_dest {
                                pending_dest = false; // unknown \* destination stays skipped
                                continue;
                            }
                            if skipping {
                                continue;
                            }
                            match word {
                                "par" | "sect" | "page" => out.push_str("\n\n"),
                                "line" => out.push('\n'),
                                "tab" => out.push('\t'),
                                "emdash" => out.push('—'),
                                "endash" => out.push('–'),
                                "bullet" => out.push('•'),
                                "lquote" => out.push('‘'),
                                "rquote" => out.push('’'),
                                "ldblquote" => out.push('“'),
                                "rdblquote" => out.push('”'),
                                "uc" => uc_count = param.unwrap_or(1).max(0) as usize,
                                "u" => {
                                    if let Some(n) = param {
                                        let cp = if n < 0 { (n + 65536) as u32 } else { n as u32 };
                                        out.push(char::from_u32(cp).unwrap_or('\u{fffd}'));
                                        uc_skip = uc_count;
                                    }
                                }
                                _ => {}
                            }
                        }
                        _ => i += 1,
                    }
                }
                b'\r' | b'\n' => i += 1, // raw line breaks in RTF source are not text
                _ => {
                    if !skipping {
                        if uc_skip > 0 {
                            uc_skip -= 1;
                        } else {
                            // Plain bytes: valid UTF-8 sequences pass through, others are Latin-1.
                            let ch_len = match b {
                                0xC0..=0xDF => 2,
                                0xE0..=0xEF => 3,
                                0xF0..=0xF7 => 4,
                                _ => 1,
                            };
                            match bytes.get(i..i + ch_len).and_then(|s| std::str::from_utf8(s).ok()) {
                                Some(s) if ch_len > 1 => {
                                    out.push_str(s);
                                    i += ch_len;
                                    continue;
                                }
                                _ => out.push(if b < 0x80 { b as char } else { cp1252(b) }),
                            }
                        }
                    }
                    i += 1;
                }
            }
        }
        // Tidy: collapse runs of blank lines and trailing spaces.
        let text: String = out.lines().map(str::trim_end).collect::<Vec<_>>().join("\n");
        let mut tidy = String::new();
        let mut blank = 0;
        for l in text.lines() {
            if l.trim().is_empty() {
                blank += 1;
                if blank == 1 {
                    tidy.push('\n');
                }
            } else {
                blank = 0;
                tidy.push_str(l);
                tidy.push('\n');
            }
        }
        let tidy = tidy.trim().to_string();
        if tidy.is_empty() {
            return Ok(vec![]);
        }
        Ok(vec![Segment { location: Location::Document, heading: None, text: tidy }])
    }
}
