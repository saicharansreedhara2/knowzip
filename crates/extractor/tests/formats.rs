use std::io::Write;

use knowzip_extractor::{Outcome, Registry, Segment};
use knowzip_knowledge::Location;
use zip::{write::SimpleFileOptions, ZipWriter};

fn zipped(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut z = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (n, d) in parts {
        z.start_file(*n, SimpleFileOptions::default()).unwrap();
        z.write_all(d.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
}

fn ok(path: &str, bytes: &[u8]) -> Vec<Segment> {
    match Registry::default().extract(path, bytes) {
        Outcome::Extracted { segments, .. } => segments,
        o => panic!("{path}: {o:?}"),
    }
}

#[test]
fn docx_headings_tables_and_entities() {
    let w = r#"<w:document xmlns:w="x"><w:body>
      <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Budget</w:t></w:r></w:p>
      <w:p><w:r><w:t>Tom &amp; Jerry spent</w:t></w:r><w:r><w:tab/><w:t>40000 dollars.</w:t></w:r></w:p>
      <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Table</w:t></w:r></w:p>
      <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Item</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Cost</w:t></w:r></w:p></w:tc></w:tr>
             <w:tr><w:tc><w:p><w:r><w:t>Pens</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>12</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
    </w:body></w:document>"#;
    let s = ok("a.docx", &zipped(&[("word/document.xml", w)]));
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].heading.as_deref(), Some("Budget"));
    assert!(s[0].text.contains("Tom & Jerry spent\t40000 dollars."));
    assert_eq!(s[1].location, Location::Section { path: "Budget > Table".into() });
    assert_eq!(s[1].text, "Item | Cost\nPens | 12");
}

#[test]
fn pptx_slides_titles_notes_and_ordering() {
    let slide = |title: &str, body: &str| {
        format!(
            r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree>
            <p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>{title}</a:t></a:r></a:p></p:txBody></p:sp>
            <p:sp><p:nvSpPr><p:nvPr><p:ph idx="1"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>{body}</a:t></a:r></a:p></p:txBody></p:sp>
            <p:sp><p:nvSpPr><p:nvPr><p:ph type="sldNum"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>7</a:t></a:r></a:p></p:txBody></p:sp>
            </p:spTree></p:cSld></p:sld>"#
        )
    };
    let notes = r#"<p:notes xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree>
        <p:sp><p:nvSpPr><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>Mention the quokka</a:t></a:r></a:p></p:txBody></p:sp>
        </p:spTree></p:cSld></p:notes>"#;
    let (s2, s10, s1) = (slide("Second", "b2"), slide("Tenth", "b10"), slide("First", "b1"));
    let s = ok(
        "a.pptx",
        &zipped(&[
            ("ppt/slides/slide10.xml", &s10),
            ("ppt/slides/slide2.xml", &s2),
            ("ppt/slides/slide1.xml", &s1),
            ("ppt/notesSlides/notesSlide1.xml", notes),
        ]),
    );
    let order: Vec<_> = s.iter().map(|x| x.location.clone()).collect();
    assert_eq!(order, [Location::Slide { number: 1 }, Location::Slide { number: 2 }, Location::Slide { number: 10 }]);
    assert_eq!(s[0].heading.as_deref(), Some("First"));
    assert!(s[0].text.contains("b1") && s[0].text.contains("Speaker notes: Mention the quokka"));
    assert!(!s[0].text.contains('7'), "slide number placeholder excluded");
}

