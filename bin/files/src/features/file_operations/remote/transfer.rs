use super::{Error, Resource, resource::WriteStream};
use crate::features::file_operations::transfer::{CollisionPolicy, PlannedEntry, TransferOutcome};
use gds::service::remote::{Address, EntryKind};
use std::{
    collections::hash_map::RandomState,
    ffi::OsString,
    future::Future,
    hash::{BuildHasher, Hasher},
    path::{Path, PathBuf},
    pin::Pin,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

pub(crate) const DEFAULT_BUFFER_SIZE: usize =
    crate::entities::preferences::TransferPreferences::DEFAULT_REMOTE_BUFFER_KIB * 1024;
const REMOTE_CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug)]
pub(crate) struct CopyOptions {
    pub buffer_size: usize,
}

impl Default for CopyOptions {
    fn default() -> Self {
        Self {
            buffer_size: DEFAULT_BUFFER_SIZE,
        }
    }
}

static STAGING_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Default)]
pub(crate) struct Progress {
    pub bytes: u64,
    pub files: usize,
    pub current: String,
}

#[derive(Default)]
pub(crate) struct Report {
    pub completed: Vec<Resource>,
    pub undo: Vec<super::super::history::Step>,
    pub failures: Vec<(String, String)>,
    pub cancelled: bool,
}

pub(super) struct Work {
    pub(super) tasks: gds::service::task_manager::Scope,
    pub(super) cancel: CancellationToken,
    pub(super) updates: watch::Sender<Progress>,
    pub(super) progress: Progress,
    pub(super) buffer: Vec<u8>,
}

enum Reservation {
    New,
    Directory,
    File(WriteStream),
}

#[derive(Debug)]
pub(super) struct RootCommit {
    pub(super) undo: Vec<super::super::history::Step>,
    pub(super) post_error: Option<Error>,
}

/// Copy each root to an exclusive staging entry and publish without replacing targets.
pub(crate) async fn copy(
    tasks: gds::service::task_manager::Scope,
    sources: Vec<Resource>,
    destination: Resource,
    options: CopyOptions,
    cancel: CancellationToken,
    updates: watch::Sender<Progress>,
) -> Report {
    let mut work = Work {
        tasks,
        cancel,
        updates,
        progress: Progress::default(),
        buffer: vec![0; options.buffer_size.max(4096)],
    };
    let mut report = Report::default();
    for source in sources {
        if work.cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }
        match work.copy_root(&source, &destination).await {
            Ok(commit) => {
                report.undo.extend(commit.undo);
                if let Some(error) = commit.post_error {
                    report.failures.push((source.label(), error.to_string()));
                } else {
                    report.completed.push(source);
                }
            }
            Err(Error::Cancelled) => {
                report.cancelled = true;
                break;
            }
            Err(error) => {
                report.failures.push((source.label(), error.to_string()));
                if work.cancel.is_cancelled() {
                    report.cancelled = true;
                    break;
                }
            }
        }
    }
    report
}

/// Remove trees without following links. Completed roots remain reported after cancellation.
pub(crate) async fn delete(
    sources: Vec<Resource>,
    cancel: CancellationToken,
    updates: watch::Sender<Progress>,
) -> Report {
    let mut report = Report::default();
    for source in sources {
        match source.remove_tree(&cancel).await {
            Ok(()) => {
                report.completed.push(source);
                updates.send_replace(Progress {
                    files: report.completed.len(),
                    ..Default::default()
                });
            }
            Err(Error::Cancelled) => {
                report.cancelled = true;
                break;
            }
            Err(error) => report.failures.push((source.label(), error.to_string())),
        }
    }
    report
}

impl Work {
    /// Generate a unique staging leaf name purely in memory without touching local disk.
    fn staging_name(prefix: &str) -> String {
        let seq = STAGING_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(seq);
        hasher.write_u128(nanos);
        let nonce = hasher.finish();
        format!("{prefix}{nanos:016x}-{seq:04x}-{nonce:016x}")
    }

