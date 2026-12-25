use knowzip_knowledge::*;

fn sample() -> Manifest {
    Manifest {
        format_version: 1, min_reader_version: 1, archive_id: "abc".into(), created_unix: 1,
        generator: "t".into(), file_count: 1, total_size: 1, document_count: 1, chunk_count: 1,
        embedding: None, index_version: 1, features: vec![], content_hashes: [("a".to_string(), "0".repeat(64))].into(),
        unsupported: vec![], entity_count: 0, relation_count: 0,
    }
}

#[test]
fn roundtrip_and_forward_compat() {
    let m = sample();
    assert_eq!(Manifest::from_slice(&m.to_vec()).unwrap(), m);
    // unknown fields from a newer writer are ignored
    let mut v: serde_json::Value = serde_json::from_slice(&m.to_vec()).unwrap();
    v["future_field"] = serde_json::json!({"x": 1});
    assert_eq!(Manifest::from_slice(&serde_json::to_vec(&v).unwrap()).unwrap(), m);
}

#[test]
fn rejects_too_new_and_invalid() {
    let mut m = sample();
    m.min_reader_version = 2;
    m.format_version = 2;
    assert!(matches!(m.validate(), Err(ManifestError::TooNew { .. })));
    let mut m = sample();
    m.content_hashes.insert("b".into(), "zz".into());
    m.file_count = 2;
    assert!(matches!(m.validate(), Err(ManifestError::Invalid(_))));
    assert!(matches!(Manifest::from_slice(b"{"), Err(ManifestError::Parse(_))));
    let mut m = sample();
    m.archive_id.clear();
    assert!(m.validate().is_err());
}