fn xlsx() -> Vec<u8> {
    let cell = |r: &str, v: &str| format!(r#"<c r="{r}" t="inlineStr"><is><t>{v}</t></is></c>"#);
    let sheet = format!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
        <row r="1">{}{}</row><row r="2">{}<c r="B2"><v>700000</v></c></row><row r="3">{}<c r="B3"><v>285000</v></c></row></sheetData></worksheet>"#,
        cell("A1", "city"), cell("B1", "pop"), cell("A2", "Oslo"), cell("A3", "Bergen")
    );
    zipped(&[
        ("[Content_Types].xml", r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#),
        ("_rels/.rels", r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#),
        ("xl/workbook.xml", r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Cities" sheetId="1" r:id="rId1"/></sheets></workbook>"#),
        ("xl/_rels/workbook.xml.rels", r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#),
        ("xl/worksheets/sheet1.xml", &sheet),
    ])
}

#[test]
fn xlsx_rows_headers_and_ranges() {
    let s = ok("c.xlsx", &xlsx());
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].location, Location::Sheet { name: "Cities".into(), range: "A2:B3".into() });
    assert!(s[0].text.contains("Row 2: city: Oslo | pop: 700000"), "{}", s[0].text);
    assert!(s[0].text.contains("Row 3: city: Bergen | pop: 285000"));
}

fn pdf(pages: &[&str]) -> Vec<u8> {
    use lopdf::{content::{Content, Operation}, dictionary, Document, Object, Stream};
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! {"Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica"});
    let res = doc.add_object(dictionary! {"Font" => dictionary! {"F1" => font}});
    let mut kids = Vec::new();
    for text in pages {
        let content = Content {
            operations: vec![
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec!["F1".into(), 12.into()]),
                Operation::new("Td", vec![72.into(), 700.into()]),
                Operation::new("Tj", vec![Object::string_literal(*text)]),
                Operation::new("ET", vec![]),
            ],
        };
        let cid = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
        let pid = doc.add_object(dictionary! {"Type" => "Page", "Parent" => pages_id, "Contents" => cid});
        kids.push(pid.into());
    }
    let n = kids.len() as i64;
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
        "Type" => "Pages", "Kids" => kids, "Count" => n, "Resources" => res,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
    }));
    let cat = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages_id});
    doc.trailer.set("Root", cat);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[test]
fn pdf_is_page_aware() {
    let s = ok("r.pdf", &pdf(&["First page about quokkas", "Second page about budgets"]));
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].location, Location::Page { number: 1 });
    assert!(s[1].text.contains("budgets"));
}

#[test]
fn pdf_without_text_is_reported() {
    let r = Registry::default().extract("scan.pdf", &pdf(&[""]));
    assert!(matches!(r, Outcome::Failed { ref reason, .. } if reason.contains("OCR")), "{r:?}");
}

#[test]
fn html_skips_boilerplate_and_keeps_structure() {
    let h = r#"<html><head><title>x</title><style>p{}</style></head><body>
      <nav><a href="/">Home</a> <a href="/about">About</a></nav>
      <h1>Guide</h1><p>Intro   text <b>bold</b> here.</p>
      <h2>Install</h2><ul><li>Step one</li><li>Step two</li></ul>
      <table><tr><th>k</th><th>v</th></tr><tr><td>a</td><td>1</td></tr></table>
      <script>alert('x')</script><footer>Copyright</footer></body></html>"#;
    let s = ok("p.html", h.as_bytes());
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].heading.as_deref(), Some("Guide"));
    assert_eq!(s[0].text, "Intro text bold here.");
    assert_eq!(s[1].location, Location::Section { path: "Guide > Install".into() });
    assert!(s[1].text.contains("Step one\n\nStep two") && s[1].text.contains("k | v\na | 1"), "{:?}", s[1].text);
    let all: String = s.iter().map(|x| x.text.as_str()).collect();
    assert!(!all.contains("Home") && !all.contains("alert") && !all.contains("Copyright"));
}

#[test]
fn xml_flattens_paths_attributes_and_entities() {
    let s = ok("d.xml", br#"<?xml version="1.0"?><lib><book id="7"><title>Tom &amp; Jerry</title></book><book id="8"/></lib>"#);
    assert_eq!(s.len(), 1);
    assert!(s[0].text.contains("book@id: 7") && s[0].text.contains("book/title: Tom & Jerry"), "{}", s[0].text);
    assert_eq!(s[0].location, Location::Rows { start: 1, end: 2 });
}

#[test]
fn garbage_input_fails_cleanly_for_every_binary_format() {
    let r = Registry::default();
    let junk = [0xFFu8, 0x00, 0x13, 0x37, b'%', b'P', b'D', b'F', 1, 2, 3];
    for ext in ["pdf", "docx", "pptx", "xlsx", "xls", "ods", "html", "xml"] {
        match r.extract(&format!("x.{ext}"), &junk) {
            Outcome::Failed { .. } => {}
            Outcome::Extracted { segments, .. } if segments.is_empty() => {}
            o => panic!("{ext}: {o:?}"),
        }
    }
    // truncated real files too
    let p = pdf(&["hello world"]);
    assert!(!matches!(r.extract("t.pdf", &p[..p.len() / 2]), Outcome::Extracted { ref segments, .. } if !segments.is_empty()));
    let x = xlsx();
    assert!(matches!(r.extract("t.xlsx", &x[..x.len() / 2]), Outcome::Failed { .. }));
}

fn pdf_lines(pages: &[Vec<&str>]) -> Vec<u8> {
    use lopdf::{content::{Content, Operation}, dictionary, Document, Object, Stream};
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! {"Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica"});
    let res = doc.add_object(dictionary! {"Font" => dictionary! {"F1" => font}});
    let mut kids = Vec::new();
    for lines in pages {
        let mut ops = vec![Operation::new("BT", vec![]), Operation::new("Tf", vec!["F1".into(), 11.into()]), Operation::new("TL", vec![16.into()]), Operation::new("Td", vec![50.into(), 740.into()])];
        for l in lines {
            ops.push(Operation::new("Tj", vec![Object::string_literal(*l)]));
            ops.push(Operation::new("T*", vec![]));
        }
        ops.push(Operation::new("ET", vec![]));
        let cid = doc.add_object(Stream::new(dictionary! {}, Content { operations: ops }.encode().unwrap()));
        kids.push(doc.add_object(dictionary! {"Type" => "Page", "Parent" => pages_id, "Contents" => cid}).into());
    }
    let n = kids.len() as i64;
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! {"Type" => "Pages", "Kids" => kids, "Count" => n, "Resources" => res, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()]}));
    let cat = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages_id});
    doc.trailer.set("Root", cat);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[test]
