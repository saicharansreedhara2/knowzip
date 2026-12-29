use knowzip_indexer::{extract_mentions, extract_relations, summarize, Mention};

fn kinds(text: &str) -> Vec<(&'static str, String)> {
    extract_mentions(text).into_iter().map(|m| (m.kind, m.norm)).collect()
}
fn has(text: &str, kind: &str, norm: &str) -> bool {
    kinds(text).iter().any(|(k, n)| *k == kind && n == norm)
}
fn rels(text: &str, heading: Option<&str>) -> Vec<(String, String, String, &'static str)> {
    let m = extract_mentions(text);
    extract_relations(text, heading, &m).into_iter().map(|r| (r.subject.norm, r.predicate, r.object_text, r.basis)).collect()
}

#[test]
fn extracts_names_projects_dates_money_and_quantities() {
    let t = "Project Tern is led by Priya Raman and launches on 14 March 2026 with a budget of 2.4 million dollars.";
    assert!(has(t, "project", "project tern"));
    assert!(has(t, "name", "priya raman"));
    assert!(has(t, "date", "2026-03-14"));
    assert!(has(t, "money", "2400000 usd"));
    let t = "On 9 February 2025 the payment gateway was unavailable for 47 minutes.";
    assert!(has(t, "date", "2025-02-09") && has(t, "quantity", "47 minute"));
    assert!(!kinds(t).iter().any(|(k, n)| *k == "name" && (n == "on" || n == "february")), "{:?}", kinds(t));
}

#[test]
fn date_and_currency_formats_are_normalized() {
    assert!(has("Due 2025-12-31.", "date", "2025-12-31"));
    assert!(has("Signed on March 5, 2024 in Oslo.", "date", "2024-03-05"));
    assert!(has("Launch in March 2026.", "date", "2026-03"));
    assert!(has("Reunión el 14 de marzo de 2026.", "date", "2026-03-14"));
    assert!(has("Le 3 janvier 2025 nous avons signé.", "date", "2025-01-03"));
    assert!(has("It costs $40,000 per year.", "money", "40000 usd"));
    assert!(has("Hotel: €140 per night", "money", "140 eur"));
    assert!(has("Cap of 380000 dollars.", "money", "380000 usd"));
    assert!(has("910 thousand dollars is set aside.", "money", "910000 usd"));
    assert!(has("0,30 euros por kilómetro", "money", "0.3 eur"));
    assert!(has("A discount of 15 percent, or 15%.", "percent", "15%"));
    assert!(has("It weighs 1.4 kg.", "quantity", "1.4 kg"));
    assert!(has("Tienen 22 días de vacaciones.", "quantity", "22 día"));
    assert!(has("Write to ada@example.org.", "email", "ada@example.org"));
    assert!(has("See https://example.com/a/b, then stop.", "url", "https://example.com/a/b"));
}

#[test]
fn grammar_words_and_labels_are_not_entities() {
    let t = "However, the budget was approved. The quokka lives on Rottnest Island. Q2 revenue rose. Row 3 is below. In March we met.";
    let names: Vec<String> = kinds(t).into_iter().filter(|(k, _)| *k == "name").map(|(_, n)| n).collect();
    assert_eq!(names, ["rottnest island"], "{names:?}");
    assert!(!has("Quokkas are small.", "name", "quokkas"));
    assert!(has("We visited Rottnest yesterday.", "name", "rottnest"));
    assert!(has("Attendees: Priya, Jonas, Amara.", "name", "jonas"));
    assert!(has("Row 1: company: Harbor Analytics | city: Lisbon", "organization", "harbor analytics"));
    assert!(has("Row 1: company: Harbor Analytics | city: Lisbon", "name", "lisbon"));
    assert!(has("We shipped The Aurora X1 yesterday.", "name", "aurora x1"));
}

#[test]
fn mentions_have_exact_offsets_and_never_overlap() {
    let t = "Priya Raman will present on 14 March 2026 at 15:30.";
    let ms: Vec<Mention> = extract_mentions(t);
    for m in &ms {
        assert_eq!(&t[m.start..m.end], m.value, "{m:?}");
    }
    assert!(ms.windows(2).all(|w| w[0].end <= w[1].start));
    let t = "Zoë Müller wohnt in Zürich. Sie verdient 5000 euros.";
    for m in extract_mentions(t) {
        assert_eq!(&t[m.start..m.end], m.value);
    }
    assert!(extract_mentions("").is_empty() && extract_mentions("   \n").is_empty());
}