    /// Create an exclusive local staging directory on the blocking pool, owned by a
    /// `TempDir` guard so cancellation, future drops, or rejected commit workers still clean up.
    ///
    /// # Errors
    /// Reports task scheduling or directory creation failures.
    async fn create_local_staging(&self, directory: &Path) -> Result<tempfile::TempDir, Error> {
        let directory = directory.to_path_buf();
        self.tasks
            .spawn_blocking_named("Create download staging directory", move || {
                tempfile::Builder::new()
                    .prefix(".gds-download-")
                    .tempdir_in(&directory)
                    .map_err(Error::Io)
            })
            .await?
    }

    /// Explicitly close a local staging directory off the async runtime, surfacing cleanup errors
    /// alongside `operation`. If the task scope rejects the worker during shutdown, dropping the
    /// closure still triggers `TempDir::drop`.
    async fn close_local_staging(&self, staging_dir: tempfile::TempDir, operation: Error) -> Error {
        let path = staging_dir.path().to_path_buf();
        match self
            .tasks
            .spawn_blocking_named("Clean up download staging directory", move || {
                staging_dir.close()
            })
            .await
        {
            Ok(Ok(())) | Err(_) => operation,
            Ok(Err(cleanup)) => Error::LocalStagingCleanup {
                path,
                operation: Box::new(operation),
                cleanup,
            },
        }
    }

    /// Commit a staged local payload into `directory` under `target_name` with `policy` and
    /// explicitly close `staging_dir`.
    ///
    /// # Errors
    /// Reports transfer, commit worker scheduling, or staging cleanup failures.
    pub(super) async fn commit_local_staging(
        &self,
        staging_dir: tempfile::TempDir,
        staged_path: PathBuf,
        directory: &Path,
        target_name: &str,
        policy: CollisionPolicy,
    ) -> Result<RootCommit, Error> {
        let batch = match super::super::transfer::Batch::planned(
            super::super::transfer::Mode::Move,
            vec![PlannedEntry {
                source: staged_path,
                destination_dir: directory.to_path_buf(),
                target_name: OsString::from(target_name),
                policy,
            }],
        ) {
            Ok(batch) => batch,
            Err(error) => {
                return Err(self
                    .close_local_staging(staging_dir, Error::from(error))
                    .await);
            }
        };
        self.tasks
            .spawn_blocking_named(
                "Commit downloaded files",
                move || -> Result<RootCommit, Error> {
                    let result = batch.execute();
                    let mut undo = Vec::new();
                    let mut transfer_error = None;
                    for item in result.items {
                        match item.outcome {
                            TransferOutcome::Completed(committed) => {
                                if let Some(expected) = committed.snapshot {
                                    undo.push(super::super::history::Step::trash(
                                        item.destination,
                                        expected,
                                    ));
                                }
                            }
                            TransferOutcome::CommittedWithPostError { committed, error } => {
                                if let Some(expected) = committed.snapshot {
                                    undo.push(super::super::history::Step::trash(
                                        item.destination,
                                        expected,
                                    ));
                                }
                                transfer_error = Some(Error::Transfer(error));
                                break;
                            }
                            TransferOutcome::SameInodeNoop => {}
                            TransferOutcome::Failed(error) => {
                                transfer_error = Some(Error::Transfer(error));
                                break;
                            }
                        }
                    }
                    let staging_path = staging_dir.path().to_path_buf();
                    let cleanup = staging_dir.close();
                    match (transfer_error, cleanup) {
                        (None, Ok(())) => Ok(RootCommit {
                            undo,
                            post_error: None,
                        }),
                        (None, Err(cleanup)) => Ok(RootCommit {
                            undo,
                            post_error: Some(Error::Io(cleanup)),
                        }),
                        (Some(operation), Ok(())) if !undo.is_empty() => Ok(RootCommit {
                            undo,
                            post_error: Some(operation),
                        }),
                        (Some(operation), Err(cleanup)) if !undo.is_empty() => Ok(RootCommit {
                            undo,
                            post_error: Some(Error::LocalStagingCleanup {
                                path: staging_path,
                                operation: Box::new(operation),
                                cleanup,
                            }),
                        }),
                        (Some(operation), Ok(())) => Err(operation),
                        (Some(operation), Err(cleanup)) => Err(Error::LocalStagingCleanup {
                            path: staging_path,
                            operation: Box::new(operation),
                            cleanup,
                        }),
                    }
                },
            )
            .await?
    }

