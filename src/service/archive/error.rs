//! Domain errors for archive addressing, indexing, extraction, and creation.

use std::path::PathBuf;

/// Structured error returned by archive operations.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// I/O error while reading or writing an archive or extracted file.
    #[error("archive I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// The file format is missing or not supported for the requested operation.
    #[error("unsupported archive format: {0}")]
    UnsupportedFormat(String),

    /// The archive structure or header is corrupt or invalid.
    #[error("invalid archive: {0}")]
    InvalidArchive(String),

    /// An archive URI or internal archive path could not be parsed.
    #[error("invalid archive address: {0}")]
    InvalidAddress(String),

    /// An entry path attempted to escape the destination root.
    #[error("unsafe archive path rejected: {0}")]
    PathTraversal(String),

    /// A requested inner entry does not exist in the archive.
    #[error("entry not found in archive: {0}")]
    EntryNotFound(String),

    /// An extraction target already exists and the conflict policy is `Fail`.
    #[error("destination already exists: {0}")]
    AlreadyExists(PathBuf),

    /// Encrypted archive or entry requires a password.
    #[error("password required")]
    PasswordRequired,

    /// Supplied password failed to decrypt the archive or entry.
    #[error("wrong password")]
    WrongPassword,

    /// An entry count, depth, or byte limit was exceeded.
    #[error("archive safety limit exceeded: {0}")]
    LimitExceeded(String),

    /// The operation was cancelled via its `CancellationToken`.
    #[error("archive operation cancelled")]
    Cancelled,

    /// Creation destination lies inside one of the source directories.
    #[error("archive destination {destination} cannot be inside source {source_path}")]
    DestinationInsideSource {
        /// Requested output archive path.
        destination: PathBuf,
        /// Conflicting source path.
        source_path: PathBuf,
    },

    /// Destination filesystem lacks enough free space for the archive contents.
    #[error("insufficient disk space: need {required} bytes, {available} bytes available")]
    InsufficientSpace {
        /// Total uncompressed bytes required by the extraction.
        required: u64,
        /// Free bytes available on the destination filesystem.
        available: u64,
    },
}
