use knowzip_knowledge::Location;

use crate::Segment;

/// Accumulates heading-structured text into one segment per section, tagged
/// with the heading path ("Guide > Install"). Shared by DOCX and HTML.
pub(crate) struct Sections {
    stack: Vec<(usize, String)>,
    cur: String,
    out: Vec<Segment>,
}

impl Sections {
    pub fn new() -> Self {
        Self { stack: Vec::new(), cur: String::new(), out: Vec::new() }
    }

    pub fn heading(&mut self, level: usize, title: &str) {
        let title = title.trim();
        if title.is_empty() {
            return;
        }
        self.flush();
        while self.stack.last().is_some_and(|(l, _)| *l >= level) {
            self.stack.pop();
        }
        self.stack.push((level, title.to_string()));
    }

    /// A paragraph (separated from neighbours by a blank line).
    pub fn paragraph(&mut self, text: &str) {
        let t = text.trim();
        if !t.is_empty() {
            self.cur.push_str(t);
            self.cur.push_str("\n\n");
        }
    }

    /// A line that stays attached to the previous line (e.g. a table row).
    pub fn line(&mut self, text: &str) {
        let t = text.trim();
        if !t.is_empty() {
            self.cur.push_str(t);
            self.cur.push('\n');
        }
    }

    pub fn break_paragraph(&mut self) {
        if !self.cur.is_empty() && !self.cur.ends_with("\n\n") {
            self.cur.push('\n');
        }
    }

    fn flush(&mut self) {
        let body = self.cur.trim();
        if !body.is_empty() {
            let path = self.stack.iter().map(|(_, h)| h.as_str()).collect::<Vec<_>>().join(" > ");
            let (location, heading) = if path.is_empty() {
                (Location::Document, None)
            } else {
                (Location::Section { path: path.clone() }, Some(path))
            };
            self.out.push(Segment { location, heading, text: body.to_string() });
        }
        self.cur.clear();
    }

    pub fn finish(mut self) -> Vec<Segment> {
        self.flush();
        self.out
    }
}