fn pdf_running_headers_footers_and_page_numbers_are_removed() {
    let pages: Vec<Vec<&str>> = (1..=4)
        .map(|n| match n {
            1 => vec!["ACME CONFIDENTIAL", "Chapter one explains the payment outage.", "The gateway failed for 47 minutes.", "Page 1 of 4"],
            2 => vec!["ACME CONFIDENTIAL", "Chapter two lists the root causes.", "Page 2 of 4"],
            3 => vec!["ACME CONFIDENTIAL", "Chapter three assigns follow-up work.", "Page 3 of 4"],
            _ => vec!["ACME CONFIDENTIAL", "Chapter four closes the report.", "Page 4 of 4"],
        })
        .collect();
    let s = ok("r.pdf", &pdf_lines(&pages));
    assert_eq!(s.len(), 4);
    let all: String = s.iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join("\n");
    assert!(!all.contains("ACME CONFIDENTIAL") && !all.contains("Page 1 of 4") && !all.contains("Page 3 of 4"), "{all}");
    assert!(all.contains("47 minutes") && all.contains("Chapter four closes the report."), "content stays: {all}");
    // two pages are too few to tell a header from content: nothing is removed
    let two = ok("t.pdf", &pdf_lines(&pages[..2]));
    assert!(two[0].text.contains("ACME CONFIDENTIAL"));
    // a line that differs per page only by a number is content, not a running header
    let labels: Vec<String> = (1001..=1004).map(|n| format!("Invoice {n}")).collect();
    let inv: Vec<Vec<&str>> = labels.iter().map(|l| vec![l.as_str(), "Amount due", "Thanks"]).collect();
    let invoices = ok("inv.pdf", &pdf_lines(&inv));
    assert!(invoices.iter().enumerate().all(|(i, s)| s.text.contains(&format!("Invoice {}", 1001 + i))), "{invoices:?}");
    // a line that is repeated on only some pages is content
    let some = ok("u.pdf", &pdf_lines(&[vec!["Note: see appendix", "Alpha"], vec!["Beta"], vec!["Gamma"], vec!["Delta"], vec!["Epsilon"]]));
    assert!(some[0].text.contains("Note: see appendix"));
}

#[test]
fn rtf_text_is_extracted_without_markup() {
    let rtf = br"{\rtf1\ansi\deff0{\fonttbl{\f0 Helvetica;}}{\colortbl;\red0\green0\blue0;}{\*\generator Riched20 10.0}{\info{\title Secret}}\f0\fs24 Hello \b bold\b0  world\par Second paragraph with caf\'e9 and \u8364? 40\tab units \emdash done\par {\pict\wmetafile8 0102030405}Last \{braces\} and \\ slash.\par}";
    let s = ok("a.rtf", rtf);
    assert_eq!(s.len(), 1);
    let t = &s[0].text;
    // the space after a control word (\emdash) is a delimiter, not text
    assert!(t.starts_with("Hello bold world\n\nSecond paragraph with café and € 40\tunits —done"), "{t:?}");
    assert!(t.contains(r"Last {braces} and \ slash."), "{t:?}");
    for junk in ["Helvetica", "Riched20", "Secret", "0102030405", r"\par", "fonttbl"] {
        assert!(!t.contains(junk), "{junk} leaked into {t:?}");
    }
    assert!(matches!(Registry::default().extract("x.rtf", b"plain text, not rtf"), Outcome::Failed { .. }));
    assert!(ok("empty.rtf", br"{\rtf1\ansi }").is_empty());
}

