use knowzip_knowledge::Location;
use quick_xml::{events::Event, Reader};

use crate::{
    xml_util::{attr_local, open_zip, read_part, resolve_ref},
    ExtractError, Extractor, Segment,
};

/// PPTX: one segment per slide (title shape becomes the heading), plus
/// speaker notes. Tables inside slides are included as `cell | cell` lines.
pub struct Pptx;

struct Shape {
    ph: Option<String>,
    text: String,
}

fn shapes(xml: &str) -> Result<Vec<Shape>, ExtractError> {
    let mut reader = Reader::from_str(xml);
    let mut out = Vec::new();
    let mut cur: Option<Shape> = None;
    let mut in_t = false;
    loop {
        match reader.read_event().map_err(|e| ExtractError(format!("XML error: {e}")))? {
            Event::Eof => break,
            Event::Start(e) => match e.local_name().as_ref() {
                "sp" | "graphicFrame" => cur = Some(Shape { ph: None, text: String::new() }),
                "t" => in_t = true,
                "ph" => {
                    if let Some(s) = cur.as_mut() {
                        s.ph = Some(attr_local(&e, "type").unwrap_or_else(|| "body".into()));
                    }
                }
                _ => {}
            },
            Event::Empty(e) if e.local_name().as_ref() == "ph" => {
                if let Some(s) = cur.as_mut() {
                    s.ph = Some(attr_local(&e, "type").unwrap_or_else(|| "body".into()));
                }
            }
            Event::Text(t) if in_t => {
                if let Some(s) = cur.as_mut() {
                    s.text.push_str(&t.xml10_content());
                }
            }
            Event::GeneralRef(r) if in_t => {
                if let (Some(s), Some(c)) = (cur.as_mut(), resolve_ref(&r)) {
                    s.text.push(c);
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                "t" => in_t = false,
                "p" | "tr" => {
                    if let Some(s) = cur.as_mut() {
                        s.text.push('\n');
                    }
                }
                "tc" => {
                    if let Some(s) = cur.as_mut() {
                        let t = s.text.trim_end_matches('\n').len();
                        s.text.truncate(t);
                        s.text.push_str(" | ");
                    }
                }
                "sp" | "graphicFrame" => out.extend(cur.take()),
                _ => {}
            },
            _ => {}
        }
    }
    Ok(out)
}

fn part_number(name: &str, prefix: &str) -> Option<u32> {
    name.strip_prefix(prefix)?.strip_suffix(".xml")?.parse().ok()
}

impl Extractor for Pptx {
    fn kind(&self) -> &'static str {
        "pptx"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["pptx"]
    }
    fn extract(&self, bytes: &[u8]) -> Result<Vec<Segment>, ExtractError> {
        let mut zip = open_zip(bytes)?;
        let mut slides: Vec<u32> = zip
            .file_names()
            .filter_map(|n| n.ok().and_then(|n| part_number(&n, "ppt/slides/slide")))
            .collect();
        slides.sort_unstable();
        let had_slides = !slides.is_empty();
        let mut out = Vec::new();
        for n in slides {
            let Some(xml) = read_part(&mut zip, &format!("ppt/slides/slide{n}.xml"))? else { continue };
            let (mut title, mut body) = (String::new(), String::new());
            for s in shapes(&xml)? {
                let text = s.text.trim();
                if text.is_empty() {
                    continue;
                }
                match s.ph.as_deref() {
                    Some("title" | "ctrTitle") => title = text.to_string(),
                    Some("sldNum" | "ftr" | "dt") => {}
                    _ => {
                        body.push_str(text);
                        body.push_str("\n\n");
                    }
                }
            }
            if let Some(notes) = read_part(&mut zip, &format!("ppt/notesSlides/notesSlide{n}.xml"))? {
                let t: Vec<_> = shapes(&notes)?
                    .into_iter()
                    .filter(|s| s.ph.as_deref() == Some("body"))
                    .map(|s| s.text.trim().to_string())
                    .filter(|t| !t.is_empty())
                    .collect();
                if !t.is_empty() {
                    body.push_str("Speaker notes: ");
                    body.push_str(&t.join("\n"));
                    body.push('\n');
                }
            }
            let text = if title.is_empty() { body.trim().to_string() } else { format!("{title}\n\n{}", body.trim()) };
            if !text.trim().is_empty() {
                out.push(Segment {
                    location: Location::Slide { number: n },
                    heading: (!title.is_empty()).then_some(title),
                    text: text.trim().to_string(),
                });
            }
        }
        if !had_slides {
            return Err(ExtractError("no slides found".into()));
        }
        Ok(out)
    }
}
