//! Copy and move original paths without merging or replacing existing targets.

use std::{
    collections::HashSet,
    io,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};

use super::{
    names::{self, NamedTarget},
    snapshot::Snapshot,
};

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use rustix::{
    fs::{
        AtFlags, CWD, Dir, FileType, OFlags, RenameFlags, Stat, Timespec, Timestamps, UTIME_OMIT,
        futimens, utimensat,
    },
    io::Errno,
};
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, PermissionsExt, symlink},
    },
};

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
    fn filesystem(operation: &'static str, path: &Path, source: impl Into<io::Error>) -> Self {
        Self::Filesystem {
            operation,
            path: path.to_owned(),
            source: source.into(),
        }
    }
}

pub const DEFAULT_COPY_BUFFER_SIZE: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub struct Batch {
    mode: Mode,
    entries: Vec<PlannedEntry>,
    cancel: tokio_util::sync::CancellationToken,
    buffer_size: usize,
}

impl Batch {
    /// Freeze unique paths. Filesystem inspection and all transfer work happen in `execute`.
    ///
    /// # Errors
    /// Rejects empty selections, relative destinations and sources without an absolute named leaf.
    pub fn new(request: Request) -> Result<Self, Error> {
        Self::named(request, Vec::new())
    }

    pub fn with_buffer_size(mut self, bytes: usize) -> Self {
        self.buffer_size = bytes.max(4096);
        self
    }

    /// Freeze the same request with explicit target leaves for some sources.
    ///
    /// Names outside `request.paths` are ignored, since they belong to a source
    /// that already succeeded. Duplicate target names are rejected here rather
    /// than turning into an implicit overwrite during execution.
    ///
    /// # Errors
    /// Reports the same request errors as [`Batch::new`], invalid leaf names and
    /// two sources that would share one target name.
    pub fn named(mut request: Request, targets: Vec<NamedTarget>) -> Result<Self, Error> {
        if !request.destination.is_absolute() {
            return Err(Error::InvalidDestination {
                path: request.destination,
            });
        }
        let mut seen = HashSet::new();
        for path in &request.paths {
            if !path.is_absolute()
                || !matches!(path.components().next_back(), Some(Component::Normal(_)))
            {
                return Err(Error::InvalidSource { path: path.clone() });
            }
        }
        request.paths.retain(|path| seen.insert(path.clone()));
        if request.paths.is_empty() {
            return Err(Error::EmptySelection);
        }
        let mut named = Vec::with_capacity(targets.len());
        let mut sources = HashSet::new();
        for target in targets {
            if !request.paths.contains(&target.source) || !sources.insert(target.source.clone()) {
                continue;
            }
            names::validate(&target.name).map_err(|source| Error::InvalidName {
                path: target.source.clone(),
                source,
            })?;
            if named
                .iter()
                .any(|existing: &NamedTarget| existing.name == target.name)
            {
                return Err(Error::DuplicateName {
                    name: target.name.to_string_lossy().escape_debug().to_string(),
                });
            }
            named.push(target);
        }
        let entries = request
            .paths
            .into_iter()
            .map(|source| {
                let target_name = names::target_name(&source, &named).to_owned();
                PlannedEntry {
                    source,
                    destination_dir: request.destination.clone(),
                    target_name,
                    policy: CollisionPolicy::Fail,
                }
            })
            .collect();
        Self::planned(request.mode, entries)
    }

    /// Freeze an explicit list of planned entries, each with its own destination directory, target
    /// leaf name, and collision policy.
    ///
    /// # Errors
    /// Rejects empty lists, relative paths, invalid leaf names, and two entries targeting the same
    /// `(destination_dir, target_name)`.
    pub fn planned(mode: Mode, entries: Vec<PlannedEntry>) -> Result<Self, Error> {
        if entries.is_empty() {
            return Err(Error::EmptySelection);
        }
        let mut planned_targets: HashSet<(PathBuf, OsString)> = HashSet::new();
        for entry in &entries {
            if !entry.destination_dir.is_absolute() {
                return Err(Error::InvalidDestination {
                    path: entry.destination_dir.clone(),
                });
            }
            if !entry.source.is_absolute()
                || !matches!(
                    entry.source.components().next_back(),
                    Some(Component::Normal(_))
                )
            {
                return Err(Error::InvalidSource {
                    path: entry.source.clone(),
                });
            }
            names::validate(&entry.target_name).map_err(|source| Error::InvalidName {
                path: entry.source.clone(),
                source,
            })?;
            if !planned_targets.insert((entry.destination_dir.clone(), entry.target_name.clone())) {
                return Err(Error::DuplicateName {
                    name: entry
                        .target_name
                        .to_string_lossy()
                        .escape_debug()
                        .to_string(),
                });
            }
        }
        Ok(Self {
            mode,
            entries,
            cancel: tokio_util::sync::CancellationToken::new(),
            buffer_size: DEFAULT_COPY_BUFFER_SIZE,
        })
    }

    /// Run on a background executor. Each item retains its own outcome and original paths.
    pub fn execute_cancellable(mut self, cancel: tokio_util::sync::CancellationToken) -> Report {
        self.cancel = cancel;
        self.execute()
    }