#[test]
fn the_projects_own_spec_rtf_is_searchable_text() {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/KnowZip-spec.rtf");
    let Ok(bytes) = std::fs::read(&p) else { return };
    let s = ok("KnowZip-spec.rtf", &bytes);
    let t = &s[0].text;
    assert!(t.contains("ZIP Slip") && t.contains("Qwen3 0.6B") && t.contains("Reciprocal Rank Fusion"), "spec text should be readable");
    assert!(!t.contains("fonttbl") && !t.contains(r"\rtf1") && !t.contains("expandedcolortbl"));
    assert!(t.len() > 20_000, "{}", t.len());
}

#[test]
fn absurdly_deep_markup_is_refused_but_normal_nesting_is_fine() {
    let reg = Registry::default();
    let deep = format!("<html><body>{}x{}</body></html>", "<div>".repeat(5000), "</div>".repeat(5000));
    assert!(matches!(reg.extract("deep.html", deep.as_bytes()), Outcome::Failed { ref reason, .. } if reason.contains("nested")), "html");
    let deep = format!("<r>{}x{}</r>", "<a>".repeat(5000), "</a>".repeat(5000));
    assert!(matches!(reg.extract("deep.xml", deep.as_bytes()), Outcome::Failed { .. }), "xml");
    // 200 levels is ordinary: still extracted
    let ok_html = format!("<body>{}real text{}</body>", "<div>".repeat(200), "</div>".repeat(200));
    assert!(matches!(reg.extract("ok.html", ok_html.as_bytes()), Outcome::Extracted { .. }));
    // void tags, comments, scripts and self-closing tags do not count as nesting
    let tricky = format!("<body>{}{}{}<p>hello</p></body>", "<br>".repeat(3000), "<!-- <div><div><div> -->".repeat(500), "<script>if (a<b) { '<div><div>' }</script>".repeat(300));
    assert!(matches!(reg.extract("tricky.html", tricky.as_bytes()), Outcome::Extracted { .. }));
    let sc = format!("<r>{}</r>", "<a/>".repeat(5000));
    assert!(matches!(reg.extract("flat.xml", sc.as_bytes()), Outcome::Extracted { .. }));
}

#[test]
fn text_in_other_encodings_is_indexed() {
    let want = "Jerry: No soup for you! Caf\u{e9} \u{201c}quoted\u{201d}";
    let utf16le: Vec<u8> = std::iter::once(0xFEFFu16).chain(want.encode_utf16()).flat_map(|u| u.to_le_bytes()).collect();
    let utf16be: Vec<u8> = std::iter::once(0xFEFFu16).chain(want.encode_utf16()).flat_map(|u| u.to_be_bytes()).collect();
    let no_bom: Vec<u8> = "Plain western text without any byte order mark.".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    for (name, bytes) in [("a.txt", utf16le), ("b.txt", utf16be)] {
        assert_eq!(ok(name, &bytes)[0].text, want, "{name}");
    }
    assert!(ok("c.txt", &no_bom)[0].text.starts_with("Plain western"));
    // Windows-1252 ("ANSI"): e-acute, curly quotes, euro sign.
    let cp1252 = b"Caf\xe9 \x93quoted\x94 costs 5\x80".to_vec();
    assert_eq!(ok("d.txt", &cp1252)[0].text, "Caf\u{e9} \u{201c}quoted\u{201d} costs 5\u{20ac}");
    // Binary content is still refused.
    let mut bin: Vec<u8> = (0..4000u32).map(|i| (i * 7 % 251) as u8).collect();
    bin[10] = 0;
    assert!(matches!(Registry::default().extract("e.txt", &bin), Outcome::Failed { .. }));
    let ctrl: Vec<u8> = (0..4000u32).map(|i| if i % 3 == 0 { 0x01 } else { 0xC3 }).collect();
    assert!(matches!(Registry::default().extract("f.txt", &ctrl), Outcome::Failed { .. }));
}

#[test]
fn long_csv_rows_get_their_own_exact_location() {
    let article = "word ".repeat(200);
    let csv = format!("data,labels\nshort one,a\n{article},sport\nshort two,b\nshort three,c\n");
    let segs = ok("t.csv", csv.as_bytes());
    let locs: Vec<String> = segs.iter().map(|s| s.location.to_string()).collect();
    assert_eq!(locs, ["row 1", "row 2", "rows 3-4"], "{locs:?}");
    assert!(segs[1].text.starts_with("Row 2: data: word") && segs[1].text.contains("labels: sport"));
    assert!(segs[2].text.contains("Row 3:") && segs[2].text.contains("Row 4:"));
}