    /// # Errors
    /// Rejects self-nested copies and reports local or remote transfer failures.
    async fn copy_root(
        &mut self,
        source: &Resource,
        destination: &Resource,
    ) -> Result<RootCommit, Error> {
        let name = source.name()?;
        self.copy_entry(source, destination, &name, CollisionPolicy::Fail, false)
            .await
    }

    /// Copy one source entry into `destination` under `target_name`, using `local_policy` for local
    /// commits and `remote_replace` for user-approved remote file replacements.
    ///
    /// # Errors
    /// Rejects self-nested copies and reports local or remote transfer failures.
    pub(super) async fn copy_entry(
        &mut self,
        source: &Resource,
        destination: &Resource,
        target_name: &str,
        local_policy: CollisionPolicy,
        remote_replace: bool,
    ) -> Result<RootCommit, Error> {
        match destination {
            Resource::Local(directory) => {
                Address::validate_name(target_name, gds::service::remote::Protocol::Sftp)?;
                self.download_to_local(source, directory, target_name, local_policy)
                    .await
            }
            Resource::Remote { .. } => {
                let target = destination.child(target_name)?;
                if let (Some(source_address), Some(target_address)) =
                    (source.remote_address(), target.remote_address())
                    && target_address.is_same_or_descendant_of(source_address)
                {
                    return Err(Error::Unsupported("copying a directory into itself"));
                }
                self.upload_to_remote(source, &target, destination, remote_replace)
                    .await
                    .map(|()| RootCommit {
                        undo: Vec::new(),
                        post_error: None,
                    })
            }
            #[cfg(test)]
            Resource::MockRemote { .. } => {
                let target = destination.child(target_name)?;
                if let (Some(source_address), Some(target_address)) =
                    (source.remote_address(), target.remote_address())
                    && target_address.is_same_or_descendant_of(source_address)
                {
                    return Err(Error::Unsupported("copying a directory into itself"));
                }
                self.upload_to_remote(source, &target, destination, remote_replace)
                    .await
                    .map(|()| RootCommit {
                        undo: Vec::new(),
                        post_error: None,
                    })
            }
        }
    }

    /// # Errors
    /// Reports staging creation, download, atomic commit or cleanup failures.
    pub(super) async fn download_to_local(
        &mut self,
        source: &Resource,
        directory: &Path,
        name: &str,
        policy: CollisionPolicy,
    ) -> Result<RootCommit, Error> {
        if let Resource::Local(source) = source {
            // Canonicalize only the source parent so a leaf symlink is not followed
            // into its target directory (matching `transfer::check_into_self`).
            let canonical_source = match (source.parent(), source.file_name()) {
                (Some(parent), Some(leaf)) => {
                    let parent = if parent.as_os_str().is_empty() {
                        Path::new(".")
                    } else {
                        parent
                    };
                    tokio::fs::canonicalize(parent).await?.join(leaf)
                }
                _ => tokio::fs::canonicalize(source).await?,
            };
            let metadata = tokio::fs::symlink_metadata(&canonical_source).await?;
            if metadata.is_dir()
                && tokio::fs::canonicalize(directory)
                    .await?
                    .starts_with(&canonical_source)
            {
                return Err(Error::Unsupported("copying a directory into itself"));
            }
        }
        let staging_dir = self.create_local_staging(directory).await?;
        let staged_path = staging_dir.path().join(name);
        let staged = Resource::Local(staged_path.clone());
        let copy_result = match self.copy_tree(source, &staged, Reservation::New).await {
            Ok(()) if self.cancel.is_cancelled() => Err(Error::Cancelled),
            other => other,
        };
        if let Err(operation) = copy_result {
            return Err(self.close_local_staging(staging_dir, operation).await);
        }
        self.commit_local_staging(staging_dir, staged_path, directory, name, policy)
            .await
    }

