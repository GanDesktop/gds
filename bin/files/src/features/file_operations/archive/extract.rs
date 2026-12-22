//! Async extraction job orchestration wrapping `gds::service::archive`.

use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fmt, fs,
    path::{Component, Path, PathBuf},
    sync::mpsc as std_mpsc,
};

use gds::service::{
    archive::{
        ArchiveCache, ArchiveFormat, ArchivePath, ConflictPolicy, Error as ArchiveError,
        ExtractConflict, ExtractConflictDecision, ExtractConflictKind, ExtractOptions, Progress,
        detect_format, extract_all, extract_all_with_conflicts, extract_entries,
        extract_entries_with_conflicts,
    },
    task_manager::Scope,
};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use super::super::{
    paste::{
        ChildCount, ConflictAction, ConflictKind, ConflictResolution, EntryInfo, EntryKind,
        PasteConflict, TransferTask,
    },
    transfer,
};
use super::naming::{plan_extract_here, unique_child_path};

/// Cap direct-child counting when building directory conflict summaries so large folders stay fast.
const CONFLICT_DIR_ITEM_LIMIT: u32 = 1_000;

/// Interactive conflict prompt emitted by the blocking archive extractor for UI resolution.
pub(crate) struct ArchiveConflictPrompt {
    pub conflict: PasteConflict,
    pub reply: std_mpsc::SyncSender<Option<ConflictResolution>>,
}

/// Selection scope for an extraction request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ExtractScope {
    All,
    Selected {
        entries: Vec<ArchivePath>,
        strip_prefix: Option<ArchivePath>,
    },
}

/// Destination mode for an extraction request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ExtractDestination {
    Here,
    Directory(PathBuf),
}

/// Full specification of an archive extraction job.
#[derive(Clone)]
pub(crate) struct ExtractRequest {
    pub archive_path: PathBuf,
    pub scope: ExtractScope,
    pub destination: ExtractDestination,
    pub password: Option<String>,
    pub conflict: ConflictPolicy,
}

impl fmt::Debug for ExtractRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExtractRequest")
            .field("archive_path", &self.archive_path)
            .field("scope", &self.scope)
            .field("destination", &self.destination)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("conflict", &self.conflict)
            .finish()
    }
}

/// Summary returned when an extraction job finishes cleanly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExtractCompleted {
    pub destination_dir: PathBuf,
    pub created_subfolder: bool,
    pub extracted: Vec<PathBuf>,
    pub skipped: Vec<ArchivePath>,
    pub reveal_paths: Vec<PathBuf>,
}

/// Mutually exclusive result of [`run_extract`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ExtractOutcome {
    Completed(ExtractCompleted),
    PasswordRequired,
    WrongPassword,
    Cancelled,
    Failed(String),
}

struct PreparedDestination {
    destination_dir: PathBuf,
    created_subfolder: bool,
}

/// Runs an archive extraction job on `scope`'s blocking pool with smart "Extract Here"
/// planning, password resolution via `cache`, empty auto-subfolder cleanup on failure or
/// cancellation, and top-level `reveal_paths` computation for UI highlighting.
#[cfg(test)]
pub(crate) async fn run_extract(
    scope: Scope,
    cache: ArchiveCache,
    request: ExtractRequest,
    cancel: CancellationToken,
    progress: watch::Sender<Progress>,
) -> ExtractOutcome {
    run_extract_interactive(scope, cache, request, cancel, progress, None).await
}

