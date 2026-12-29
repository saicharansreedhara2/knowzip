//! Standard ZIP creation, inspection and safe extraction for KnowZIP.
//!
//! Archives produced here are plain ZIP files. KnowZIP metadata lives under
//! the reserved [`KNOWZIP_DIR`] directory and never alters original files.

#![forbid(unsafe_code)]

mod error;
mod extract;
mod inplace;
mod inspect;
mod limits;
mod path;
mod write;

pub use error::{plain_error, Error, Result};
pub use extract::{entry_digests, extract_all, extract_entry_to, extract_selected, for_each_file, read_entry, read_entry_prefix, ExtractOptions, ExtractReport};
pub use inplace::{journal_path, recover, InPlaceUpdate, Recovery};
pub use inspect::{inspect, ArchiveInfo, EntryInfo};
pub use limits::Limits;
pub use path::{is_knowzip_path, normalize_entry_name, KNOWZIP_DIR};
pub use write::{ArchiveBuilder, BuildReport, Compression};
