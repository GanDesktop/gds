//! Atomic destination verification, rename/exchange commit, and same-device move execution.

use std::{
    fs::{self, File},
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

use rustix::{
    fs::{CWD, RenameFlags},
    io::Errno,
};

use super::super::snapshot::Snapshot;
use super::{
    CollisionPolicy, CommitDisposition, CommittedDestination, Error, Item, Mode, TransferOutcome,
    batch::resolve_source_parent,
    copy::{Copied, Node},
    staging::Staging,
};

#[derive(Debug)]
pub(super) enum CommitError {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DestinationCheck {
    Absent,
    SameInode,
    ReplaceVerified(Snapshot),
}

pub(super) struct Prepared {
    pub(super) source: PathBuf,
    pub(super) destination: PathBuf,
    pub(super) directory: PathBuf,
    metadata: fs::Metadata,
}

impl Prepared {
    /// # Errors
    /// Reports unavailable paths, unsupported entries and a resolved destination within the source.
    pub(super) fn new(item: &Item) -> Result<Self, Error> {
        let (source, metadata) = resolve_source_parent(&item.source)?;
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
    pub(super) fn rename_exchange(left: &Path, right: &Path) -> Result<(), Errno> {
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

    pub(super) fn commit_staged_payload_with(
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
    pub(super) fn remove_source(&self, copied: &Copied) -> Result<(), Error> {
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

impl Item {
    /// Execute one transfer item, returning a mutually exclusive [`TransferOutcome`].
    pub(super) fn transfer(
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

    pub(super) fn try_same_device_move_with(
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

#[derive(Debug)]
pub(super) enum SameDeviceMove {
    Finished(TransferOutcome),
    CrossDevice,
}
