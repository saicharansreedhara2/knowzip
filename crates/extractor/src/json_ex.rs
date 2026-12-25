use knowzip_knowledge::Location;
use serde_json::Value;

use crate::{decode_text, ExtractError, Extractor, Segment};

const ITEMS_PER_SEGMENT: usize = 20;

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
        let v: Value = serde_json::from_str(decode_text(bytes)?).map_err(|e| ExtractError(e.to_string()))?;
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
                for (g, items) in a.chunks(ITEMS_PER_SEGMENT).enumerate() {
                    let base = g * ITEMS_PER_SEGMENT;
                    let mut t = String::new();
                    for (i, item) in items.iter().enumerate() {
                        flatten(&format!("[{}]", base + i), item, &mut t);
                    }
                    let (start, end) = (base as u64 + 1, (base + items.len()) as u64);
                    push(Location::Rows { start, end }, None, t);
                }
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
