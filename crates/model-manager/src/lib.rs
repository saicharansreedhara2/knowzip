//! Model management: verified catalogue, hardware-aware recommendations,
//! a shared on-disk store, and consent-gated resumable downloads.

#![forbid(unsafe_code)]

mod catalog;
mod download;
mod embedding;
mod recommend;
mod store;

pub use catalog::{Arch, Catalog, CatalogError, Kind, ModelEntry, ModelFile, Source, Tier};
pub use embedding::{catalog_entry_for_revision, embedding_for_revision, preferred_embedding, RECOMMENDED_EMBEDDING};
pub use download::{download, ApprovedPlan, DownloadError, DownloadPlan, Progress};
pub use recommend::{assess, budget, kv_cache_bytes, memory_required, recommend, verdict, verdict_with, Assessment, Budget, Placement, Recommendation, Verdict};
pub use store::{default_root, sha256_file, CustomModel, InstalledRecord, ModelStore, Status, StoreError};
