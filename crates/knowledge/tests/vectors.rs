use knowzip_knowledge::*;

fn unit(v: &[f32]) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.iter().map(|x| x / n).collect()
}

#[test]
fn search_orders_by_cosine_and_roundtrips() {
    let mut s = VectorStore::new(3);
    s.push(10, &unit(&[1.0, 0.0, 0.0])).unwrap();
    s.push(20, &unit(&[0.9, 0.1, 0.0])).unwrap();
    s.push(30, &unit(&[0.0, 1.0, 0.0])).unwrap();
    let hits = s.search(&unit(&[1.0, 0.05, 0.0]), 2).unwrap();
    assert_eq!(hits.iter().map(|h| h.0).collect::<Vec<_>>(), [10, 20]);
    assert!(hits[0].1 >= hits[1].1);
    let back = VectorStore::from_bytes(&s.to_bytes()).unwrap();
    assert_eq!(back, s);
    assert_eq!(back.search(&[1.0, 0.0, 0.0], 99).unwrap().len(), 3);
    assert!(VectorStore::new(3).search(&[1.0, 0.0, 0.0], 5).unwrap().is_empty());
}

#[test]
fn rejects_bad_vectors_and_malformed_files() {
    let mut s = VectorStore::new(2);
    assert!(matches!(s.push(1, &[1.0]), Err(VectorError::Dimensions { .. })));
    assert_eq!(s.push(1, &[f32::NAN, 0.0]), Err(VectorError::NotFinite));
    assert!(matches!(s.search(&[1.0], 1), Err(VectorError::Dimensions { .. })));
    s.push(1, &[0.6, 0.8]).unwrap();
    let good = s.to_bytes();
    assert!(VectorStore::from_bytes(&good).is_ok());
    assert!(VectorStore::from_bytes(&good[..good.len() - 1]).is_err(), "truncated");
    let mut extra = good.clone();
    extra.push(0);
    assert!(VectorStore::from_bytes(&extra).is_err(), "trailing bytes");
    let mut magic = good.clone();
    magic[0] = b'X';
    assert!(VectorStore::from_bytes(&magic).is_err());
    let mut huge = good.clone();
    huge[12..16].copy_from_slice(&u32::MAX.to_le_bytes()); // claims 4 billion vectors
    assert!(VectorStore::from_bytes(&huge).is_err());
    let mut zero_dims = good.clone();
    zero_dims[8..12].copy_from_slice(&0u32.to_le_bytes());
    assert!(VectorStore::from_bytes(&zero_dims).is_err());
    let mut nan = good;
    let n = nan.len();
    nan[n - 4..].copy_from_slice(&f32::NAN.to_le_bytes());
    assert_eq!(VectorStore::from_bytes(&nan), Err(VectorError::NotFinite));
    assert!(VectorStore::from_bytes(b"").is_err());
}
