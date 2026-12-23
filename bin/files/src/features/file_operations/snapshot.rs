//! Filesystem identity and content stamp captured when a file operation commits.

use std::{fs, io, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetKind {
    File,
    Directory,
    Symlink,
    Other,
}

impl TargetKind {
    fn of(file_type: fs::FileType) -> Self {
        if file_type.is_dir() {
            Self::Directory
        } else if file_type.is_symlink() {
            Self::Symlink
        } else if file_type.is_file() {
            Self::File
        } else {
            Self::Other
        }
    }
}

/// Stable Unix filesystem entry identity (`st_dev`, `st_ino`) used to verify
/// that a path still refers to the same inode without sensitivity to timestamps
/// or content length.
#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FileIdentity {
    pub dev: u64,
    pub ino: u64,
}

#[cfg(unix)]
impl FileIdentity {
    pub(crate) fn from_metadata(metadata: &fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt as _;

        Self {
            dev: metadata.dev(),
            ino: metadata.ino(),
        }
    }
}

/// Filesystem identity and content stamp captured when an operation inspects or commits a target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    #[cfg(unix)]
    identity: FileIdentity,
    kind: TargetKind,
    size: u64,
    #[cfg(unix)]
    modified: i64,
    #[cfg(unix)]
    modified_nanos: i64,
    #[cfg(unix)]
    changed: i64,
    #[cfg(unix)]
    changed_nanos: i64,
    #[cfg(not(unix))]
    modified: Option<std::time::SystemTime>,
}

impl Snapshot {
    /// Capture the current `lstat` stamp of a path without following symlinks.
    ///
    /// # Errors
    /// Propagates filesystem metadata lookup failures.
    pub fn capture(path: &Path) -> io::Result<Self> {
        let metadata = fs::symlink_metadata(path)?;
        Ok(Self::from_metadata(&metadata))
    }

    pub(crate) fn from_metadata(metadata: &fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt as _;

        Self {
            #[cfg(unix)]
            identity: FileIdentity::from_metadata(metadata),
            kind: TargetKind::of(metadata.file_type()),
            size: metadata.len(),
            #[cfg(unix)]
            modified: metadata.mtime(),
            #[cfg(unix)]
            modified_nanos: metadata.mtime_nsec(),
            #[cfg(unix)]
            changed: metadata.ctime(),
            #[cfg(unix)]
            changed_nanos: metadata.ctime_nsec(),
            #[cfg(not(unix))]
            modified: metadata.modified().ok(),
        }
    }

    pub(super) fn same_identity(&self, current: &Self) -> bool {
        #[cfg(unix)]
        {
            self.identity == current.identity && self.kind == current.kind
        }
        #[cfg(not(unix))]
        {
            self.kind == current.kind
        }
    }

    /// True when both snapshots refer to the exact same Unix inode on the same device
    /// (covering hard links to the same file at different paths).
    pub(crate) fn same_inode(&self, other: &Self) -> bool {
        #[cfg(unix)]
        {
            self.identity == other.identity
        }
        #[cfg(not(unix))]
        {
            let _ = other;
            false
        }
    }

    /// Compare inode identity, entry kind, size, and modification timestamps while ignoring `ctime`.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub(super) fn matches_content(&self, other: &Self) -> bool {
        self.identity == other.identity
            && self.kind == other.kind
            && self.size == other.size
            && self.modified == other.modified
            && self.modified_nanos == other.modified_nanos
    }

    /// Compare identity, size, and modification timestamps while ignoring `ctime`, which
    /// Linux `renameat2(..., RENAME_EXCHANGE)` itself updates when swapping a target into staging.
    #[cfg(target_os = "linux")]
    pub(super) fn matches_after_exchange(&self, swapped: &Self) -> bool {
        self.matches_content(swapped)
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub(super) fn matches_directory_dev_ino(&self, dev: u64, ino: u64) -> bool {
        self.kind == TargetKind::Directory && self.identity == FileIdentity { dev, ino }
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub(super) fn modified_secs(&self) -> i64 {
        self.modified
    }

    pub(super) fn is_directory(&self) -> bool {
        self.kind == TargetKind::Directory
    }

    #[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
    pub(super) fn zeroed() -> Self {
        Self {
            identity: FileIdentity { dev: 0, ino: 0 },
            kind: TargetKind::File,
            size: 0,
            modified: 0,
            modified_nanos: 0,
            changed: 0,
            changed_nanos: 0,
        }
    }
}
