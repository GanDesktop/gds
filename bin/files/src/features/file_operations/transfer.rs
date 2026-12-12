//! Copy and move original paths without merging or replacing existing targets.

mod batch;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod commit;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod copy;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod staging;
#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
mod tests;

use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

use super::{names, snapshot::Snapshot};

pub use batch::{Batch, check_into_self, remove_empty_dir_if_empty};

#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
use commit::{CommitError, Prepared, SameDeviceMove};
#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
use copy::{Copied, Node};
#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
use staging::Staging;

pub const DEFAULT_COPY_BUFFER_SIZE: usize =
    crate::entities::preferences::TransferPreferences::DEFAULT_LOCAL_BUFFER_KIB * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Copy,
    Move,
}

/// How one planned transfer entry handles an existing target at its destination path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CollisionPolicy {
    /// Fail atomically with [`Error::Conflict`] if the destination already exists.
    #[default]
    Fail,
    /// Atomically replace an existing non-directory destination (file or symlink) ONLY when it
    /// still matches the inspected [`Snapshot`] approved by the user. Replacing a directory,
    /// a concurrently modified target, or a same-inode hard link is refused.
    ReplaceNonDirectory { expected: Snapshot },
}

/// Whether a committed destination created a new entry or replaced an approved existing entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitDisposition {
    Created,
    Replaced,
}

/// Proof of a committed destination together with its post-commit snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommittedDestination {
    pub disposition: CommitDisposition,
    pub snapshot: Option<Snapshot>,
}

/// Mutually exclusive per-item result of executing a transfer batch.
#[derive(Debug)]
pub enum TransferOutcome {
    /// Destination committed cleanly and (for Move) source was removed.
    Completed(CommittedDestination),
    /// Destination committed on disk, but a post-commit step (source removal or staging cleanup)
    /// failed.
    CommittedWithPostError {
        committed: CommittedDestination,
        error: Error,
    },
    /// Move onto another hard link of the same inode: POSIX `rename` would silently no-op, so
    /// neither link was altered and nothing was claimed as moved.
    SameInodeNoop,
    /// Nothing was committed at the destination.
    Failed(Error),
}

impl TransferOutcome {
    pub fn is_ok(&self) -> bool {
        matches!(self, Self::Completed(_))
    }

    pub fn was_replaced(&self) -> bool {
        matches!(
            self,
            Self::Completed(CommittedDestination {
                disposition: CommitDisposition::Replaced,
                ..
            }) | Self::CommittedWithPostError {
                committed: CommittedDestination {
                    disposition: CommitDisposition::Replaced,
                    ..
                },
                ..
            }
        )
    }
}

/// One planned transfer entry with an explicit destination directory, target leaf name, and
/// collision policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedEntry {
    pub source: PathBuf,
    pub destination_dir: PathBuf,
    pub target_name: OsString,
    pub policy: CollisionPolicy,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub paths: Vec<PathBuf>,
    pub destination: PathBuf,
    pub mode: Mode,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("operation cancelled")]
    Cancelled,
    #[error("no files were selected for transfer")]
    EmptySelection,
    #[error("an absolute named source entry is required: {path}")]
    InvalidSource { path: PathBuf },
    #[error("invalid target name for {path}: {source}")]
    InvalidName {
        path: PathBuf,
        #[source]
        source: names::NameError,
    },
    #[error("two sources would be transferred to the same name: {name}")]
    DuplicateName { name: String },
    #[error("an absolute destination directory is required: {path}")]
    InvalidDestination { path: PathBuf },
    #[error("destination is not a directory: {path}")]
    NotDirectory { path: PathBuf },
    #[error("destination already exists; nothing was overwritten: {path}")]
    Conflict { path: PathBuf },
    #[error("cannot transfer a directory into itself or its descendant: {path}")]
    IntoSelf { path: PathBuf },
    #[error(
        "unsupported filesystem entry (only files, directories and links can be copied): {path}"
    )]
    UnsupportedEntry { path: PathBuf },
    #[error("source entry changed during transfer; its replacement was not removed: {path}")]
    SourceChanged { path: PathBuf },
    #[error("{operation} failed for {path}: {source}")]
    Filesystem {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(
        "destination was committed at {destination}, but source removal failed for {path}: {source}"
    )]
    SourceRemoval {
        path: PathBuf,
        destination: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not clean staging {path}: {source}; preceding operation: {operation:?}")]
    StagingCleanup {
        path: PathBuf,
        #[source]
        source: io::Error,
        operation: Option<Box<Error>>,
    },
    #[error("atomic no-replace file transfers are currently supported only on Linux and FreeBSD")]
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    UnsupportedPlatform,
}

impl Error {
    pub(super) fn filesystem(
        operation: &'static str,
        path: &Path,
        source: impl Into<io::Error>,
    ) -> Self {
        Self::Filesystem {
            operation,
            path: path.to_owned(),
            source: source.into(),
        }
    }
}

#[derive(Debug)]
pub struct Item {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub policy: CollisionPolicy,
    pub outcome: TransferOutcome,
}

#[derive(Debug)]
pub struct Report {
    pub mode: Mode,
    pub items: Vec<Item>,
}
