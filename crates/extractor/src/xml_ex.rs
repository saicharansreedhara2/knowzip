use knowzip_knowledge::Location;
use quick_xml::{events::Event, Reader};

use crate::{
    decode_text,
    xml_util::resolve_ref,
    ExtractError, Extractor, Segment,
};

const ELEMENTS_PER_SEGMENT: usize = 20;

/// Generic XML: text and attributes flattened to `a/b@attr: value` lines,
/// grouped by the root's children. External entities are never resolved.
pub struct Xml;

impl Extractor for Xml {
    fn kind(&self) -> &'static str {
        "xml"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["xml"]
    }
    fn extract(&self, bytes: &[u8]) -> Result<Vec<Segment>, ExtractError> {
        crate::xml_util::check_nesting(bytes, false)?;
        let xml = decode_text(bytes)?;
        let mut reader = Reader::from_str(&xml);
        let mut stack: Vec<String> = Vec::new();
        let (mut text, mut pending) = (String::new(), String::new());
        let (mut out, mut group_first, mut count, mut start) = (Vec::new(), None::<String>, 0usize, 1usize);
        let mut done = 0usize;

        let flush = |out: &mut Vec<Segment>, text: &mut String, first: &mut Option<String>, count: &mut usize, start: usize, done: usize| {
            if !text.trim().is_empty() {
                out.push(Segment {
                    location: Location::Rows { start: start as u64, end: done as u64 },
                    heading: first.take(),
                    text: std::mem::take(text),
                });
            }
            *count = 0;
        };

        // Shared by `</x>` and self-closing `<x/>`: emit text, count top-level
        // elements, flush full groups, and leave the element.
        macro_rules! end_element {
            () => {{
                let p = pending.split_whitespace().collect::<Vec<_>>().join(" ");
                if !p.is_empty() && stack.len() >= 2 {
                    text.push_str(&format!("{}: {p}\n", stack[1..].join("/")));
                }
                pending.clear();
                if stack.len() == 2 {
                    count += 1;
                    done += 1;
                    if count == ELEMENTS_PER_SEGMENT {
                        flush(&mut out, &mut text, &mut group_first, &mut count, start, done);
                        start = done + 1;
                    }
                }
                stack.pop();
            }};
        }

        loop {
            let ev = reader.read_event().map_err(|e| ExtractError(format!("XML error: {e}")))?;
            match &ev {
                Event::Eof => break,
                Event::Start(e) | Event::Empty(e) => {
                    pending.clear();
                    let name = e.local_name().as_ref().to_string();
                    stack.push(name.clone());
                    if stack.len() == 2 && group_first.is_none() {
                        group_first = Some(name);
                    }
                    if stack.len() >= 2 {
                        let path = stack[1..].join("/");
                        for a in e.attributes().flatten() {
                            let v = a.value.to_string();
                            let k = a.key.local_name().as_ref().to_string();
                            if !v.trim().is_empty() {
                                text.push_str(&format!("{path}@{k}: {}\n", v.trim()));
                            }
                        }
                    }
                    if matches!(ev, Event::Empty(_)) {
                        end_element!();
                    }
                }
                Event::Text(t) => pending.push_str(&t.xml10_content()),
                Event::CData(c) => pending.push_str(&c.xml10_content()),
                Event::GeneralRef(r) => {
                    if let Some(c) = resolve_ref(r) {
                        pending.push(c);
                    }
                }
                Event::End(_) => end_element!(),
                _ => {}
            }
        }
        flush(&mut out, &mut text, &mut group_first, &mut count, start, done);
        Ok(out)
    }
}
