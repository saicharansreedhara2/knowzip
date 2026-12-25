use quick_xml::{events::Event, Reader};

use crate::{
    sections::Sections,
    xml_util::{attr_local, open_zip, read_part, resolve_ref},
    ExtractError, Extractor, Segment,
};

/// DOCX: heading-aware sections from `word/document.xml`. Tables become
/// `cell | cell` lines. Headers, footers, and comments are not indexed.
pub struct Docx;

fn heading_level(style: &str) -> Option<usize> {
    let s = style.to_ascii_lowercase();
    if s == "title" {
        return Some(1);
    }
    let n = s.strip_prefix("heading")?.trim();
    n.parse::<usize>().ok().filter(|l| (1..=9).contains(l))
}

impl Extractor for Docx {
    fn kind(&self) -> &'static str {
        "docx"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["docx"]
    }
    fn extract(&self, bytes: &[u8]) -> Result<Vec<Segment>, ExtractError> {
        let mut zip = open_zip(bytes)?;
        let xml = read_part(&mut zip, "word/document.xml")?
            .ok_or_else(|| ExtractError("word/document.xml not found".into()))?;
        let mut reader = Reader::from_str(&xml);
        let mut sec = Sections::new();
        let (mut para, mut style) = (String::new(), None::<String>);
        let (mut in_t, mut tbl, mut row, mut cell) = (false, 0usize, String::new(), String::new());

        loop {
            match reader.read_event().map_err(|e| ExtractError(format!("XML error: {e}")))? {
                Event::Eof => break,
                Event::Start(e) => match e.local_name().as_ref() {
                    "p" => {
                        para.clear();
                        style = None;
                    }
                    "t" => in_t = true,
                    "tbl" => tbl += 1,
                    "tr" => row.clear(),
                    "tc" => cell.clear(),
                    "pStyle" => style = attr_local(&e, "val"),
                    "tab" => para.push('\t'),
                    "br" | "cr" => para.push('\n'),
                    _ => {}
                },
                Event::Empty(e) => match e.local_name().as_ref() {
                    "pStyle" => style = attr_local(&e, "val"),
                    "tab" => para.push('\t'),
                    "br" | "cr" => para.push('\n'),
                    _ => {}
                },
                Event::Text(t) if in_t => para.push_str(&t.xml10_content()),
                Event::GeneralRef(r) if in_t => {
                    if let Some(c) = resolve_ref(&r) {
                        para.push(c);
                    }
                }
                Event::End(e) => match e.local_name().as_ref() {
                    "t" => in_t = false,
                    "p" => {
                        let text = para.trim();
                        if tbl > 0 {
                            if !text.is_empty() {
                                if !cell.is_empty() {
                                    cell.push(' ');
                                }
                                cell.push_str(text);
                            }
                        } else if let Some(level) = style.as_deref().and_then(heading_level) {
                            sec.heading(level, text);
                        } else {
                            sec.paragraph(text);
                        }
                    }
                    "tc" => {
                        row.push_str(cell.trim());
                        row.push_str(" | ");
                    }
                    "tr" => sec.line(row.trim_end().trim_end_matches('|')),
                    "tbl" => {
                        tbl = tbl.saturating_sub(1);
                        if tbl == 0 {
                            sec.break_paragraph();
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        Ok(sec.finish())
    }
}
