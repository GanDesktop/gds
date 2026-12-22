//! Reusable archive indexing, browsing, safe extraction, and atomic creation.
//!
//! All filesystem operations are synchronous and cooperative with
//! [`tokio_util::sync::CancellationToken`]. Callers running on an async runtime
//! should execute them via `task_manager::Scope` rather than directly on an
//! executor thread.

pub mod address;
pub mod cache;
pub mod create;
pub mod error;
pub mod extract;
pub mod format;
pub mod index;
pub mod read;

#[cfg(test)]
mod tests;

pub use address::{ArchiveAddress, ArchivePath};
pub use cache::ArchiveCache;
pub use create::{CreateOptions, CreateReport, create_archive};
pub use error::Error;
pub use extract::{
    ConflictPolicy, ExtractConflict, ExtractConflictDecision, ExtractConflictKind, ExtractOptions,
    ExtractReport, Progress, extract_all, extract_all_with_conflicts, extract_entries,
    extract_entries_with_conflicts, extract_single_to_file,
};
pub use format::{
    ArchiveFormat, CompressionLevel, WriteFormat, detect_format, detect_format_from_name,
    is_supported_archive_mime,
};
pub use index::{ArchiveIndex, EntryKind, EntryMeta, FileFingerprint, IndexLimits};