/// Runs an archive extraction job like `run_extract`, forwarding target collisions to `conflicts`
/// when provided so the UI can display the conflict resolution dialog and honor "Apply to all".
pub(crate) async fn run_extract_interactive(
    scope: Scope,
    cache: ArchiveCache,
    request: ExtractRequest,
    cancel: CancellationToken,
    progress: watch::Sender<Progress>,
    conflicts: Option<mpsc::UnboundedSender<ArchiveConflictPrompt>>,
) -> ExtractOutcome {
    if cancel.is_cancelled() {
        return ExtractOutcome::Cancelled;
    }

    let password = request
        .password
        .filter(|p| !p.is_empty())
        .or_else(|| cache.password(&request.archive_path));

    if let ExtractScope::Selected { entries, .. } = &request.scope
        && entries.is_empty()
    {
        return handle_empty_selection(scope, request.archive_path, request.destination, cancel)
            .await;
    }

    let prepared = match prepare_destination(
        &scope,
        cache,
        request.archive_path.clone(),
        request.destination,
        password.clone(),
        cancel.clone(),
    )
    .await
    {
        Ok(prepared) => prepared,
        Err(outcome) => return outcome,
    };

    let archive_path = request.archive_path;
    let extract_scope = request.scope;
    let conflict = request.conflict;
    let destination_dir = prepared.destination_dir;
    let created_subfolder = prepared.created_subfolder;

    let task = scope.spawn_blocking_named("Extract archive", move || {
        let (entries_filter, strip_prefix) = match extract_scope {
            ExtractScope::All => (None, None),
            ExtractScope::Selected {
                entries,
                strip_prefix,
            } => (Some(entries), strip_prefix),
        };
        let options = ExtractOptions {
            password,
            strip_prefix,
            conflict,
            ..ExtractOptions::default()
        };
        let result = match conflicts {
            Some(conflict_tx) => {
                let is_streaming_tar =
                    detect_format(&archive_path)
                        .ok()
                        .flatten()
                        .is_some_and(|format| {
                            matches!(
                                format,
                                ArchiveFormat::Tar
                                    | ArchiveFormat::TarGz
                                    | ArchiveFormat::TarBz2
                                    | ArchiveFormat::TarXz
                                    | ArchiveFormat::TarZst
                            )
                        });
                let mut bridge = ConflictBridge::new(
                    archive_path.clone(),
                    destination_dir.clone(),
                    is_streaming_tar,
                    conflict_tx,
                );
                let mut resolver = |c: &ExtractConflict| bridge.resolve(c, &cancel);
                match entries_filter {
                    None => extract_all_with_conflicts(
                        &archive_path,
                        &destination_dir,
                        &options,
                        &cancel,
                        Some(&progress),
                        &mut resolver,
                    ),
                    Some(entries) => extract_entries_with_conflicts(
                        &archive_path,
                        &entries,
                        &destination_dir,
                        &options,
                        &cancel,
                        Some(&progress),
                        &mut resolver,
                    ),
                }
            }
            None => match entries_filter {
                None => extract_all(
                    &archive_path,
                    &destination_dir,
                    &options,
                    &cancel,
                    Some(&progress),
                ),
                Some(entries) => extract_entries(
                    &archive_path,
                    &entries,
                    &destination_dir,
                    &options,
                    &cancel,
                    Some(&progress),
                ),
            },
        };

        match result {
            Ok(report) if report.cancelled => {
                cleanup_empty_subfolder(&destination_dir, created_subfolder);
                ExtractOutcome::Cancelled
            }
            Ok(report) => {
                let reveal_paths =
                    compute_reveal_paths(&destination_dir, created_subfolder, &report.extracted);
                ExtractOutcome::Completed(ExtractCompleted {
                    destination_dir,
                    created_subfolder,
                    extracted: report.extracted,
                    skipped: report.skipped,
                    reveal_paths,
                })
            }
            Err(err) => {
                cleanup_empty_subfolder(&destination_dir, created_subfolder);
                map_archive_error(err)
            }
        }
    });

    match task.await {
        Ok(outcome) => outcome,
        Err(err) => ExtractOutcome::Failed(err.to_string()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileAllPolicy {
    Replace,
    Skip,
    AutoRename,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DirAllPolicy {
    Merge,
    Skip,
    AutoRename,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MismatchAllPolicy {
    Skip,
    AutoRename,
}

struct ConflictBridge {
    archive_path: PathBuf,
    destination_dir: PathBuf,
    is_streaming_tar: bool,
    tx: mpsc::UnboundedSender<ArchiveConflictPrompt>,
    file_all: Option<FileAllPolicy>,
    dir_all: Option<DirAllPolicy>,
    mismatch_all: Option<MismatchAllPolicy>,
}

impl ConflictBridge {
    fn new(
        archive_path: PathBuf,
        destination_dir: PathBuf,
        is_streaming_tar: bool,
        tx: mpsc::UnboundedSender<ArchiveConflictPrompt>,
    ) -> Self {
        Self {
            archive_path,
            destination_dir,
            is_streaming_tar,
            tx,
            file_all: None,
            dir_all: None,
            mismatch_all: None,
        }
    }

    fn cached_decision(&self, kind: ExtractConflictKind) -> Option<ExtractConflictDecision> {
        match kind {
            ExtractConflictKind::FileIntoFile => match self.file_all? {
                FileAllPolicy::Replace => Some(ExtractConflictDecision::Overwrite),
                FileAllPolicy::Skip => Some(ExtractConflictDecision::Skip),
                FileAllPolicy::AutoRename => Some(ExtractConflictDecision::AutoRename),
            },
            ExtractConflictKind::DirectoryIntoDirectory => match self.dir_all? {
                DirAllPolicy::Merge => Some(ExtractConflictDecision::Merge),
                DirAllPolicy::Skip => Some(ExtractConflictDecision::Skip),
                DirAllPolicy::AutoRename => Some(ExtractConflictDecision::AutoRename),
            },
            ExtractConflictKind::TypeMismatch => match self.mismatch_all? {
                MismatchAllPolicy::Skip => Some(ExtractConflictDecision::Skip),
                MismatchAllPolicy::AutoRename => Some(ExtractConflictDecision::AutoRename),
            },
        }
    }

    fn resolve(
        &mut self,
        conflict: &ExtractConflict,
        cancel: &CancellationToken,
    ) -> ExtractConflictDecision {
        if cancel.is_cancelled() {
            return ExtractConflictDecision::Abort;
        }
        if let Some(decision) = self.cached_decision(conflict.kind) {
            return decision;
        }

        let paste_conflict = self.build_paste_conflict(conflict);
        let (reply_tx, reply_rx) = std_mpsc::sync_channel(1);
        if self
            .tx
            .send(ArchiveConflictPrompt {
                conflict: paste_conflict,
                reply: reply_tx,
            })
            .is_err()
        {
            return ExtractConflictDecision::Abort;
        }

        let Ok(Some(resolution)) = reply_rx.recv() else {
            return ExtractConflictDecision::Abort;
        };
        if cancel.is_cancelled() {
            return ExtractConflictDecision::Abort;
        }
        self.apply_resolution(conflict.kind, resolution)
    }

    fn apply_resolution(
        &mut self,
        kind: ExtractConflictKind,
        resolution: ConflictResolution,
    ) -> ExtractConflictDecision {
        match resolution.action {
            ConflictAction::Replace => {
                if resolution.apply_to_all && kind == ExtractConflictKind::FileIntoFile {
                    self.file_all = Some(FileAllPolicy::Replace);
                }
                ExtractConflictDecision::Overwrite
            }
            ConflictAction::Merge => {
                if resolution.apply_to_all && kind == ExtractConflictKind::DirectoryIntoDirectory {
                    self.dir_all = Some(DirAllPolicy::Merge);
                }
                ExtractConflictDecision::Merge
            }
            ConflictAction::Skip => {
                if resolution.apply_to_all {
                    match kind {
                        ExtractConflictKind::FileIntoFile => {
                            self.file_all = Some(FileAllPolicy::Skip);
                        }
                        ExtractConflictKind::DirectoryIntoDirectory => {
                            self.dir_all = Some(DirAllPolicy::Skip);
                        }
                        ExtractConflictKind::TypeMismatch => {
                            self.mismatch_all = Some(MismatchAllPolicy::Skip);
                        }
                    }
                }
                ExtractConflictDecision::Skip
            }
            ConflictAction::Rename(name) => {
                if resolution.apply_to_all {
                    match kind {
                        ExtractConflictKind::FileIntoFile => {
                            self.file_all = Some(FileAllPolicy::AutoRename);
                        }
                        ExtractConflictKind::DirectoryIntoDirectory => {
                            self.dir_all = Some(DirAllPolicy::AutoRename);
                        }
                        ExtractConflictKind::TypeMismatch => {
                            self.mismatch_all = Some(MismatchAllPolicy::AutoRename);
                        }
                    }
                    ExtractConflictDecision::AutoRename
                } else {
                    ExtractConflictDecision::Rename(name)
                }
            }
        }
    }

    fn build_paste_conflict(&self, conflict: &ExtractConflict) -> PasteConflict {
        let parent_dir = conflict
            .target_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(&self.destination_dir);
        let source_name = conflict
            .inner_path
            .file_name()
            .map(OsString::from)
            .or_else(|| conflict.target_path.file_name().map(OsStr::to_os_string))
            .unwrap_or_default();
        let target_name = conflict
            .target_path
            .file_name()
            .map(OsStr::to_os_string)
            .unwrap_or_else(|| source_name.clone());
        let source_path = self.archive_path.join(conflict.inner_path.as_str());
        let source_kind = if conflict.incoming_is_dir {
            EntryKind::Directory
        } else if conflict.incoming_is_symlink {
            EntryKind::SymbolicLink
        } else {
            EntryKind::File
        };
        let suggestion = unique_child_path(parent_dir, &target_name)
            .file_name()
            .map(OsStr::to_os_string)
            .unwrap_or_else(|| target_name.clone());
        let relative_dir = parent_dir
            .strip_prefix(&self.destination_dir)
            .ok()
            .filter(|rel| !rel.as_os_str().is_empty())
            .map(Path::to_path_buf);
        let mut occupied_names = list_sibling_names(parent_dir);
        occupied_names.insert(target_name.clone());
        let has_more_conflicts_possible = conflict.remaining_entries > 0
            || self.is_streaming_tar
            || conflict.kind == ExtractConflictKind::DirectoryIntoDirectory;
        let kind = match conflict.kind {
            ExtractConflictKind::FileIntoFile => ConflictKind::FileIntoFile,
            ExtractConflictKind::DirectoryIntoDirectory => ConflictKind::DirectoryIntoDirectory,
            ExtractConflictKind::TypeMismatch => ConflictKind::TypeMismatch,
        };

        PasteConflict {
            task: TransferTask {
                source: source_path.clone(),
                destination_dir: parent_dir.to_path_buf(),
                target_name,
                policy: transfer::CollisionPolicy::Fail,
                root_source: self.archive_path.clone(),
            },
            kind,
            source: EntryInfo {
                path: source_path,
                name: source_name,
                kind: source_kind,
                size: conflict.incoming_size,
                items: None,
                modified: conflict.incoming_modified,
                snapshot: None,
            },
            existing: inspect_existing_info(&conflict.target_path),
            suggestion,
            relative_dir,
            occupied_names,
            remaining_after_current: conflict.remaining_entries,
            has_more_conflicts_possible,
        }
    }
}

fn inspect_existing_info(path: &Path) -> EntryInfo {
    let name = path
        .file_name()
        .map_or_else(|| path.as_os_str().to_owned(), OsString::from);
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return EntryInfo {
            path: path.to_path_buf(),
            name,
            kind: EntryKind::Unknown,
            size: None,
            items: None,
            modified: None,
            snapshot: None,
        };
    };
    let kind = EntryKind::from(metadata.file_type());
    let (size, items) = match kind {
        EntryKind::Directory => (
            None,
            ChildCount::from_path_with_limit(path, CONFLICT_DIR_ITEM_LIMIT),
        ),
        EntryKind::File | EntryKind::SymbolicLink | EntryKind::Other | EntryKind::Unknown => {
            (Some(metadata.len()), None)
        }
    };
    EntryInfo {
        path: path.to_path_buf(),
        name,
        kind,
        size,
        items,
        modified: metadata.modified().ok(),
        snapshot: None,
    }
}

fn list_sibling_names(dir: &Path) -> HashSet<OsString> {
    let Ok(entries) = fs::read_dir(dir) else {
        return HashSet::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.file_name())
        .collect()
}

async fn handle_empty_selection(
    scope: Scope,
    archive_path: PathBuf,
    destination: ExtractDestination,
    cancel: CancellationToken,
) -> ExtractOutcome {
    let task = scope.spawn_blocking_named("Validate extraction destination", move || {
        if cancel.is_cancelled() {
            return ExtractOutcome::Cancelled;
        }
        let target_dir = match destination {
            ExtractDestination::Here => archive_parent_dir(&archive_path),
            ExtractDestination::Directory(dir) => dir,
        };
        if let Err(outcome) = ensure_existing_dir(&target_dir) {
            return outcome;
        }
        ExtractOutcome::Completed(ExtractCompleted {
            destination_dir: target_dir,
            created_subfolder: false,
            extracted: Vec::new(),
            skipped: Vec::new(),
            reveal_paths: Vec::new(),
        })
    });
    match task.await {
        Ok(outcome) => outcome,
        Err(err) => ExtractOutcome::Failed(err.to_string()),
    }
}

async fn prepare_destination(
    scope: &Scope,
    cache: ArchiveCache,
    archive_path: PathBuf,
    destination: ExtractDestination,
    password: Option<String>,
    cancel: CancellationToken,
) -> Result<PreparedDestination, ExtractOutcome> {
    let task = scope.spawn_blocking_named("Plan archive extraction", move || match destination {
        ExtractDestination::Here => {
            let parent_dir = archive_parent_dir(&archive_path);
            ensure_existing_dir(&parent_dir)?;
            let index = cache
                .open_index(&archive_path, password.as_deref(), &cancel)
                .map_err(map_archive_error)?;
            let plan = plan_extract_here(&index, &parent_dir);
            if plan.create_subfolder {
                fs::create_dir(&plan.target_dir).map_err(|err| {
                    ExtractOutcome::Failed(format!(
                        "cannot create extraction folder {}: {err}",
                        plan.target_dir.display()
                    ))
                })?;
                if cancel.is_cancelled() {
                    cleanup_empty_subfolder(&plan.target_dir, true);
                    return Err(ExtractOutcome::Cancelled);
                }
            }
            Ok(PreparedDestination {
                destination_dir: plan.target_dir,
                created_subfolder: plan.create_subfolder,
            })
        }
        ExtractDestination::Directory(dir) => {
            ensure_existing_dir(&dir)?;
            if cancel.is_cancelled() {
                return Err(ExtractOutcome::Cancelled);
            }
            Ok(PreparedDestination {
                destination_dir: dir,
                created_subfolder: false,
            })
        }
    });

    match task.await {
        Ok(res) => res,
        Err(err) => Err(ExtractOutcome::Failed(err.to_string())),
    }
}

fn archive_parent_dir(archive_path: &Path) -> PathBuf {
    match archive_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

fn ensure_existing_dir(dir: &Path) -> Result<(), ExtractOutcome> {
    let meta = fs::metadata(dir).map_err(|err| {
        ExtractOutcome::Failed(format!(
            "destination directory {} is not accessible: {err}",
            dir.display()
        ))
    })?;
    if !meta.is_dir() {
        return Err(ExtractOutcome::Failed(format!(
            "destination is not a directory: {}",
            dir.display()
        )));
    }
    Ok(())
}

/// Removes `destination_dir` only if this job created it and it is still empty, guaranteeing
/// partial outputs are never deleted.
fn cleanup_empty_subfolder(destination_dir: &Path, created_subfolder: bool) {
    if created_subfolder {
        let _ = fs::remove_dir(destination_dir);
    }
}

fn compute_reveal_paths(
    destination_dir: &Path,
    created_subfolder: bool,
    extracted: &[PathBuf],
) -> Vec<PathBuf> {
    if created_subfolder {
        return vec![destination_dir.to_path_buf()];
    }
    let mut seen = HashSet::new();
    let mut reveal = Vec::new();
    for path in extracted {
        let Ok(rel) = path.strip_prefix(destination_dir) else {
            continue;
        };
        if let Some(Component::Normal(first)) = rel.components().next() {
            let child = destination_dir.join(first);
            if seen.insert(child.clone()) {
                reveal.push(child);
            }
        }
    }
    reveal
}

fn map_archive_error(err: ArchiveError) -> ExtractOutcome {
    match err {
        ArchiveError::PasswordRequired => ExtractOutcome::PasswordRequired,
        ArchiveError::WrongPassword => ExtractOutcome::WrongPassword,
        ArchiveError::Cancelled => ExtractOutcome::Cancelled,
        other => ExtractOutcome::Failed(other.to_string()),
    }
}