#[test]
fn csv_separator_is_detected() {
    for (sep, name) in [(";", "semi"), ("\t", "tab"), ("|", "pipe"), (",", "comma")] {
        let text = format!("name{sep}team{sep}score\nAnn{sep}Red{sep}3\n");
        let segs = ok(&format!("{name}.csv"), text.as_bytes());
        assert!(segs[0].text.contains("name: Ann | team: Red | score: 3"), "{name}: {}", segs[0].text);
    }
    // A comma inside a quoted header does not make a semicolon file a comma file.
    let segs = ok("q.csv", "a;b;c\n1;\"x,y,z\";3\n".as_bytes());
    assert!(segs[0].text.contains("a: 1 | b: x,y,z | c: 3"), "{}", segs[0].text);
}

#[test]
fn long_json_array_items_get_their_own_location_and_title() {
    let body = "word ".repeat(200);
    let json = format!(r#"[{{"title":"A","n":1}},{{"title":"B","n":2}},{{"title":"A speech","contents":"{body}"}},{{"title":"C","n":3}}]"#);
    let segs = ok("t.json", json.as_bytes());
    let got: Vec<(String, Option<String>)> = segs.iter().map(|s| (s.location.to_string(), s.heading.clone())).collect();
    assert_eq!(got, [("rows 1-2".into(), None), ("row 3".into(), Some("A speech".into())), ("row 4".into(), None)], "{got:?}");
    assert!(segs[1].text.contains("[2].contents: word"));
}

#[test]
fn other_encodings_decode_correctly_or_are_refused_never_mojibake() {
    // Real prose in each encoding, long enough for detection to be meaningful.
    let samples: [(&str, &str, &str); 3] = [
        ("shift_jis", "日本語のテキストです。これは検索できるはずの長い文章で、東京と大阪について書かれています。", "東京"),
        ("gbk", "这是一段用于测试的中文文本,内容关于北京和上海的城市介绍,应该可以被正确搜索到。", "北京"),
        ("iso-8859-2", "Zażółć gęślą jaźń. Wszystko, co chcemy zapamiętać, napisano w tym krótkim tekście o Krakowie.", "Krakowie"),
    ];
    for (label, text, needle) in samples {
        let enc = encoding_rs::Encoding::for_label(label.as_bytes()).unwrap();
        let (bytes, _, _) = enc.encode(text);
        match Registry::default().extract("t.txt", &bytes) {
            Outcome::Extracted { segments, .. } => {
                let got = &segments[0].text;
                // CJK detection is reliable; a Latin-script guess may pick a sibling, but must never produce control characters.
                if label != "iso-8859-2" {
                    assert!(got.contains(needle), "{label}: {got}");
                }
                assert!(!got.chars().any(|c| ('\u{80}'..='\u{9f}').contains(&c)), "{label}: {got}");
                assert!(Registry::default().encoding_note("t.txt", &bytes).is_some(), "{label} must be noted as not UTF-8");
            }
            Outcome::Failed { .. } => {}
            o => panic!("{label}: {o:?}"),
        }
    }
    // A charset declared in the file wins over guessing.
    let enc = encoding_rs::SHIFT_JIS;
    let (body, _, _) = enc.encode("日本語の文章です。東京は大きな街です。");
    let mut html = b"<html><head><meta charset=\"shift_jis\"></head><body>".to_vec();
    html.extend_from_slice(&body);
    html.extend_from_slice(b"</body></html>");
    let segs = ok("p.html", &html);
    assert!(segs.iter().any(|s| s.text.contains("東京")), "{segs:?}");
    assert_eq!(Registry::default().encoding_note("p.html", &html).unwrap(), "Shift_JIS (declared)");
    // Binary data with a NUL in every other byte is not UTF-16 text.
    let bin: Vec<u8> = (0..4000u32).flat_map(|i| [(0x80 + (i % 32)) as u8, 0u8]).collect();
    assert!(matches!(Registry::default().extract("b.txt", &bin), Outcome::Failed { .. }));
}

#[test]
fn excel_separator_line_is_not_data() {
    let segs = ok("x.csv", "sep=;\nname;team\nAnn;Red\n".as_bytes());
    assert!(segs[0].text.contains("name: Ann | team: Red") && !segs[0].text.contains("sep="), "{}", segs[0].text);
}
