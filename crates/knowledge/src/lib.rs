//! KnowZIP knowledge-layer data model: manifest, chunks, provenance, and the
//! SQLite catalog stored in `.knowzip/catalog.sqlite`.

#![forbid(unsafe_code)]

mod catalog;
mod chunk;
mod embed;
mod generate;
mod manifest;
mod vectors;

pub use catalog::{row_to_chunk, Catalog, CatalogError, FileRecord, FileSummary};
pub use chunk::{Chunk, Location};
pub use embed::{EmbedError, Embedder};
pub use generate::{GenerateError, GenerateRequest, Generator};
pub use vectors::{VectorError, VectorStore, VECTORS_PATH};
pub use manifest::{
    EmbeddingInfo, Integrity, Manifest, ManifestError, UnsupportedFile, FORMAT_VERSION,
    INDEX_VERSION, INTEGRITY_PATH, MANIFEST_PATH, CATALOG_PATH, MAX_MANIFEST_BYTES, MAX_VECTOR_BYTES,
};

/// Lowercase hex SHA-256 of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(data))
}
