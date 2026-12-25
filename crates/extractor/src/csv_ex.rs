use knowzip_knowledge::Location;

use crate::{decode_text, ExtractError, Extractor, Segment};

const ROWS_PER_SEGMENT: usize = 25;

/// CSV/TSV: row groups, each row rendered as `column: value` pairs so the
/// header travels with every chunk. Locations use 1-based data row numbers.
pub struct Csv;

impl Extractor for Csv {
    fn kind(&self) -> &'static str {
        "csv"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["csv", "tsv"]
    }
    fn extract(&self, bytes: &[u8]) -> Result<Vec<Segment>, ExtractError> {
        let text = decode_text(bytes)?;
        let first = text.lines().next().unwrap_or("");
        let delim = if first.matches('\t').count() > first.matches(',').count() { b'\t' } else { b',' };
        let mut rdr = csv::ReaderBuilder::new().delimiter(delim).flexible(true).from_reader(text.as_bytes());
        let headers: Vec<String> =
            rdr.headers().map_err(|e| ExtractError(e.to_string()))?.iter().map(str::to_string).collect();

        let mut out = Vec::new();
        let (mut group, mut start, mut n) = (String::new(), 1u64, 0u64);
        for rec in rdr.records() {
            let rec = rec.map_err(|e| ExtractError(format!("row {}: {e}", n + 1)))?;
            n += 1;
            let line: Vec<String> = rec
                .iter()
                .enumerate()
                .filter(|(_, v)| !v.trim().is_empty())
                .map(|(i, v)| match headers.get(i) {
                    Some(h) if !h.is_empty() => format!("{h}: {}", v.trim()),
                    _ => v.trim().to_string(),
                })
                .collect();
            group.push_str(&format!("Row {n}: {}\n", line.join(" | ")));
            if (n - start + 1) as usize == ROWS_PER_SEGMENT {
                out.push(Segment { location: Location::Rows { start, end: n }, heading: None, text: std::mem::take(&mut group) });
                start = n + 1;
            }
        }
        if !group.is_empty() {
            out.push(Segment { location: Location::Rows { start, end: n }, heading: None, text: group });
        }
        Ok(out)
    }
}