#[test]
fn sentence_patterns_become_relations() {
    let r = rels("Project Tern is led by Priya Raman.", None);
    assert!(r.contains(&("project tern".into(), "led by".into(), "Priya Raman".into(), "pattern")), "{r:?}");
    let r = rels("Priya Raman leads Project Osprey.", None);
    assert!(r.contains(&("project osprey".into(), "led by".into(), "Priya Raman".into(), "pattern")), "{r:?}");
    assert!(rels("Bramble Media is based in Cork.", None).iter().any(|r| r.1 == "located in" && r.2 == "Cork"));
    assert!(rels("Jonas Berg reports to Amara Okafor.", None).iter().any(|r| r.1 == "reports to" && r.2 == "Amara Okafor"));
    assert!(rels("Marta Kowalski owns the certificate automation fix.", None).iter().any(|r| r.0 == "marta kowalski" && r.1 == "owns" && r.2.contains("certificate")));
    let r = rels("Project Plover is led by Diego Alvarez and planned for 6 July 2028 with a budget of 6.6 million dollars.", None);
    assert!(r.iter().any(|x| x.1 == "launch date" && x.2.contains("6 July 2028")), "{r:?}");
    assert!(r.iter().any(|x| x.1 == "budget" && x.0 == "project plover"), "{r:?}");
    assert!(rels("The weather was nice today and everyone went home.", None).is_empty());
}

#[test]
fn table_rows_and_key_value_lines_become_relations() {
    let row = "Row 3: company: Bramble Logistics | city: Cork | contract_value: 20000 | renewal_month: August\n";
    let r = rels(row, None);
    assert!(r.contains(&("bramble logistics".into(), "city".into(), "Cork".into(), "table")), "{r:?}");
    assert!(r.contains(&("bramble logistics".into(), "contract value".into(), "20000".into(), "table")));
    assert!(r.contains(&("bramble logistics".into(), "renewal month".into(), "August".into(), "table")));
    let slide = "Project Tern\n\nOwner: Priya Raman\nLaunch date: 14 March 2026\nBudget: 2.4 million dollars";
    let r = rels(slide, Some("Project Tern"));
    assert!(r.contains(&("project tern".into(), "owner".into(), "Priya Raman".into(), "keyvalue")), "{r:?}");
    assert!(r.contains(&("project tern".into(), "launch date".into(), "14 March 2026".into(), "keyvalue")));
    assert!(r.contains(&("project tern".into(), "budget".into(), "2.4 million dollars".into(), "keyvalue")));
    assert!(rels("Note: remember to bring a laptop.", None).is_empty());
    assert!(rels("Note: remember to bring a laptop.", Some("a lowercase heading")).is_empty());
}

#[test]
fn relations_carry_their_evidence_sentence() {
    let t = "Intro text here.\nProject Tern is led by Priya Raman.\nMore text.";
    let m = extract_mentions(t);
    let r = extract_relations(t, None, &m);
    assert_eq!(r[0].evidence, "Project Tern is led by Priya Raman.");
    assert!(r[0].object.as_ref().is_some_and(|o| o.value == "Priya Raman"));
}

#[test]
fn summaries_are_extractive_bounded_and_structural_for_tables() {
    let doc = "Quokkas are small marsupials found on Rottnest Island. They are famous for their smile. The island hosts about 10000 quokkas. \
Visitors may not feed them. The ferry runs daily. Researchers count the population every year using traps. Another sentence about nothing in particular here.";
    let s = summarize("wild/quokka.md", "markdown", &[(Some("Quokkas".into()), doc.into())]);
    assert_eq!(s.title.as_deref(), Some("Quokkas"));
    assert!(s.summary.len() <= 500 && s.summary.split(". ").count() <= 4, "{}", s.summary);
    assert!(s.summary.contains("marsupials"), "lead sentence should be chosen: {}", s.summary);
    assert!(doc.contains(s.summary.split(". ").next().unwrap().trim_end_matches('.')), "summary text is copied from the document, never invented");
    assert_eq!(s.words, doc.split_whitespace().count());

    let csv = "Row 1: company: A | city: Oslo\nRow 2: company: B | city: Bergen\n";
    let t = summarize("c.csv", "csv", &[(None, csv.into())]);
    assert_eq!(t.summary, "Table with 2 data row(s). Columns: company, city.");
    let j = summarize("a.json", "json", &[(Some("user".into()), "user.name: Ada".into()), (Some("n".into()), "n: 3".into())]);
    assert!(j.summary.contains("2 top-level group(s)") && j.summary.contains("user"));
    let e = summarize("empty.txt", "text", &[]);
    assert_eq!((e.words, e.summary.as_str()), (0, ""));
    let short = summarize("s.txt", "text", &[(None, "just a few words".into())]);
    assert_eq!(short.summary, "just a few words");
    assert_eq!(short.title.as_deref(), Some("just a few words"));
}

