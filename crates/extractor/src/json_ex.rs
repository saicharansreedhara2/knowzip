use knowzip_knowledge::Location;
use serde_json::Value;

use crate::{decode_text, ExtractError, Extractor, Segment};

const ITEMS_PER_SEGMENT: usize = 20;
/// An array item with more text than this is its own segment.
const LONG_ITEM_CHARS: usize = 400;
/// Short items are grouped only up to about this much text.
const MAX_GROUP_CHARS: usize = 4000;

/// JSON: top-level object keys become sections; top-level arrays become
/// item groups. Values are flattened to `a.b[0].c: value` lines so key
/// paths are searchable.
pub struct Json;

fn flatten(prefix: &str, v: &Value, out: &mut String) {
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                let p = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                flatten(&p, v, out);
            }
        }
        Value::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                flatten(&format!("{prefix}[{i}]"), v, out);
            }
        }
        Value::Null => {}
        Value::String(s) => out.push_str(&format!("{prefix}: {s}\n")),
        other => out.push_str(&format!("{prefix}: {other}\n")),
    }
}

impl Extractor for Json {
    fn kind(&self) -> &'static str {
        "json"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["json"]
    }
    fn extract(&self, bytes: &[u8]) -> Result<Vec<Segment>, ExtractError> {
        let v: Value = serde_json::from_str(&decode_text(bytes)?).map_err(|e| ExtractError(e.to_string()))?;
        let mut out = Vec::new();
        let mut push = |location, heading, text: String| {
            if !text.trim().is_empty() {
                out.push(Segment { location, heading, text });
            }
        };
        match &v {
            Value::Object(m) => {
                for (k, val) in m {
                    let mut t = String::new();
                    flatten(k, val, &mut t);
                    push(Location::Section { path: k.clone() }, Some(k.clone()), t);
                }
            }
            Value::Array(a) => {
                // Small items are grouped; a long item (a document, an article) is its own
                // segment so a passage never spans two items, its location names one item,
                // and its title (when it has one) is the heading.
                let flush = |push: &mut dyn FnMut(Location, Option<String>, String), text: &mut String, start: usize, end: usize| {
                    if !text.is_empty() {
                        push(Location::Rows { start: start as u64 + 1, end: end as u64 }, None, std::mem::take(text));
                    }
                };
                let (mut group, mut start) = (String::new(), 0usize);
                for (i, item) in a.iter().enumerate() {
                    let mut t = String::new();
                    flatten(&format!("[{i}]"), item, &mut t);
                    let long = t.len() > LONG_ITEM_CHARS;
                    if (long || group.len() + t.len() > MAX_GROUP_CHARS) && !group.is_empty() {
                        flush(&mut push, &mut group, start, i);
                    }
                    if group.is_empty() {
                        start = i;
                    }
                    if long {
                        let heading = item.as_object().and_then(|o| ["title", "name", "heading", "subject", "headline"].iter().find_map(|k| o.get(*k)?.as_str())).map(|h| h.trim().chars().take(120).collect::<String>()).filter(|h| !h.is_empty());
                        push(Location::Rows { start: i as u64 + 1, end: i as u64 + 1 }, heading, t);
                    } else {
                        group.push_str(&t);
                        if i + 1 - start == ITEMS_PER_SEGMENT {
                            flush(&mut push, &mut group, start, i + 1);
                        }
                    }
                }
                let end = a.len();
                flush(&mut push, &mut group, start, end);
            }
            scalar => {
                let mut t = String::new();
                flatten("value", scalar, &mut t);
                push(Location::Document, None, t);
            }
        }
        Ok(out)
    }
}
