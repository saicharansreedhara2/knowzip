use scraper::{node::Node, ElementRef, Html, Selector};

use crate::{decode_text, sections::Sections, ExtractError, Extractor, Segment};

/// HTML: heading-aware sections. Navigation, scripts, styles, footers and
/// other boilerplate elements are skipped. Links are never followed.
pub struct HtmlDoc;

const SKIP: &[&str] = &["script", "style", "noscript", "template", "nav", "footer", "aside", "svg", "head", "iframe"];
const BLOCK: &[&str] = &[
    "p", "div", "section", "article", "main", "ul", "ol", "li", "blockquote", "pre", "table", "tr", "br",
    "hr", "dl", "dt", "dd", "figure", "figcaption", "header", "form", "fieldset", "details", "summary",
];

struct Walker {
    sec: Sections,
    buf: String,
    pre: bool,
}

impl Walker {
    fn flush(&mut self) {
        let t: Vec<&str> = self.buf.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        if !t.is_empty() {
            self.sec.paragraph(&t.join("\n"));
        }
        self.buf.clear();
    }

    fn text(&mut self, s: &str) {
        if self.pre {
            self.buf.push_str(s);
            return;
        }
        let mut last_space = self.buf.is_empty() || self.buf.ends_with(char::is_whitespace);
        for c in s.chars() {
            if c.is_whitespace() {
                if !last_space {
                    self.buf.push(' ');
                }
                last_space = true;
            } else {
                self.buf.push(c);
                last_space = false;
            }
        }
    }

    fn walk(&mut self, el: ElementRef<'_>) {
        for child in el.children() {
            match child.value() {
                Node::Text(t) => self.text(t),
                Node::Element(e) => {
                    let name = e.name();
                    let Some(child_el) = ElementRef::wrap(child) else { continue };
                    if SKIP.contains(&name) || e.attr("hidden").is_some() || e.attr("aria-hidden") == Some("true") {
                        continue;
                    }
                    if let Some(level) = name.strip_prefix('h').and_then(|n| n.parse::<usize>().ok()).filter(|l| (1..=6).contains(l)) {
                        self.flush();
                        let title = child_el.text().collect::<Vec<_>>().join(" ");
                        self.sec.heading(level, &title.split_whitespace().collect::<Vec<_>>().join(" "));
                        continue;
                    }
                    match name {
                        "td" | "th" => {
                            self.walk(child_el);
                            self.buf.push_str(" | ");
                        }
                        "tr" => {
                            self.flush();
                            self.walk(child_el);
                            let line = self.buf.trim().trim_end_matches('|').trim().to_string();
                            self.buf.clear();
                            self.sec.line(&line);
                        }
                        "br" => self.buf.push('\n'),
                        n if BLOCK.contains(&n) => {
                            self.flush();
                            let was = self.pre;
                            self.pre |= n == "pre";
                            self.walk(child_el);
                            self.pre = was;
                            self.flush();
                            if n == "table" {
                                self.sec.break_paragraph();
                            }
                        }
                        _ => self.walk(child_el),
                    }
                }
                _ => {}
            }
        }
    }
}

impl Extractor for HtmlDoc {
    fn kind(&self) -> &'static str {
        "html"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["html", "htm", "xhtml"]
    }
    fn extract(&self, bytes: &[u8]) -> Result<Vec<Segment>, ExtractError> {
        crate::xml_util::check_nesting(bytes, true)?;
        let doc = Html::parse_document(&decode_text(bytes)?);
        let body = Selector::parse("body").expect("valid selector");
        let root = doc.select(&body).next().unwrap_or_else(|| doc.root_element());
        let mut w = Walker { sec: Sections::new(), buf: String::new(), pre: false };
        w.walk(root);
        w.flush();
        Ok(w.sec.finish())
    }
}
