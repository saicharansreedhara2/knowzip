use std::{fs, sync::atomic::AtomicBool};

use knowzip_archive::Limits;
use knowzip_extractor::Registry;
use knowzip_indexer::{build_knowzip, BuildOptions};
use knowzip_knowledge::{Catalog, Manifest, MANIFEST_PATH};
use knowzip_retrieval::{competing_facts, entities_in_query, entity_search, route, summaries_for_query, QueryKind};
use tempfile::tempdir;

fn archive(dir: &std::path::Path) -> std::path::PathBuf {
    let s = dir.join("src");
    fs::create_dir_all(&s).unwrap();
    fs::write(s.join("roadmap.md"), "# Project Tern\nOwner: Priya Raman\nLaunch date: 14 March 2026\nBudget: 2.4 million dollars\n\n# Project Osprey\nOwner: Jonas Berg\nLaunch date: 2 June 2026\nBudget: 910 thousand dollars\n").unwrap();
    fs::write(s.join("customers.csv"), "company,city,contract_value,renewal_month\nBramble Logistics,Cork,20000,August\nQuill Foods,Lisbon,31000,March\n").unwrap();
    fs::write(s.join("incident-report.txt"), "Incident report. On 9 February 2025 the payment gateway was unavailable for 47 minutes. The root cause was an expired TLS certificate. Marta Kowalski owns the certificate automation fix. The fix is due by 28 February 2025.\n").unwrap();
    let out = dir.join("k.zip");
    build_knowzip(&s, &out, &BuildOptions::default(), &Registry::default(), None, &AtomicBool::new(false), &mut |_| {}).unwrap();
    out
}

#[test]
fn archive_carries_summaries_entities_and_relations() {
    let d = tempdir().unwrap();
    let a = archive(d.path());
    let l = Limits::default();
    let cat = Catalog::open_from_archive(&a, &l).unwrap();
    let m = Manifest::from_slice(&knowzip_archive::read_entry(&a, MANIFEST_PATH, &l).unwrap()).unwrap();
    assert!(m.features.iter().any(|f| f == "entities") && m.features.iter().any(|f| f == "summaries"));
    assert_eq!((m.entity_count, m.relation_count), (cat.entity_count().unwrap(), cat.relation_count().unwrap()));
    assert!(m.entity_count > 8 && m.relation_count > 8, "{m:?}");

    let sums = cat.summaries().unwrap();
    assert_eq!(sums.len(), 3, "one summary per indexed file");
    let csv = cat.summary_for_path("customers.csv").unwrap().unwrap();
    assert_eq!(csv.summary, "Table with 2 data row(s). Columns: company, city, contract_value, renewal_month.");
    let road = cat.summary_for_path("roadmap.md").unwrap().unwrap();
    assert_eq!(road.outline, ["Project Tern", "Project Osprey"]);
    assert!(cat.summary_for_path("nope").unwrap().is_none());
}

#[test]
fn entity_search_answers_attribute_questions_with_the_stating_chunk() {
    let d = tempdir().unwrap();
    let cat = Catalog::open_from_archive(&archive(d.path()), &Limits::default()).unwrap();
    let top = |q: &str| entity_search(&cat, q, 5).unwrap();

    let h = top("Who is in charge of Project Tern?");
    assert!(!h.is_empty());
    assert_eq!(h[0].chunk.path, "roadmap.md");
    assert!(h[0].snippet.contains("Owner: Priya Raman"), "{:?}", h[0].snippet);
    assert!(h[0].chunk.text.contains("Priya Raman"));

    assert!(top("When does Project Osprey launch?")[0].snippet.contains("2 June 2026"));
    assert!(top("How much is the budget for Project Tern?")[0].snippet.contains("2.4 million"));
    assert!(top("In which city is Bramble Logistics based?")[0].snippet.contains("city: Cork"));
    assert!(top("What is the contract with Quill Foods worth?")[0].snippet.contains("contract_value: 31000"));
    assert!(top("When must the Quill Foods agreement be renewed?")[0].snippet.contains("renewal_month: March"));
    assert!(top("What does Marta Kowalski own?").iter().any(|h| h.chunk.path == "incident-report.txt" && h.snippet.contains("certificate automation fix")));
    // reverse direction: from the person to the thing they own
    assert!(top("Which project does Jonas Berg own?").iter().any(|h| h.snippet.contains("Jonas Berg")));

    // strict: a known entity with an unrelated question returns nothing, as does an unknown entity
    assert!(top("What color is Project Tern?").is_empty());
    assert!(top("Who is in charge of Project Nonexistent?").is_empty());
    assert!(top("how are you today").is_empty());
    assert!(top("").is_empty());
}

