use knowzip_knowledge::Location;

use crate::{decode_text, ExtractError, Extractor, Segment};

const ROWS_PER_SEGMENT: usize = 25;
/// A row longer than this many bytes (an article, a long comment) is its own segment, so a passage
/// never runs across two rows and its location names exactly one row.
const LONG_ROW_BYTES: usize = 400;
/// Short rows are grouped only up to about this much text.
const MAX_GROUP_BYTES: usize = 4000;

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
        // Excel can put "sep=;" on the first line to say which separator the file uses; it is not data.
        let (declared, text) = match text.split_once('\n') {
            Some((l, rest)) if l.trim().len() == 5 && l.trim().starts_with("sep=") => (l.trim().as_bytes().get(4).copied(), rest),
            _ => (None, &text[..]),
        };
        let first = text.lines().next().unwrap_or("");
        // Comma unless another separator is clearly more common in the header line
        // (semicolons are what many European spreadsheets export).
        let guessed = b"\t;|"
            .iter()
            .copied()
            .fold((b',', first.matches(',').count()), |best, d| {
                let n = first.matches(d as char).count();
                if n > best.1 { (d, n) } else { best }
            })
            .0;
        let delim = declared.filter(|d| d.is_ascii_punctuation() || *d == b'\t').unwrap_or(guessed);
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
            let row = format!("Row {n}: {}\n", line.join(" | "));
            if row.len() > LONG_ROW_BYTES || group.len() + row.len() > MAX_GROUP_BYTES {
                // Close what is pending, then give this row (or start a new group) its own segment.
                if !group.is_empty() {
                    out.push(Segment { location: Location::Rows { start, end: n - 1 }, heading: None, text: std::mem::take(&mut group) });
                }
                start = n;
            }
            group.push_str(&row);
            if row.len() > LONG_ROW_BYTES || (n - start + 1) as usize == ROWS_PER_SEGMENT {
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
