//! Plain data sent to the UI. Everything here comes from untrusted archives
//! or local state; the UI must only ever insert it as text, never as HTML.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct EntryDto {
    pub path: String,
    pub size: u64,
    pub compressed: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnsupportedDto {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SemanticDto {
    /// The archive contains embeddings.
    pub in_archive: bool,
    pub model: Option<String>,
    /// Embeddings can be used right now (the same model is installed).
    pub available: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct KnowledgeDto {
    /// "none" | "ready" | "incompatible" | "damaged"
    pub status: String,
    pub problems: Vec<String>,
    pub documents: usize,
    pub chunks: usize,
    pub entities: usize,
    pub relations: usize,
    pub semantic: SemanticDto,
    pub unsupported: Vec<UnsupportedDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArchiveDto {
    pub path: String,
    pub name: String,
    pub size_bytes: u64,
    pub file_count: usize,
    pub uncompressed_bytes: u64,
    pub entries: Vec<EntryDto>,
    pub knowledge: KnowledgeDto,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreviewDto {
    pub path: String,
    pub size: u64,
    /// "text" or "binary"
    pub kind: String,
    pub text: String,
    pub truncated: bool,
    /// Stored extractive summary of the file (from the search index), if any.
    pub summary: Option<String>,
    pub outline: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HitDto {
    pub path: String,
    pub location: String,
    pub heading: Option<String>,
    pub snippet: String,
    pub score: f64,
    pub found_by: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CitationDto {
    pub n: usize,
    pub path: Option<String>,
    pub location: Option<String>,
    /// "verified" | "unsupported" | "unknown"
    pub support: String,
    /// Added by verification because the model's own citation was missing or wrong.
    pub matched_by_verification: bool,
    pub passage: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceDto {
    pub n: usize,
    pub path: String,
    pub location: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct EvidenceDto {
    /// "strong" | "moderate" | "weak" | "insufficient"
    pub level: String,
    pub label: String,
    pub reasons: Vec<String>,
    pub relevance: f64,
    pub coverage: f64,
    pub citation_validity: f64,
    pub conflicts: Vec<String>,
    pub ambiguous: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AnswerDto {
    pub question: String,
    pub text: String,
    pub abstained: bool,
    pub used_model: bool,
    pub model: Option<String>,
    pub query_type: String,
    pub evidence: EvidenceDto,
    pub citations: Vec<CitationDto>,
    pub sources: Vec<SourceDto>,
    pub retrieve_ms: f64,
    pub first_token_ms: Option<f64>,
    pub generate_ms: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProgressDto {
    pub stage: String,
    pub done: usize,
    pub total: usize,
    pub current: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelRowDto {
    /// The embedding model used for new indexes (always false for answer models).
    pub preferred: bool,
    pub id: String,
    pub kind: String,
    pub name: String,
    pub publisher: String,
    pub license: String,
    pub quantization: String,
    pub tier: String,
    pub runtime: String,
    pub notes: String,
    pub download_bytes: u64,
    /// "not_installed" | "partial" | "present" | "installed" | "corrupt" | "imported"
    pub status: String,
    pub status_detail: Option<String>,
    pub active: bool,
    pub recommended: bool,
    /// "comfortable" | "fits" | "tight" | "too_large" (generation models only)
    pub fit: Option<String>,
    pub memory_bytes: Option<u64>,
    pub fit_notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HardwareDto {
    pub summary: String,
    pub os: String,
    pub arch: String,
    pub cpu: String,
    pub cores: usize,
    pub ram_bytes: u64,
    pub free_ram_bytes: u64,
    pub free_disk_bytes: u64,
    pub accelerators: Vec<String>,
    pub model_budget_bytes: u64,
    pub budget_explanation: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelsDto {
    pub folder: String,
    pub hardware: HardwareDto,
    pub recommended: Option<String>,
    pub models: Vec<ModelRowDto>,
    /// Whether this build can run GGUF models itself.
    pub native_backend: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanItemDto {
    pub id: String,
    pub name: String,
    pub bytes: u64,
    pub license: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanDto {
    pub items: Vec<PlanItemDto>,
    pub bytes_to_download: u64,
    pub free_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DownloadProgressDto {
    pub model: String,
    pub file: String,
    pub overall_done: u64,
    pub overall_total: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CacheDto {
    pub partial_download_bytes: u64,
    pub partial_files: usize,
    pub recent_archives: usize,
}

/// Pre-build estimate, already formatted for display.
#[derive(Debug, Clone, Serialize)]
pub struct EstimateDto {
    pub files: usize,
    pub searchable_files: usize,
    pub source_text: String,
    pub index_text: String,
    pub output_text: String,
    pub time_text: String,
    pub time_keyword_text: String,
    pub required_text: String,
    pub free_text: Option<String>,
    pub enough_space: bool,
    pub in_place: bool,
    pub notes: Vec<String>,
}

/// What is in memory and how the computer is powered.
#[derive(Debug, Clone, Serialize)]
pub struct ResourcesDto {
    pub embedding_loaded: bool,
    pub generation_loaded: bool,
    pub power_source: String,
    pub battery_percent: Option<u8>,
    pub low_power_mode: bool,
}

/// What the "largest file to make searchable" setting may be on this computer.
#[derive(Debug, Clone, Serialize)]
pub struct FileLimitDto {
    /// The limit used when the setting is on Automatic, in MB.
    pub automatic_mb: u64,
    /// The most this computer can safely be given, in MB.
    pub safe_max_mb: u64,
    pub total_ram_text: String,
    /// Values offered in the list, in MB (all within the safe maximum).
    pub choices_mb: Vec<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlannedFileDto {
    pub path: String,
    pub size: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TopLevelDto {
    /// A file name, or a folder name ending in `/`.
    pub name: String,
    pub files: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct RenamedDto {
    pub from: String,
    pub to: String,
}

/// The exact layout a new ZIP will have, shown for confirmation before building.
#[derive(Debug, Clone, Serialize)]
pub struct SelectionPlanDto {
    pub total_files: usize,
    pub total_size: String,
    pub top_level: Vec<TopLevelDto>,
    pub files: Vec<PlannedFileDto>,
    pub files_hidden: usize,
    pub skipped: Vec<UnsupportedDto>,
    pub skipped_total: usize,
    pub renamed: Vec<RenamedDto>,
    pub duplicates_ignored: usize,
}

/// State of the optional Finder right-click item.
#[derive(Debug, Clone, Serialize)]
pub struct FinderActionDto {
    /// Only macOS has Finder Quick Actions.
    pub supported: bool,
    pub installed: bool,
    pub menu_title: String,
}

/// State of the optional `knowzip` command.
#[derive(Debug, Clone, Serialize)]
pub struct CliToolDto {
    pub supported: bool,
    pub installed: bool,
    /// The link exists but points somewhere other than this copy of the app.
    pub stale: bool,
    pub link: Option<String>,
    /// A line to add to the shell start-up file when the link is not in a folder searched by default.
    pub path_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AccelOptionDto {
    pub id: String,
    pub label: String,
    /// This build contains the code for it.
    pub built_in: bool,
    /// This computer appears to have the hardware.
    pub detected: bool,
    pub selected: bool,
    /// The loaded embedding model is running on it right now.
    pub in_use: bool,
    pub note: String,
}

/// Which hardware can run the models.
#[derive(Debug, Clone, Serialize)]
pub struct AccelerationDto {
    pub embedding: Vec<AccelOptionDto>,
    /// GPU backends compiled into this build for answers.
    pub generation_built: Vec<String>,
    /// GPU backends this computer seems to have.
    pub generation_detected: Vec<String>,
    /// This build can run answer models itself at all.
    pub in_process: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExtractDto {
    /// The new folder the files were written to.
    pub folder: String,
    pub files: usize,
    pub bytes: u64,
    /// Links inside the ZIP are never recreated; they are listed here.
    pub skipped_links: Vec<String>,
}