    pub fn execute(self) -> Report {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            self.execute_local()
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        {
            let Batch { mode, entries, .. } = self;
            let items = entries
                .into_iter()
                .map(|entry| {
                    let destination = entry.destination_dir.join(&entry.target_name);
                    Item {
                        source: entry.source,
                        destination,
                        policy: entry.policy,
                        outcome: TransferOutcome::Failed(Error::UnsupportedPlatform),
                    }
                })
                .collect();
            Report { mode, items }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn execute_local(self) -> Report {
        let Batch {
            mode,
            entries,
            cancel,
            buffer_size,
        } = self;
        let items = entries
            .into_iter()
            .map(|entry| {
                let destination = entry.destination_dir.join(&entry.target_name);
                let mut item = Item {
                    source: entry.source,
                    destination,
                    policy: entry.policy,
                    outcome: TransferOutcome::Failed(Error::Cancelled),
                };
                let source_invalidation =
                    (mode == Mode::Move && !cancel.is_cancelled()).then(|| {
                        gds::service::file_inspection::ThumbnailInvalidation::capture(&item.source)
                    });
                item.outcome = if cancel.is_cancelled() {
                    TransferOutcome::Failed(Error::Cancelled)
                } else {
                    item.transfer(mode, buffer_size, &cancel)
                };
                if item.outcome.is_ok() {
                    if let Some(invalidation) = source_invalidation {
                        invalidation.invalidate();
                    }
                    if item.outcome.was_replaced() {
                        gds::service::file_inspection::invalidate_thumbnail_cache(
                            &item.destination,
                        );
                    }
                }
                item
            })
            .collect();
        Report { mode, items }
    }
}

/// Checks whether transferring directory `source` into `destination_dir` would place it into
/// itself or one of its descendants (resolving canonical parent paths).
///
/// # Errors
/// Returns [`Error::IntoSelf`] when `destination_dir` resolves inside `source`, or filesystem
/// inspection errors if paths cannot be resolved.
pub fn check_into_self(source: &Path, destination_dir: &Path) -> Result<(), Error> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        let parent = source.parent().ok_or_else(|| Error::InvalidSource {
            path: source.to_owned(),
        })?;
        let leaf = source.file_name().ok_or_else(|| Error::InvalidSource {
            path: source.to_owned(),
        })?;
        let canonical_source = parent
            .canonicalize()
            .map_err(|error| Error::filesystem("resolve source parent", parent, error))?
            .join(leaf);
        let metadata = fs::symlink_metadata(&canonical_source)
            .map_err(|error| Error::filesystem("inspect source", source, error))?;
        let canonical_dir = destination_dir
            .canonicalize()
            .map_err(|error| Error::filesystem("resolve destination", destination_dir, error))?;
        if metadata.is_dir() && canonical_dir.starts_with(&canonical_source) {
            return Err(Error::IntoSelf {
                path: destination_dir.to_owned(),
            });
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = (source, destination_dir);
        Err(Error::UnsupportedPlatform)
    }
}

/// Removes `path` via `unlinkat(..., REMOVEDIR)` only when it is still an empty real directory.
///
/// Returns `Ok(true)` if removed, `Ok(false)` if already gone or non-empty (preserving skipped or
/// concurrently added children), and `Err` on unexpected filesystem failures.
///
/// # Errors
/// Propagates permission or I/O errors other than `ENOENT`, `ENOTEMPTY`, `EEXIST`, or `ENOTDIR`.
pub fn remove_empty_dir_if_empty(path: &Path) -> Result<bool, Error> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        let parent_path = path.parent().ok_or_else(|| Error::InvalidSource {
            path: path.to_owned(),
        })?;
        let leaf = path.file_name().ok_or_else(|| Error::InvalidSource {
            path: path.to_owned(),
        })?;
        let parent = match File::open(parent_path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(Error::filesystem("open directory parent", path, error)),
        };
        let stat = match rustix::fs::statat(&parent, leaf, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => return Ok(false),
            Err(error) => {
                return Err(Error::filesystem(
                    "inspect merged source directory",
                    path,
                    error,
                ));
            }
        };
        if FileType::from_raw_mode(stat.st_mode) != FileType::Directory {
            return Ok(false);
        }
        match rustix::fs::unlinkat(&parent, leaf, AtFlags::REMOVEDIR) {
            Ok(()) => Ok(true),
            Err(Errno::NOENT | Errno::NOTEMPTY | Errno::EXIST | Errno::NOTDIR) => Ok(false),
            Err(error) => Err(Error::filesystem(
                "remove empty merged directory",
                path,
                error,
            )),
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = path;
        Err(Error::UnsupportedPlatform)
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

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[derive(Debug)]
enum CommitError {
    /// Commit failed without leaving a foreign entry stranded in staging.
    Failed(Error),
    /// `RENAME_EXCHANGE` moved a concurrently modified destination into staging and swapping it
    /// back failed; the caller must preserve staging via [`Staging::preserve_after_rollback_failure`].
    #[cfg(target_os = "linux")]
    RollbackFailed {
        conflict: Error,
        rollback_error: io::Error,
    },
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DestinationCheck {
    Absent,
    SameInode,
    ReplaceVerified(Snapshot),
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
struct Prepared {
    source: PathBuf,
    destination: PathBuf,
    directory: PathBuf,
    metadata: fs::Metadata,
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
impl Prepared {
    /// # Errors
    /// Reports unavailable paths, unsupported entries and a resolved destination within the source.
    fn new(item: &Item) -> Result<Self, Error> {
        let parent = item
            .source
            .parent()
            .expect("validated absolute source leaf");
        let source = parent
            .canonicalize()
            .map_err(|error| Error::filesystem("resolve source parent", parent, error))?
            .join(item.source.file_name().expect("validated source leaf"));
        let metadata = fs::symlink_metadata(&source)
            .map_err(|error| Error::filesystem("inspect source", &item.source, error))?;
        if !metadata.is_file() && !metadata.is_dir() && !metadata.file_type().is_symlink() {
            return Err(Error::UnsupportedEntry {
                path: item.source.clone(),
            });
        }
        let directory = item
            .destination
            .parent()
            .expect("destination was joined to an absolute directory")
            .canonicalize()
            .map_err(|error| Error::filesystem("resolve destination", &item.destination, error))?;
        if !fs::metadata(&directory)
            .map_err(|error| Error::filesystem("inspect destination", &directory, error))?
            .is_dir()
        {
            return Err(Error::NotDirectory { path: directory });
        }
        if metadata.is_dir() && directory.starts_with(&source) {
            return Err(Error::IntoSelf {
                path: item.destination.clone(),
            });
        }
        let destination = directory.join(
            item.destination
                .file_name()
                .expect("validated destination leaf"),
        );
        Ok(Self {
            source,
            destination,
            directory,
            metadata,
        })
    }

    /// # Errors
    /// Returns the kernel's atomic rename failure. No replacing-rename fallback is used.
    fn rename_no_replace(source: &Path, destination: &Path) -> Result<(), Errno> {
        rustix::fs::renameat_with(CWD, source, CWD, destination, RenameFlags::NOREPLACE)
    }

    /// Atomically replaces a non-directory `destination` with `source` via POSIX `renameat`.
    /// The kernel rejects replacing an existing directory with `EISDIR` / `ENOTEMPTY`.
    ///
    /// # Errors
    /// Returns the kernel rename failure.
    fn rename_replace(source: &Path, destination: &Path) -> Result<(), Errno> {
        rustix::fs::renameat(CWD, source, CWD, destination)
    }

    #[cfg(target_os = "linux")]
    fn rename_exchange(left: &Path, right: &Path) -> Result<(), Errno> {
        rustix::fs::renameat_with(CWD, left, CWD, right, RenameFlags::EXCHANGE)
    }

    /// Validates destination according to `policy` before starting a copy or replacing move.
    ///
    /// # Errors
    /// Reports [`Error::Conflict`] when `Fail` encounters an existing path, when
    /// `ReplaceNonDirectory` encounters a directory, self-overwrite, or a destination whose
    /// identity/content/ctime changed since user review.
    fn check_destination(
        &self,
        mode: Mode,
        policy: CollisionPolicy,
    ) -> Result<DestinationCheck, Error> {
        if self.source == self.destination {
            return Err(Error::Conflict {
                path: self.destination.clone(),
            });
        }
        match fs::symlink_metadata(&self.destination) {
            Ok(existing) => {
                let same_inode =
                    self.metadata.dev() == existing.dev() && self.metadata.ino() == existing.ino();
                match policy {
                    CollisionPolicy::Fail => Err(Error::Conflict {
                        path: self.destination.clone(),
                    }),
                    CollisionPolicy::ReplaceNonDirectory { expected } => {
                        if mode == Mode::Move && same_inode {
                            return Ok(DestinationCheck::SameInode);
                        }
                        if self.metadata.is_dir() || existing.is_dir() {
                            return Err(Error::Conflict {
                                path: self.destination.clone(),
                            });
                        }
                        let current = Snapshot::from_metadata(&existing);
                        if current != expected {
                            return Err(Error::Conflict {
                                path: self.destination.clone(),
                            });
                        }
                        Ok(DestinationCheck::ReplaceVerified(expected))
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(DestinationCheck::Absent),
            Err(error) => Err(Error::filesystem(
                "inspect target",
                &self.destination,
                error,
            )),
        }
    }

    /// Re-verify destination immediately before committing a staged payload.
    ///
    /// When `expected` is `Some(snapshot)` and the destination still exists, on Linux this uses
    /// atomic `renameat2(..., RENAME_EXCHANGE)` to swap the old entry into private staging and
    /// inspects its post-exchange identity/size/mtime before allowing staging cleanup to unlink
    /// it; if a concurrent writer won the race, the entries are exchanged back and
    /// [`CommitError::Failed`] carrying [`Error::Conflict`] is returned. If the rollback exchange
    /// itself fails, [`CommitError::RollbackFailed`] is returned so the caller preserves the
    /// staging directory holding the concurrent writer's entry instead of unlinking it. If the
    /// destination vanished before commit, `NOREPLACE` is used so a freshly created file cannot be
    /// blindly overwritten.
    fn commit_staged_payload(
        &self,
        staged_payload: &Path,
        expected_replace: Option<Snapshot>,
    ) -> Result<CommitDisposition, CommitError> {
        self.commit_staged_payload_with(
            staged_payload,
            expected_replace,
            #[cfg(target_os = "linux")]
            Self::rename_exchange,
        )
    }

    fn commit_staged_payload_with(
        &self,
        staged_payload: &Path,
        expected_replace: Option<Snapshot>,
        #[cfg(target_os = "linux")] mut exchange: impl FnMut(&Path, &Path) -> Result<(), Errno>,
    ) -> Result<CommitDisposition, CommitError> {
        let Some(expected) = expected_replace else {
            Self::rename_no_replace(staged_payload, &self.destination)
                .map_err(|error| CommitError::Failed(self.rename_error(error)))?;
            return Ok(CommitDisposition::Created);
        };

        match Snapshot::capture(&self.destination) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Self::rename_no_replace(staged_payload, &self.destination)
                    .map_err(|err| CommitError::Failed(self.rename_error(err)))?;
                return Ok(CommitDisposition::Created);
            }
            Err(error) => {
                return Err(CommitError::Failed(Error::filesystem(
                    "recheck replacement target",
                    &self.destination,
                    error,
                )));
            }
            Ok(current) if current != expected || current.is_directory() => {
                return Err(CommitError::Failed(Error::Conflict {
                    path: self.destination.clone(),
                }));
            }
            Ok(_) => {}
        }

        #[cfg(target_os = "linux")]
        {
            match exchange(staged_payload, &self.destination) {
                Ok(()) => {
                    let swapped_matches = Snapshot::capture(staged_payload).is_ok_and(|swapped| {
                        !swapped.is_directory() && expected.matches_after_exchange(&swapped)
                    });
                    if swapped_matches {
                        return Ok(CommitDisposition::Replaced);
                    }
                    // Concurrent writer changed destination between pre-check and exchange:
                    // swap back so the unexpected destination entry is preserved intact.
                    let conflict = Error::Conflict {
                        path: self.destination.clone(),
                    };
                    return match exchange(staged_payload, &self.destination) {
                        Ok(()) => Err(CommitError::Failed(conflict)),
                        Err(rollback_err) => Err(CommitError::RollbackFailed {
                            conflict,
                            rollback_error: rollback_err.into(),
                        }),
                    };
                }
                Err(Errno::NOENT) => {
                    Self::rename_no_replace(staged_payload, &self.destination)
                        .map_err(|error| CommitError::Failed(self.rename_error(error)))?;
                    return Ok(CommitDisposition::Created);
                }
                Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => {
                    // Filesystem does not support RENAME_EXCHANGE; fall through to pre-checked
                    // POSIX renameat (narrow race between lstat and renameat is unavoidable on
                    // filesystems without atomic conditional replace).
                }
                Err(error) => return Err(CommitError::Failed(self.rename_error(error))),
            }
        }

        Self::rename_replace(staged_payload, &self.destination)
            .map_err(|error| CommitError::Failed(self.rename_error(error)))?;
        Ok(CommitDisposition::Replaced)
    }

    fn rename_error(&self, error: Errno) -> Error {
        if matches!(error, Errno::EXIST | Errno::NOTEMPTY | Errno::ISDIR) {
            Error::Conflict {
                path: self.destination.clone(),
            }
        } else {
            Error::filesystem("commit without replacing", &self.destination, error)
        }
    }

    /// # Errors
    /// Reports a changed source or removal failure after the complete destination was committed.
    fn remove_source(&self, copied: &Copied) -> Result<(), Error> {
        let parent = File::open(self.source.parent().expect("prepared source has parent"))
            .map_err(|error| Error::filesystem("open source parent", &self.source, error))?;
        copied
            .remove_at(
                &parent,
                self.source.file_name().expect("prepared source has leaf"),
                &self.source,
            )
            .map_err(|error| match error {
                Error::Filesystem { source, path, .. } => Error::SourceRemoval {
                    path,
                    destination: self.destination.clone(),
                    source,
                },
                error => error,
            })
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
impl Item {
    /// Execute one transfer item, returning a mutually exclusive [`TransferOutcome`].
    fn transfer(
        &mut self,
        mode: Mode,
        buffer_size: usize,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> TransferOutcome {
        let prepared = match Prepared::new(self) {
            Ok(prepared) => prepared,
            Err(error) => return TransferOutcome::Failed(error),
        };
        let policy = self.policy;
        let check = match prepared.check_destination(mode, policy) {
            Ok(check) => check,
            Err(error) => return TransferOutcome::Failed(error),
        };
        if check == DestinationCheck::SameInode {
            return TransferOutcome::SameInodeNoop;
        }
        let expected_replace = match check {
            DestinationCheck::ReplaceVerified(expected) => Some(expected),
            DestinationCheck::Absent | DestinationCheck::SameInode => None,
        };

        if mode == Mode::Move {
            match Self::try_same_device_move(&prepared, expected_replace) {
                SameDeviceMove::Finished(outcome) => return outcome,
                SameDeviceMove::CrossDevice => {}
            }
        }

        let stage = match Staging::new(&prepared.directory) {
            Ok(stage) => stage,
            Err(error) => return TransferOutcome::Failed(error),
        };
        let node = Node {
            source: prepared.source.clone(),
            destination: stage.payload(),
            cancel: cancel.clone(),
            buffer_size,
        };
        let manifest = match node.copy_root() {
            Ok(manifest) => manifest,
            Err(error) => return TransferOutcome::Failed(stage.finish_err(error)),
        };
        if cancel.is_cancelled() {
            return TransferOutcome::Failed(stage.finish_err(Error::Cancelled));
        }
        if manifest.metadata.st_dev != prepared.metadata.dev()
            || manifest.metadata.st_ino != prepared.metadata.ino()
        {
            return TransferOutcome::Failed(stage.finish_err(Error::SourceChanged {
                path: prepared.source.clone(),
            }));
        }
        let disposition = match prepared.commit_staged_payload(&node.destination, expected_replace)
        {
            Ok(disposition) => disposition,
            Err(CommitError::Failed(error)) => {
                return TransferOutcome::Failed(stage.finish_err(error));
            }
            #[cfg(target_os = "linux")]
            Err(CommitError::RollbackFailed {
                conflict,
                rollback_error,
            }) => {
                return TransferOutcome::Failed(stage.preserve_after_rollback_failure(
                    &prepared.destination,
                    conflict,
                    rollback_error,
                ));
            }
        };
        let committed = CommittedDestination {
            disposition,
            snapshot: Snapshot::capture(&prepared.destination).ok(),
        };
        match stage.finish_ok() {
            Ok(()) => {
                if mode == Mode::Move
                    && let Err(error) = prepared.remove_source(&manifest)
                {
                    return TransferOutcome::CommittedWithPostError { committed, error };
                }
                TransferOutcome::Completed(committed)
            }
            Err(error) => TransferOutcome::CommittedWithPostError { committed, error },
        }
    }

    fn try_same_device_move(
        prepared: &Prepared,
        expected_replace: Option<Snapshot>,
    ) -> SameDeviceMove {
        Self::try_same_device_move_with(
            prepared,
            expected_replace,
            #[cfg(target_os = "linux")]
            Prepared::rename_exchange,
        )
    }

    fn try_same_device_move_with(
        prepared: &Prepared,
        expected_replace: Option<Snapshot>,
        #[cfg(target_os = "linux")] exchange: impl FnMut(&Path, &Path) -> Result<(), Errno>,
    ) -> SameDeviceMove {
        let Some(expected) = expected_replace else {
            return match Prepared::rename_no_replace(&prepared.source, &prepared.destination) {
                Ok(()) => {
                    SameDeviceMove::Finished(TransferOutcome::Completed(CommittedDestination {
                        disposition: CommitDisposition::Created,
                        snapshot: Snapshot::capture(&prepared.destination).ok(),
                    }))
                }
                Err(Errno::XDEV) => SameDeviceMove::CrossDevice,
                Err(error) => {
                    SameDeviceMove::Finished(TransferOutcome::Failed(prepared.rename_error(error)))
                }
            };
        };

        // Stage the source inside a private 0o700 directory in the destination folder so the
        // exchanged old destination never appears at `prepared.source`, and abort back to
        // `prepared.source` if destination verification fails.
        let stage = match Staging::new(&prepared.directory) {
            Ok(stage) => stage,
            Err(error) => return SameDeviceMove::Finished(TransferOutcome::Failed(error)),
        };
        let staged_source = stage.payload();
        match Prepared::rename_no_replace(&prepared.source, &staged_source) {
            Ok(()) => {}
            Err(Errno::XDEV) => {
                if let Err(cleanup_err) = stage.finish_ok() {
                    tracing::warn!(%cleanup_err, "failed to clean empty move staging directory before cross-device fallback");
                }
                return SameDeviceMove::CrossDevice;
            }
            Err(error) => {
                let err = prepared.rename_error(error);
                return SameDeviceMove::Finished(TransferOutcome::Failed(stage.finish_err(err)));
            }
        }

        match prepared.commit_staged_payload_with(
            &staged_source,
            Some(expected),
            #[cfg(target_os = "linux")]
            exchange,
        ) {
            Ok(disposition) => {
                let committed = CommittedDestination {
                    disposition,
                    snapshot: Snapshot::capture(&prepared.destination).ok(),
                };
                match stage.finish_ok() {
                    Ok(()) => SameDeviceMove::Finished(TransferOutcome::Completed(committed)),
                    Err(error) => {
                        SameDeviceMove::Finished(TransferOutcome::CommittedWithPostError {
                            committed,
                            error,
                        })
                    }
                }
            }
            Err(CommitError::Failed(error)) => {
                // Restore the user's source entry before removing staging. If restoration fails,
                // preserve the staging directory so the source is never deleted.
                match Prepared::rename_no_replace(&staged_source, &prepared.source) {
                    Ok(()) => {
                        SameDeviceMove::Finished(TransferOutcome::Failed(stage.finish_err(error)))
                    }
                    Err(restore_err) => {
                        let kept = stage.keep_path();
                        tracing::error!(
                            staged = %kept.display(),
                            source = %prepared.source.display(),
                            %restore_err,
                            "could not restore staged move source after replacement conflict; preserving staged copy"
                        );
                        SameDeviceMove::Finished(TransferOutcome::Failed(Error::StagingCleanup {
                            path: kept,
                            source: restore_err.into(),
                            operation: Some(Box::new(error)),
                        }))
                    }
                }
            }
            #[cfg(target_os = "linux")]
            Err(CommitError::RollbackFailed {
                conflict,
                rollback_error,
            }) => SameDeviceMove::Finished(TransferOutcome::Failed(
                stage.preserve_after_rollback_failure(
                    &prepared.destination,
                    conflict,
                    rollback_error,
                ),
            )),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[derive(Debug)]
enum SameDeviceMove {
    Finished(TransferOutcome),
    CrossDevice,
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
struct Node {
    cancel: tokio_util::sync::CancellationToken,
    source: PathBuf,
    destination: PathBuf,
    buffer_size: usize,
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
impl Node {
    /// # Errors
    /// Reports source-parent access or recursive-copy errors.
    fn copy_root(&self) -> Result<Copied, Error> {
        let parent = File::open(self.source.parent().expect("prepared source has parent"))
            .map_err(|error| Error::filesystem("open source parent", &self.source, error))?;
        self.copy_at(
            &parent,
            self.source.file_name().expect("prepared source has leaf"),
        )
    }

    /// # Errors
    /// Refuses special entries and propagates reading, writing and permission errors.
    fn copy_at(&self, parent: &File, name: &OsStr) -> Result<Copied, Error> {
        if self.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let metadata = rustix::fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|error| Error::filesystem("inspect source", &self.source, error))?;
        let children = match FileType::from_raw_mode(metadata.st_mode) {
            FileType::RegularFile => {
                self.copy_file(parent, name, &metadata)?;
                Vec::new()
            }
            FileType::Directory => self.copy_directory(parent, name, &metadata)?,
            FileType::Symlink => {
                let target = rustix::fs::readlinkat(parent, name, Vec::new())
                    .map_err(|error| Error::filesystem("read link", &self.source, error))?;
                symlink(OsStr::from_bytes(target.to_bytes()), &self.destination)
                    .map_err(|error| Error::filesystem("create link", &self.destination, error))?;
                Self::preserve_path_timestamps(&self.destination, &metadata)?;
                Vec::new()
            }
            _ => {
                return Err(Error::UnsupportedEntry {
                    path: self.source.clone(),
                });
            }
        };
        let after = rustix::fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|error| Error::filesystem("recheck copied source", &self.source, error))?;
        Copied::check(&metadata, &after, &self.source)?;
        Ok(Copied { metadata, children })
    }

    /// # Errors
    /// Reports a changed entry type or file read/write/permission failures.
    fn copy_file(&self, parent: &File, name: &OsStr, expected: &Stat) -> Result<(), Error> {
        // NOFOLLOW prevents a changed leaf from opening a link; NONBLOCK prevents a changed FIFO from hanging.
        let descriptor = rustix::fs::openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map_err(|error| Error::filesystem("open file", &self.source, error))?;
        let mut source = File::from(descriptor);
        let opened = rustix::fs::fstat(&source)
            .map_err(|error| Error::filesystem("inspect open file", &self.source, error))?;
        Copied::check(expected, &opened, &self.source)?;
        if FileType::from_raw_mode(opened.st_mode) != FileType::RegularFile {
            return Err(Error::UnsupportedEntry {
                path: self.source.clone(),
            });
        }
        let permissions = Self::permissions_from_stat(&opened);
        let mut destination = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&self.destination)
            .map_err(|error| Error::filesystem("create staged file", &self.destination, error))?;
        use std::io::{Read, Write};
        let mut buffer = vec![0; self.buffer_size.max(4096)];
        loop {
            if self.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let count = source
                .read(&mut buffer)
                .map_err(|error| Error::filesystem("read file", &self.source, error))?;
            if count == 0 {
                break;
            }
            destination
                .write_all(&buffer[..count])
                .map_err(|error| Error::filesystem("copy file", &self.destination, error))?;
        }
        gds::service::file_tags::copy_from(&source, &self.destination)
            .map_err(|error| Error::filesystem("preserve file tags", &self.destination, error))?;
        let after = rustix::fs::fstat(&source)
            .map_err(|error| Error::filesystem("recheck open file", &self.source, error))?;
        Copied::check(expected, &after, &self.source)?;
        Self::preserve_file_timestamps(&destination, &opened, &self.destination)?;
        destination
            .set_permissions(permissions)
            .map_err(|error| Error::filesystem("set file permissions", &self.destination, error))
    }

    /// # Errors
    /// Reports inaccessible entries or incomplete copies; source links are never traversed.
    fn copy_directory(
        &self,
        parent: &File,
        name: &OsStr,
        expected: &Stat,
    ) -> Result<Vec<CopiedChild>, Error> {
        let descriptor = rustix::fs::openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map_err(|error| Error::filesystem("open directory", &self.source, error))?;
        let source = File::from(descriptor);
        let opened = rustix::fs::fstat(&source)
            .map_err(|error| Error::filesystem("inspect open directory", &self.source, error))?;
        Copied::check(expected, &opened, &self.source)?;
        let permissions = Self::permissions_from_stat(&opened);
        fs::create_dir(&self.destination).map_err(|error| {
            Error::filesystem("create staged directory", &self.destination, error)
        })?;
        let entries = Dir::read_from(&source)
            .map_err(|error| Error::filesystem("read directory", &self.source, error))?;
        let mut children = Vec::new();
        for entry in entries {
            let entry = entry
                .map_err(|error| Error::filesystem("read directory entry", &self.source, error))?;
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            if name == "." || name == ".." {
                continue;
            }
            let copied = Self {
                cancel: self.cancel.clone(),
                source: self.source.join(name),
                destination: self.destination.join(name),
                buffer_size: self.buffer_size,
            }
            .copy_at(&source, name)?;
            children.push(CopiedChild {
                name: name.to_owned(),
                copied,
            });
        }
        // Apply timestamps and readonly source modes only after every child has been written.
        gds::service::file_tags::copy_from(&source, &self.destination).map_err(|error| {
            Error::filesystem("preserve directory tags", &self.destination, error)
        })?;
        Self::preserve_path_timestamps(&self.destination, &opened)?;
        fs::set_permissions(&self.destination, permissions).map_err(|error| {
            Error::filesystem("set directory permissions", &self.destination, error)
        })?;
        let after = rustix::fs::fstat(&source)
            .map_err(|error| Error::filesystem("recheck open directory", &self.source, error))?;
        Copied::check(expected, &after, &self.source)?;
        Ok(children)
    }

    #[allow(clippy::useless_conversion)]
    fn permissions_from_stat(source: &Stat) -> fs::Permissions {
        fs::Permissions::from_mode(u32::from(source.st_mode))
    }

    fn source_timestamps(source: &Stat) -> Timestamps {
        Timestamps {
            last_access: Timespec {
                tv_sec: 0,
                tv_nsec: UTIME_OMIT,
            },
            last_modification: Timespec {
                tv_sec: source.st_mtime as _,
                tv_nsec: source.st_mtime_nsec as _,
            },
        }
    }

    fn is_unsupported_timestamp_error(error: Errno) -> bool {
        matches!(
            error,
            Errno::PERM | Errno::ACCESS | Errno::OPNOTSUPP | Errno::NOSYS
        )
    }

    /// # Errors
    /// Propagates unexpected kernel timestamp failures while ignoring mount-level denials.
    fn preserve_file_timestamps(file: &File, source: &Stat, path: &Path) -> Result<(), Error> {
        match futimens(file, &Self::source_timestamps(source)) {
            Ok(()) => Ok(()),
            Err(error) if Self::is_unsupported_timestamp_error(error) => Ok(()),
            Err(error) => Err(Error::filesystem("preserve timestamps", path, error)),
        }
    }

    /// # Errors
    /// Propagates unexpected kernel timestamp failures while ignoring mount-level denials.
    fn preserve_path_timestamps(path: &Path, source: &Stat) -> Result<(), Error> {
        match utimensat(
            CWD,
            path,
            &Self::source_timestamps(source),
            AtFlags::SYMLINK_NOFOLLOW,
        ) {
            Ok(()) => Ok(()),
            Err(error) if Self::is_unsupported_timestamp_error(error) => Ok(()),
            Err(error) => Err(Error::filesystem("preserve timestamps", path, error)),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
struct CopiedChild {
    name: OsString,
    copied: Copied,
}

/// Only entries actually copied may be removed. Never enumerate the live tree during cleanup.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
struct Copied {
    metadata: Stat,
    children: Vec<CopiedChild>,
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
impl Copied {
    fn same_identity(expected: &Stat, current: &Stat) -> bool {
        expected.st_dev == current.st_dev
            && expected.st_ino == current.st_ino
            && expected.st_mode == current.st_mode
    }

    /// # Errors
    /// Reports [`Error::SourceChanged`] when file identity, size or timestamps differ.
    fn check(expected: &Stat, current: &Stat, path: &Path) -> Result<(), Error> {
        if Self::same_identity(expected, current)
            && expected.st_size == current.st_size
            && expected.st_mtime == current.st_mtime
            && expected.st_mtime_nsec == current.st_mtime_nsec
            && expected.st_ctime == current.st_ctime
            && expected.st_ctime_nsec == current.st_ctime_nsec
        {
            Ok(())
        } else {
            Err(Error::SourceChanged {
                path: path.to_owned(),
            })
        }
    }

    /// # Errors
    /// Retains changed entries and nonempty directories; reports partial cleanup.
    fn remove_at(&self, parent: &File, name: &OsStr, path: &Path) -> Result<(), Error> {
        let current = rustix::fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|error| Error::filesystem("recheck source", path, error))?;
        Self::check(&self.metadata, &current, path)?;
        let directory = FileType::from_raw_mode(current.st_mode) == FileType::Directory;
        if directory {
            let descriptor = rustix::fs::openat(
                parent,
                name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                rustix::fs::Mode::empty(),
            )
            .map_err(|error| Error::filesystem("open source directory for cleanup", path, error))?;
            let source = File::from(descriptor);
            let opened = rustix::fs::fstat(&source)
                .map_err(|error| Error::filesystem("inspect cleanup directory", path, error))?;
            Self::check(&self.metadata, &opened, path)?;
            for child in &self.children {
                child
                    .copied
                    .remove_at(&source, &child.name, &path.join(&child.name))?;
            }
            // Removing our children changes directory timestamps. Recheck identity, not timestamps.
            let current = rustix::fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|error| Error::filesystem("recheck cleanup directory", path, error))?;
            if !Self::same_identity(&self.metadata, &current) {
                return Err(Error::SourceChanged {
                    path: path.to_owned(),
                });
            }
        }
        // stat→unlink is not atomic with external writers; no cross-filesystem snapshot is promised.
        // rmdir, unlike recursive deletion, cannot delete an uncopied late child.
        rustix::fs::unlinkat(
            parent,
            name,
            if directory {
                AtFlags::REMOVEDIR
            } else {
                AtFlags::empty()
            },
        )
        .map_err(|error| Error::filesystem("remove copied source", path, error))
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
struct Staging {
    directory: tempfile::TempDir,
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
impl Staging {
    /// # Errors
    /// Reports an unwritable or unavailable destination directory.
    fn new(destination: &Path) -> Result<Self, Error> {
        tempfile::Builder::new()
            .prefix(".gds-transfer-")
            .tempdir_in(destination)
            .map(|directory| Self { directory })
            .map_err(|error| Error::filesystem("create staging directory", destination, error))
    }
    fn payload(&self) -> PathBuf {
        self.directory.path().join("entry")
    }

    fn keep_path(self) -> PathBuf {
        self.directory.keep()
    }

    #[cfg(target_os = "linux")]
    fn preserve_after_rollback_failure(
        self,
        destination: &Path,
        conflict: Error,
        rollback_error: io::Error,
    ) -> Error {
        let kept = self.keep_path();
        tracing::error!(
            staged = %kept.display(),
            destination = %destination.display(),
            %rollback_error,
            "could not swap back concurrently modified destination after replacement conflict; preserving staged copy"
        );
        Error::StagingCleanup {
            path: kept,
            source: rollback_error,
            operation: Some(Box::new(conflict)),
        }
    }

    /// # Errors
    /// Reports staging directory cleanup failures after an otherwise successful commit.
    fn finish_ok(self) -> Result<(), Error> {
        let path = self.directory.path().to_owned();
        self.directory
            .close()
            .map_err(|source| Error::StagingCleanup {
                path,
                source,
                operation: None,
            })
    }

    /// Cleans up staging after a failed operation, retaining both errors if cleanup also fails.
    fn finish_err(self, error: Error) -> Error {
        let path = self.directory.path().to_owned();
        match Self::make_removable(&path).and_then(|()| self.directory.close()) {
            Ok(()) => error,
            Err(source) => Error::StagingCleanup {
                path,
                source,
                operation: Some(Box::new(error)),
            },
        }
    }

    /// # Errors
    /// Reports failures to make this private staging tree removable; never follows copied links.
    fn make_removable(path: &Path) -> io::Result<()> {
        let metadata = fs::symlink_metadata(path)?;
        if metadata.is_dir() {
            fs::set_permissions(
                path,
                fs::Permissions::from_mode(metadata.permissions().mode() | 0o700),
            )?;
            for entry in fs::read_dir(path)? {
                Self::make_removable(&entry?.path())?;
            }
        }
        Ok(())
    }
}

/// Directories retained for external viewers until Files drains its process tasks.
#[derive(Clone, Debug, Default)]
pub(crate) struct PreviewSession(Arc<Mutex<Vec<PathBuf>>>);

/// Managed, private (`0o700`), read-only (`0o400`) cache for remote files opened via desktop
/// handlers under `$XDG_CACHE_HOME/gds/files/remote-preview/<random-id>/<filename>`.
#[derive(Clone, Debug)]
pub(crate) struct RemotePreviewStore {
    session: PreviewSession,
    root: PathBuf,
}

/// Owned per-open preview directory. Dropping before [`Self::seal_and_register`] removes the
/// directory automatically so failed or cancelled downloads never leave stale copies behind.
pub(crate) struct PreviewDir {
    session: PreviewSession,
    dir: PathBuf,
    retained: bool,
}

impl PreviewDir {
    pub(crate) fn path(&self) -> &Path {
        &self.dir
    }

    /// Mark the downloaded regular file read-only (`0o400` on Unix) so edits are not silently lost
    /// in an un-synced cache file, and register its parent directory for cleanup on normal app exit.
    ///
    /// # Errors
    /// Rejects symlinks or non-regular targets and reports permission failures.
    pub(crate) fn seal_and_register(mut self, file_path: &Path) -> io::Result<PathBuf> {
        if file_path.parent() != Some(self.dir.as_path()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "preview file is outside its allocated preview directory",
            ));
        }
        let meta = std::fs::symlink_metadata(file_path)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "downloaded remote preview is not a regular file",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(file_path, std::fs::Permissions::from_mode(0o400))?;
        }
        #[cfg(not(unix))]
        {
            let mut perms = meta.permissions();
            perms.set_readonly(true);
            std::fs::set_permissions(file_path, perms)?;
        }
        self.retained = true;
        {
            let mut tracked = self
                .session
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            tracked.push(self.dir.clone());
        }
        Ok(file_path.to_path_buf())
    }

    /// Immediately remove this preview directory (for cancelled or failed downloads).
    ///
    /// # Errors
    /// Reports directory cleanup errors other than `NotFound`.
    pub(crate) fn cleanup(mut self) -> io::Result<()> {
        self.retained = true;
        remove_preview_tree(&self.dir)
    }
}

impl Drop for PreviewDir {
    fn drop(&mut self) {
        if !self.retained {
            let _ = remove_preview_tree(&self.dir);
        }
    }
}

impl PreviewSession {
    /// Resolve the default `$XDG_CACHE_HOME/gds/files/remote-preview` store location.
    ///
    /// # Errors
    /// Returns [`io::ErrorKind::NotFound`] when the user cache directory cannot be determined.
    pub(crate) fn store(&self) -> io::Result<RemotePreviewStore> {
        let base = directories::BaseDirs::new().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "cannot resolve XDG cache directory for remote previews",
            )
        })?;
        Ok(self.with_root(
            base.cache_dir()
                .join("gds")
                .join("files")
                .join("remote-preview"),
        ))
    }

    pub(crate) fn with_root(&self, root: PathBuf) -> RemotePreviewStore {
        RemotePreviewStore {
            root,
            session: self.clone(),
        }
    }
}

impl RemotePreviewStore {
    /// Ensure the private root directory exists with `0o700` permissions, verified ownership, and
    /// no symlink components at the root, then allocate a randomized `0o700` per-open subdirectory.
    ///
    /// Must run on a supervised blocking worker (never on the UI thread).
    ///
    /// # Errors
    /// Reports directory creation, permission, ownership, or symlink-validation failures.
    pub(crate) fn allocate(&self) -> io::Result<PreviewDir> {
        ensure_private_preview_root(&self.root)?;
        let prefix = format!("p{}-", std::process::id());
        let tempdir = tempfile::Builder::new()
            .prefix(&prefix)
            .rand_bytes(12)
            .tempdir_in(&self.root)?;
        let dir = tempdir.keep();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(PreviewDir {
            session: self.session.clone(),
            dir,
            retained: false,
        })
    }

    /// Remove stale subdirectories left in this store by dead/crashed processes.
    ///
    /// # Errors
    /// Reports root validation or directory enumeration failures.
    pub(crate) fn sweep_stale(&self) -> io::Result<usize> {
        match std::fs::symlink_metadata(&self.root) {
            Ok(meta) => {
                verify_private_preview_root_metadata(&self.root, &meta)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        }
        let tracked: HashSet<PathBuf> = {
            self.session
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .cloned()
                .collect()
        };
        let current_pid = std::process::id();
        let mut removed = 0usize;
        for entry in std::fs::read_dir(&self.root)? {
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            if tracked.contains(&path) {
                continue;
            }
            let name = entry.file_name();
            if let Some(pid) = parse_preview_dir_pid(&name.to_string_lossy())
                && (pid == current_pid || process_is_alive(pid))
            {
                continue;
            }
            if remove_preview_tree(&path).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }
}

impl PreviewSession {
    /// Spawn a background startup sweep that cleans up stale preview subdirectories left behind
    /// by prior crashed sessions without disturbing live sibling processes.
    pub(crate) fn spawn_startup_sweep(&self, tasks: &gds::service::task_manager::Scope) {
        let session = self.clone();
        drop(
            tasks.spawn_blocking_named("Sweep stale remote previews", move || {
                let store = match session.store() {
                    Ok(store) => store,
                    Err(error) => {
                        tracing::debug!(%error, "skipping remote preview startup sweep");
                        return;
                    }
                };
                if let Err(error) = store.sweep_stale() {
                    tracing::warn!(%error, "failed to sweep stale remote preview cache");
                }
            }),
        );
    }

    /// Remove all preview directories created during this process session (called on normal exit).
    pub(crate) fn cleanup(&self) {
        let dirs: Vec<PathBuf> = {
            let mut tracked = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::take(&mut *tracked)
        };
        for dir in dirs {
            if let Err(error) = remove_preview_tree(&dir) {
                tracing::debug!(path = %dir.display(), %error, "could not remove session remote preview");
            }
        }
    }
}

fn ensure_private_preview_root(root: &Path) -> io::Result<()> {
    if let Some(parent) = root.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        match std::fs::DirBuilder::new().mode(0o700).create(root) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let meta = std::fs::symlink_metadata(root)?;
        verify_private_preview_root_metadata(root, &meta)?;
        if (meta.permissions().mode() & 0o777) != 0o700 {
            std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700))?;
            let recheck = std::fs::symlink_metadata(root)?;
            verify_private_preview_root_metadata(root, &recheck)?;
            if (recheck.permissions().mode() & 0o777) != 0o700 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "remote preview cache root could not be restricted to mode 0700",
                ));
            }
        }
    }
    #[cfg(not(unix))]
    {
        match std::fs::create_dir(root) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let meta = std::fs::symlink_metadata(root)?;
        verify_private_preview_root_metadata(root, &meta)?;
    }
    Ok(())
}

fn verify_private_preview_root_metadata(root: &Path, meta: &std::fs::Metadata) -> io::Result<()> {
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "remote preview cache root must be a real directory, not a symlink or file: {}",
                root.display()
            ),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let expected_uid = nix::unistd::geteuid().as_raw();
        if meta.uid() != expected_uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "remote preview cache root is not owned by the current user: {}",
                    root.display()
                ),
            ));
        }
    }
    Ok(())
}

fn parse_preview_dir_pid(name: &str) -> Option<u32> {
    let rest = name.strip_prefix('p')?;
    let (pid_text, _) = rest.split_once('-')?;
    pid_text.parse::<u32>().ok().filter(|pid| *pid > 0)
}

fn process_is_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let Ok(raw) = i32::try_from(pid) else {
            return false;
        };
        if raw <= 0 {
            return false;
        }
        match nix::sys::signal::kill(nix::unistd::Pid::from_raw(raw), None) {
            Ok(()) | Err(nix::errno::Errno::EPERM) => true,
            Err(_) => false,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

fn remove_preview_tree(path: &Path) -> io::Result<()> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        };
    }
    make_preview_tree_removable(path)?;
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn make_preview_tree_removable(path: &Path) -> io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.is_dir() && !meta.file_type().is_symlink() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = meta.permissions().mode();
            if (mode & 0o700) != 0o700 {
                let _ =
                    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode | 0o700));
            }
        }
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            make_preview_tree_removable(&entry.path())?;
        }
    }
    Ok(())
}

#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
mod tests;
