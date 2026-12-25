//! Builds the KnowZIP knowledge layer: discovery, extraction, chunking,
//! cataloging, packaging, and verification.

#![forbid(unsafe_code)]

mod chunker;
mod enrich;
mod pipeline;

pub use enrich::{extract_mentions, extract_relations, summarize, Mention, Relation, Summary};
pub use chunker::{chunk_text, MAX_CHUNK_BYTES, paragraph_texts, estimate_tokens, ChunkConfig, RawChunk};
pub use pipeline::{build_knowzip, index_existing_zip, BuildOptions, BuildStats, Error, Progress, Stage};