    /// # Errors
    /// Reports remote staging, upload, atomic rename or cleanup failures.
    async fn upload_to_remote(
        &mut self,
        source: &Resource,
        target: &Resource,
        destination_dir: &Resource,
        replace: bool,
    ) -> Result<(), Error> {
        let staged = destination_dir.child(&Self::staging_name(".gds-upload-"))?;
        let stage = staged
            .remote_address()
            .cloned()
            .ok_or(Error::Unsupported("upload target must be remote"))?;
        let kind = source.kind().await?;
        if !matches!(kind, EntryKind::File | EntryKind::Directory) {
            return Err(Error::Unsupported("symbolic links and special files"));
        }
        let reserved = if kind == EntryKind::Directory {
            staged.mkdir().await?;
            Reservation::Directory
        } else {
            Reservation::File(staged.create_new().await?)
        };
        let result = self.copy_tree(source, &staged, reserved).await;
        let result = match result {
            Ok(()) if self.cancel.is_cancelled() => Err(Error::Cancelled),
            Ok(()) => staged.rename_to(target, replace).await,
            Err(error) => Err(error),
        };
        if let Err(operation) = result {
            let cleanup_cancel = self.tasks.token().child_token();
            let cleanup = match tokio::time::timeout(
                REMOTE_CLEANUP_TIMEOUT,
                staged.remove_tree(&cleanup_cancel),
            )
            .await
            {
                Ok(outcome) => outcome,
                Err(_) => {
                    cleanup_cancel.cancel();
                    Err(Error::Io(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "timed out removing remote staging entry",
                    )))
                }
            };
            return match cleanup {
                Ok(()) => Err(operation),
                Err(cleanup) => Err(Error::StagingCleanup {
                    stage,
                    operation: Box::new(operation),
                    cleanup: Box::new(cleanup),
                }),
            };
        }
        Ok(())
    }

    /// # Errors
    /// Propagates stream I/O, directory traversal and cancellation errors.
    fn copy_tree<'a>(
        &'a mut self,
        source: &'a Resource,
        target: &'a Resource,
        reserved: Reservation,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>> {
        Box::pin(async move {
            self.progress.current = source.label();
            self.updates.send_replace(self.progress.clone());
            let kind = match &reserved {
                Reservation::New => source.kind().await?,
                Reservation::Directory => EntryKind::Directory,
                Reservation::File(_) => EntryKind::File,
            };
            match kind {
                EntryKind::Directory => {
                    if self.cancel.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    if !matches!(reserved, Reservation::Directory) {
                        target.mkdir().await?;
                    }
                    for child in source.children().await? {
                        let target = target.child(&child.name()?)?;
                        self.copy_tree(&child, &target, Reservation::New).await?;
                    }
                }
                EntryKind::File => {
                    let mut output = match reserved {
                        Reservation::File(file) => file,
                        _ => target.create_new().await?,
                    };
                    let mut input = match source.open_read(&self.tasks).await {
                        Ok(file) => file,
                        Err(error) => {
                            let close = output.close().await;
                            return Err(error.combine_close(close));
                        }
                    };
                    let copied: Result<(), Error> = async {
                        loop {
                            let count = self
                                .cancel
                                .run_until_cancelled(input.read(&mut self.buffer))
                                .await
                                .ok_or(Error::Cancelled)??;
                            if count == 0 {
                                break;
                            }
                            self.cancel
                                .run_until_cancelled(output.write_all(&self.buffer[..count]))
                                .await
                                .ok_or(Error::Cancelled)??;
                            self.progress.bytes += count as u64;
                            self.updates.send_replace(self.progress.clone());
                        }
                        Ok(())
                    }
                    .await;
                    let read_closed = input.close().await;
                    let write_closed = output.close().await;
                    match copied {
                        Ok(()) => {
                            read_closed?;
                            write_closed?;
                        }
                        Err(error) => {
                            return Err(error
                                .combine_close(read_closed)
                                .combine_close(write_closed));
                        }
                    }
                    self.progress.files += 1;
                    self.updates.send_replace(self.progress.clone());
                }
                _ => return Err(Error::Unsupported("symbolic links and special files")),
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
