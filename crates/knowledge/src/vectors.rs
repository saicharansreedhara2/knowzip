//! `.knowzip/vectors/embeddings.bin`: exact (brute-force) vector store.
//!
//! Ids: a positive id is a whole-chunk vector; a negative id `-n` is a
//! paragraph vector belonging to chunk `n` (max-similarity retrieval).
//!
//! Layout (little-endian): magic `KZVEC001` | dims u32 | count u32 |
//! ids i64 x count | vectors f32 x (count * dims). Exact search is fast
//! enough for tens of thousands of chunks; an ANN index (`ann.index`) is
//! only worth adding if benchmarks show it is needed.

pub const VECTORS_PATH: &str = ".knowzip/vectors/embeddings.bin";
const MAGIC: &[u8; 8] = b"KZVEC001";
const MAX_DIMS: usize = 4096;

/// Chunk id and similarity, best first.
pub type Ranking = Vec<(i64, f32)>;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum VectorError {
    #[error("vector store is malformed: {0}")]
    Malformed(String),
    #[error("expected {expected} dimensions, got {got}")]
    Dimensions { expected: usize, got: usize },
    #[error("vector contains NaN or infinity")]
    NotFinite,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VectorStore {
    dims: usize,
    ids: Vec<i64>,
    data: Vec<f32>,
}

impl VectorStore {
    pub fn new(dims: usize) -> Self {
        Self { dims, ids: Vec::new(), data: Vec::new() }
    }

    pub fn dims(&self) -> usize {
        self.dims
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn push(&mut self, id: i64, v: &[f32]) -> Result<(), VectorError> {
        if v.len() != self.dims {
            return Err(VectorError::Dimensions { expected: self.dims, got: v.len() });
        }
        if v.iter().any(|x| !x.is_finite()) {
            return Err(VectorError::NotFinite);
        }
        self.ids.push(id);
        self.data.extend_from_slice(v);
        Ok(())
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(16 + self.ids.len() * 8 + self.data.len() * 4);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(self.dims as u32).to_le_bytes());
        out.extend_from_slice(&(self.ids.len() as u32).to_le_bytes());
        for id in &self.ids {
            out.extend_from_slice(&id.to_le_bytes());
        }
        for x in &self.data {
            out.extend_from_slice(&x.to_le_bytes());
        }
        out
    }

    /// Parse untrusted bytes: exact size is required, values must be finite.
    #[allow(clippy::chunks_exact_to_as_chunks)]
    pub fn from_bytes(b: &[u8]) -> Result<Self, VectorError> {
        let bad = |m: &str| VectorError::Malformed(m.to_string());
        if b.len() < 16 || &b[..8] != MAGIC {
            return Err(bad("bad magic or truncated header"));
        }
        let dims = u32::from_le_bytes(b[8..12].try_into().unwrap()) as usize;
        let count = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
        if dims == 0 || dims > MAX_DIMS {
            return Err(bad("unreasonable dimensions"));
        }
        let ids_len = count.checked_mul(8).ok_or_else(|| bad("count overflow"))?;
        let data_len = count
            .checked_mul(dims)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| bad("size overflow"))?;
        if b.len() != 16 + ids_len + data_len {
            return Err(bad("length does not match header"));
        }
        let ids = b[16..16 + ids_len]
            .chunks_exact(8)
            .map(|c| i64::from_le_bytes(c.try_into().unwrap()))
            .collect();
        let data: Vec<f32> = b[16 + ids_len..]
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
            .collect();
        if data.iter().any(|x| !x.is_finite()) {
            return Err(VectorError::NotFinite);
        }
        Ok(Self { dims, ids, data })
    }

    /// Best chunk-level and best paragraph-level matches as two separate
    /// rankings of chunk ids (paragraph vectors are folded onto their parent
    /// chunk by max similarity).
    pub fn search_split(&self, query: &[f32], k: usize) -> Result<(Ranking, Ranking), VectorError> {
        if query.len() != self.dims {
            return Err(VectorError::Dimensions { expected: self.dims, got: query.len() });
        }
        let (mut whole, mut para): (std::collections::HashMap<i64, f32>, std::collections::HashMap<i64, f32>) = Default::default();
        for (&id, v) in self.ids.iter().zip(self.data.chunks_exact(self.dims)) {
            let s: f32 = v.iter().zip(query).map(|(a, b)| a * b).sum();
            let (map, key) = if id < 0 { (&mut para, id.saturating_neg()) } else { (&mut whole, id) };
            map.entry(key).and_modify(|b| *b = b.max(s)).or_insert(s);
        }
        let top = |m: std::collections::HashMap<i64, f32>| {
            let mut v: Vec<(i64, f32)> = m.into_iter().collect();
            v.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            v.truncate(k);
            v
        };
        Ok((top(whole), top(para)))
    }

    /// Top-`k` distinct ids by their best-scoring vector (an id may own
    /// several vectors), dot product / cosine for normalized vectors, best first.
    pub fn search(&self, query: &[f32], k: usize) -> Result<Vec<(i64, f32)>, VectorError> {
        if query.len() != self.dims {
            return Err(VectorError::Dimensions { expected: self.dims, got: query.len() });
        }
        let mut best: std::collections::HashMap<i64, f32> = std::collections::HashMap::new();
        for (&id, v) in self.ids.iter().zip(self.data.chunks_exact(self.dims)) {
            let s: f32 = v.iter().zip(query).map(|(a, b)| a * b).sum();
            best.entry(id.saturating_abs()).and_modify(|b| *b = b.max(s)).or_insert(s);
        }
        let mut scored: Vec<(i64, f32)> = best.into_iter().collect();
        let k = k.min(scored.len());
        if k == 0 {
            return Ok(vec![]);
        }
        scored.select_nth_unstable_by(k - 1, |a, b| b.1.total_cmp(&a.1));
        scored.truncate(k);
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        Ok(scored)
    }
}
