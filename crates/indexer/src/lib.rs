//! Builds the KnowZIP knowledge layer: discovery, extraction, chunking,
//! cataloging, packaging, and verification.

#![forbid(unsafe_code)]

mod chunker;
mod enrich;
mod estimate;
mod pipeline;
mod selection;

pub use enrich::{extract_mentions, extract_relations, summarize, Mention, Relation, Summary};
mod limits;
pub use limits::{check_requested_limit, default_file_limit, derived_caps, largest_safe_file_limit, memory_factor, memory_needed, parse_size, HARD_FILE_CEILING, max_vectors};
pub use chunker::{chunk_text, MAX_CHUNK_BYTES, paragraph_texts, estimate_tokens, ChunkConfig, RawChunk};
pub use estimate::{
    check_space, estimate, free_space, scan_paths, scan_zip, human_bytes, human_duration, Estimate, EstimateInputs, Range, SourceFile, TooLargeFile, WriteMode,
    DEFAULT_EMBED_PER_SEC,
};
pub use selection::{common_ancestor, plan_selection, PlanError, PlannedFile, SelectionPlan, SkippedFile};
pub use pipeline::{build_from_selection, build_knowzip, index_existing_zip, index_in_place, recover_in_place, BuildOptions, BuildStats, Error, Progress, Stage};
