use knowzip_extractor::{Outcome, Registry};
use knowzip_knowledge::Location;

fn segs(path: &str, data: &str) -> Vec<knowzip_extractor::Segment> {
    match Registry::default().extract(path, data.as_bytes()) {
        Outcome::Extracted { segments, .. } => segments,
        o => panic!("{o:?}"),
    }
}

#[test]
fn markdown_sections_with_heading_paths_and_fences() {
    let md = "intro\n\n# Guide\nhello\n## Install\nrun it\n```\n# not a heading\n```\n# Next\nbye\n";
    let s = segs("a.md", md);
    let paths: Vec<_> = s.iter().map(|x| x.heading.clone()).collect();
    assert_eq!(paths, [None, Some("Guide".into()), Some("Guide > Install".into()), Some("Next".into())]);
    assert!(s[2].text.contains("# not a heading"));
    assert_eq!(s[2].location, Location::Section { path: "Guide > Install".into() });
}

#[test]
fn csv_rows_carry_headers_and_ranges() {
    let mut data = String::from("name,age\n");
    for i in 1..=30 {
        data.push_str(&format!("p{i},{i}\n"));
    }
    let s = segs("t.csv", &data);
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].location, Location::Rows { start: 1, end: 25 });
    assert_eq!(s[1].location, Location::Rows { start: 26, end: 30 });
    assert!(s[0].text.starts_with("Row 1: name: p1 | age: 1"));
}

#[test]
fn json_flattens_key_paths() {
    let s = segs("a.json", r#"{"user":{"name":"Ada","tags":["x","y"]},"n":3}"#);
    assert_eq!(s.len(), 2);
    let user = s.iter().find(|x| x.heading.as_deref() == Some("user")).unwrap();
    assert!(user.text.contains("user.name: Ada") && user.text.contains("user.tags[1]: y"));
}

#[test]
fn unsupported_and_binary_are_reported_not_dropped() {
    let r = Registry::default();
    assert!(matches!(r.extract("a.xyz", b"x"), Outcome::Unsupported(_)));
    assert!(matches!(r.extract("noext", b"x"), Outcome::Unsupported(_)));
    assert!(matches!(r.extract("a.txt", &[0, 1, 2]), Outcome::Failed { .. }));
    assert!(matches!(r.extract("a.json", b"{bad"), Outcome::Failed { .. }));
}
