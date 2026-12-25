//! Builds the KnowZIP knowledge layer: discovery, extraction, chunking,
//! cataloging, packaging, and verification.

mod chunker;
mod pipeline;

pub use chunker::{chunk_text, paragraph_texts, estimate_tokens, ChunkConfig, RawChunk};
pub use pipeline::{build_knowzip, index_existing_zip, BuildOptions, BuildStats, Error, Progress, Stage};