#[test]
fn script_dialogue_words_are_not_names() {
    let text = "JERRY: Well, I'm not sure. It's Kramer who knows Bob Sacamano.\nGEORGE: Yeah, don't ask. Hey, Elaine! Okay, let's go to Monk's.";
    let names: Vec<String> = extract_mentions(text).into_iter().filter(|m| m.kind == "name").map(|m| m.value).collect();
    for noise in ["Well", "I'm", "It's", "Yeah", "Hey", "Okay"] {
        assert!(!names.iter().any(|n| n == noise), "{noise} must not be a name: {names:?}");
    }
    for real in ["Kramer", "Bob Sacamano", "Elaine", "Monk"] {
        assert!(names.iter().any(|n| n == real), "{real} should be a name: {names:?}");
    }
}

#[test]
fn real_names_that_are_also_filler_words_survive_away_from_the_start_of_a_line() {
    let names = |t: &str| -> Vec<String> { extract_mentions(t).into_iter().filter(|m| m.kind == "name").map(|m| m.value).collect() };
    let n = names("We must pray to God every day, Gandhi said.");
    assert!(n.contains(&"God".to_string()) && n.contains(&"Gandhi".to_string()), "{n:?}");
    let n = names("He travelled from Paris to Nice and then Lyon. Later, Paris, Nice, Lyon were visited.");
    assert!(n.contains(&"Nice".to_string()), "{n:?}");
    // ...but they are still dropped when they open a spoken line or a sentence
    let n = names("GEORGE: Nice. Kramer smiled.\nJERRY: God, what a day, said Elaine.");
    assert!(!n.contains(&"Nice".to_string()) && !n.contains(&"God".to_string()), "{n:?}");
    // a day's possessive is not a name
    let n = names("On Monday's call we met Priya Raman.");
    assert!(!n.iter().any(|x| x.starts_with("Monday")) && n.contains(&"Priya Raman".to_string()), "{n:?}");
    // interjections are dropped anywhere
    assert!(!names("She said Yeah and Hmm to Kramer.").iter().any(|x| x == "Yeah" || x == "Hmm"));
}

#[test]
fn titles_stay_with_the_name_they_belong_to() {
    let n: Vec<String> = extract_mentions("Mr Hope arrived. Then Mrs spoke. Dr Patel left.").into_iter().filter(|m| m.kind == "name").map(|m| m.value).collect();
    assert!(n.contains(&"Mr Hope".to_string()) && n.contains(&"Dr Patel".to_string()), "{n:?}");
    assert!(!n.contains(&"Mrs".to_string()), "{n:?}");
}

#[test]
fn a_summary_does_not_pick_a_line_that_just_repeats_a_frequent_name() {
    let text = "JERRY: Oh, Jerry Jerry Jerry Jerry, listen, if, if you are feeling uncomfortable about this at all, at all. \
        The committee approved the new zoning plan for the harbour district after a long debate about parking and noise. \
        Residents will be able to comment on the final proposal until the end of March. \
        NEWMAN: Jerry, Jerry, Jerry, Jerry, Jerry, Jerry, Jerry, Jerry, Jerry, Jerry.";
    let s = summarize("a.txt", "text", &[(None, text.to_string())]);
    assert!(!s.summary.contains("Jerry, Jerry, Jerry"), "{}", s.summary);
    assert!(s.summary.contains("zoning plan") || s.summary.contains("Residents"), "{}", s.summary);
}
