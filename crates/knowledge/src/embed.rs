use crate::EmbeddingInfo;

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct EmbedError(pub String);

/// Produces embeddings. Implementations apply any model-specific prefixes
/// (e.g. E5's `query: ` / `passage: `) so callers never need to know them.
/// Output vectors must be L2-normalized so dot product equals cosine.
pub trait Embedder: Send + Sync {
    fn info(&self) -> EmbeddingInfo;
    fn embed_passages(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, EmbedError>;
    fn embed_query(&self, text: &str) -> Result<Vec<f32>, EmbedError>;
}

impl EmbeddingInfo {
    /// Vectors are only comparable when produced by the same model build.
    pub fn is_compatible_with(&self, other: &EmbeddingInfo) -> bool {
        self.model == other.model
            && self.revision == other.revision
            && self.dimensions == other.dimensions
            && self.normalized == other.normalized
    }
}
