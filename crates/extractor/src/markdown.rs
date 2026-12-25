use knowzip_knowledge::Location;

use crate::{decode_text, ExtractError, Extractor, Segment};

/// Heading-aware Markdown: one segment per section, tagged with the heading
/// path ("Guide > Install > Linux"). `#` lines inside fenced code are text.
pub struct Markdown;

fn heading(line: &str) -> Option<(usize, &str)> {
    let t = line.trim_start();
    if line.len() - t.len() > 3 {
        return None;
    }
    let level = t.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = &t[level..];
    if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    Some((level, rest.trim().trim_end_matches('#').trim()))
}

impl Extractor for Markdown {
    fn kind(&self) -> &'static str {
        "markdown"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["md", "markdown"]
    }
    fn extract(&self, bytes: &[u8]) -> Result<Vec<Segment>, ExtractError> {
        let text = decode_text(bytes)?;
        let mut out = Vec::new();
        let mut stack: Vec<(usize, String)> = Vec::new();
        let mut cur = String::new();
        let mut in_fence = false;

        let flush = |out: &mut Vec<Segment>, stack: &[(usize, String)], cur: &mut String| {
            let body = cur.trim();
            if !body.is_empty() {
                let path = stack.iter().map(|(_, h)| h.as_str()).collect::<Vec<_>>().join(" > ");
                let (location, heading) = if path.is_empty() {
                    (Location::Document, None)
                } else {
                    (Location::Section { path: path.clone() }, Some(path))
                };
                out.push(Segment { location, heading, text: body.to_string() });
            }
            cur.clear();
        };

        for line in text.lines() {
            let t = line.trim_start();
            if t.starts_with("```") || t.starts_with("~~~") {
                in_fence = !in_fence;
            }
            match (!in_fence).then(|| heading(line)).flatten() {
                Some((level, title)) => {
                    flush(&mut out, &stack, &mut cur);
                    while stack.last().is_some_and(|(l, _)| *l >= level) {
                        stack.pop();
                    }
                    stack.push((level, title.to_string()));
                }
                None => {
                    cur.push_str(line);
                    cur.push('\n');
                }
            }
        }
        flush(&mut out, &stack, &mut cur);
        Ok(out)
    }
}
