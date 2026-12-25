use std::io::Cursor;

use calamine::{open_workbook_auto_from_rs, Reader};
use knowzip_knowledge::Location;

use crate::{xml_util::open_zip, ExtractError, Extractor, Segment};

const ROWS_PER_SEGMENT: usize = 25;

/// Spreadsheets (xlsx/xlsm/xls/ods): per sheet, row groups with the header
/// row repeated, located by Excel-style ranges ("A2:D26"). Formula cells
/// contribute their cached values.
pub struct Spreadsheet;

fn col_name(mut c: u32) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + (c % 26) as u8);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).expect("ascii")
}

impl Extractor for Spreadsheet {
    fn kind(&self) -> &'static str {
        "spreadsheet"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["xlsx", "xlsm", "xls", "ods"]
    }
    fn extract(&self, bytes: &[u8]) -> Result<Vec<Segment>, ExtractError> {
        // xlsx/xlsm/ods are ZIP containers: judge their unpacked size before the
        // spreadsheet reader loads whole sheets into memory. (Legacy .xls is not a ZIP.)
        if bytes.starts_with(b"PK") {
            open_zip(bytes)?;
        }
        let mut wb = open_workbook_auto_from_rs(Cursor::new(bytes))
            .map_err(|e| ExtractError(format!("cannot open workbook: {e}")))?;
        let mut out = Vec::new();
        for name in wb.sheet_names() {
            let range = wb
                .worksheet_range(&name)
                .map_err(|e| ExtractError(format!("sheet {name:?}: {e}")))?;
            let Some((r0, c0)) = range.start() else { continue };
            let rows: Vec<Vec<String>> = range
                .rows()
                .map(|r| r.iter().map(|c| c.to_string().trim().to_string()).collect())
                .collect();
            if rows.is_empty() {
                continue;
            }
            let ncols = rows.iter().map(Vec::len).max().unwrap_or(0) as u32;
            let (headers, data_from) = if rows.len() > 1 { (Some(&rows[0]), 1) } else { (None, 0) };
            for (g, group) in rows[data_from..].chunks(ROWS_PER_SEGMENT).enumerate() {
                let first = data_from + g * ROWS_PER_SEGMENT;
                let mut text = String::new();
                if let Some(h) = headers {
                    text.push_str(&format!("Sheet {name}. Columns: {}\n", h.join(", ")));
                }
                for (i, row) in group.iter().enumerate() {
                    let cells: Vec<String> = row
                        .iter()
                        .enumerate()
                        .filter(|(_, v)| !v.is_empty())
                        .map(|(c, v)| match headers.and_then(|h| h.get(c)).filter(|h| !h.is_empty()) {
                            Some(h) => format!("{h}: {v}"),
                            None => v.clone(),
                        })
                        .collect();
                    if !cells.is_empty() {
                        text.push_str(&format!("Row {}: {}\n", r0 as usize + first + i + 1, cells.join(" | ")));
                    }
                }
                if text.lines().count() <= usize::from(headers.is_some()) {
                    continue;
                }
                let (a, b) = (r0 as usize + first + 1, r0 as usize + first + group.len());
                let range = format!("{}{a}:{}{b}", col_name(c0), col_name(c0 + ncols.saturating_sub(1)));
                out.push(Segment {
                    location: Location::Sheet { name: name.clone(), range },
                    heading: Some(name.clone()),
                    text,
                });
            }
        }
        Ok(out)
    }
}