#[test]
fn entities_are_found_longest_first_without_overlap() {
    let d = tempdir().unwrap();
    let cat = Catalog::open_from_archive(&archive(d.path()), &Limits::default()).unwrap();
    let e = entities_in_query(&cat, "Compare Project Tern with Project Osprey and Quill Foods").unwrap();
    let norms: Vec<&str> = e.iter().map(|x| x.norm.as_str()).collect();
    assert!(norms.contains(&"project tern") && norms.contains(&"project osprey") && norms.contains(&"quill foods"), "{norms:?}");
    assert!(!norms.contains(&"tern") && !norms.contains(&"osprey"), "shorter overlapping phrases are not reported: {norms:?}");
}

#[test]
fn summary_questions_find_the_named_file() {
    let d = tempdir().unwrap();
    let cat = Catalog::open_from_archive(&archive(d.path()), &Limits::default()).unwrap();
    assert_eq!(route("Summarize the incident report").kind, QueryKind::Summary);
    let s = summaries_for_query(&cat, "Summarize the incident report", 2).unwrap();
    assert_eq!(s[0].path, "incident-report.txt");
    assert!(s[0].summary.contains("payment gateway"));
    assert!(summaries_for_query(&cat, "Summarize the customers table", 1).unwrap()[0].path == "customers.csv");
    assert!(summaries_for_query(&cat, "Summarize the cafeteria menu", 2).unwrap().is_empty());
}

#[test]
fn older_index_versions_are_refused_clearly() {
    let d = tempdir().unwrap();
    let p = d.path().join("old.sqlite");
    {
        let c = Catalog::create(&p).unwrap();
        c.connection().execute("UPDATE meta SET value='1' WHERE key='index_version'", []).unwrap();
    }
    match Catalog::open(&p) {
        Err(e) => assert!(e.to_string().contains("index version 1"), "{e}"),
        Ok(_) => panic!("version 1 catalogs lack summaries and entities and must be rebuilt"),
    }
}

#[test]
fn competing_facts_are_found_across_the_whole_archive() {
    let d = tempdir().unwrap();
    let s = d.path().join("src");
    fs::create_dir_all(&s).unwrap();
    fs::write(s.join("roadmap.md"), "# Project Tern\nOwner: Priya Raman\n\n# Project Osprey\nOwner: Jonas Berg\n").unwrap();
    fs::write(s.join("a.md"), "Project Tern is led by Omar Haddad.\n").unwrap();
    fs::write(s.join("b.md"), "Project Tern is led by Omar Haddad.\nProject Osprey is led by Jonas Berg.\n").unwrap();
    let out = d.path().join("c.zip");
    build_knowzip(&s, &out, &BuildOptions::default(), &Registry::default(), None, &AtomicBool::new(false), &mut |_| {}).unwrap();
    let cat = Catalog::open_from_archive(&out, &Limits::default()).unwrap();

    let c = competing_facts(&cat, "Who is in charge of Project Tern?").unwrap();
    assert_eq!(c.len(), 1, "{c:?}");
    let values: Vec<&str> = c[0].values.iter().map(|(v, _)| v.as_str()).collect();
    assert!(values.contains(&"Priya Raman") && values.contains(&"Omar Haddad"), "{values:?}");
    let omar = c[0].values.iter().find(|(v, _)| v == "Omar Haddad").unwrap();
    assert_eq!(omar.1.len(), 2, "identical statements in two files are one value with two sources: {:?}", omar.1);
    assert!(c[0].describe().contains("different answers"));
    // consistent statements (same value in several places) are not a conflict
    assert!(competing_facts(&cat, "Who is in charge of Project Osprey?").unwrap().is_empty());
    // a relation the question does not ask about is not reported
    assert!(competing_facts(&cat, "When does Project Tern launch?").unwrap().is_empty());
    assert!(competing_facts(&cat, "nothing relevant here").unwrap().is_empty());
}
