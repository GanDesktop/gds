//! Multi-pass paste state machine, conflict classification, folder merge expansion, and summary.
//!
//! Each planned transfer item carries its own destination directory, target leaf name, and
//! collision policy so directory merges can expand depth-first into the same queue without
//! blocking background copy loops on UI callbacks.

use std::{
    collections::{HashSet, VecDeque},
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use tokio_util::sync::CancellationToken;

use super::{history, names, snapshot::Snapshot, transfer};

/// Cap direct-child counting when building directory conflict summaries so large folders stay fast.
const CONFLICT_DIR_ITEM_LIMIT: usize = 1_000;

/// Entry kind captured via `symlink_metadata` (never following symlinks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EntryKind {
    File,
    Directory,
    Symlink,
    Other,
}

impl EntryKind {
    fn of(file_type: fs::FileType) -> Self {
        if file_type.is_symlink() {
            Self::Symlink
        } else if file_type.is_dir() {
            Self::Directory
        } else if file_type.is_file() {
            Self::File
        } else {
            Self::Other
        }
    }
}

/// Bounded direct-child count for a conflicting directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ChildItems {
    pub count: usize,
    pub truncated: bool,
}

/// Metadata snapshot shown side-by-side in the conflict resolution dialog, carrying the exact
/// `lstat` identity ([`Snapshot`]) so Replace approvals bind to the reviewed entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EntryInfo {
    pub path: PathBuf,
    pub name: OsString,
    pub kind: EntryKind,
    pub size: Option<u64>,
    pub items: Option<ChildItems>,
    pub modified: Option<SystemTime>,
    pub snapshot: Option<Snapshot>,
}

/// Structural classification of a name collision at the destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConflictKind {
    /// Both source and destination are real directories (not symlinks): supports Merge.
    DirectoryIntoDirectory,
    /// Both source and destination are non-directories (files or symlinks): supports Replace.
    FileIntoFile,
    /// One side is a real directory and the other is not: neither Merge nor Replace is allowed.
    TypeMismatch,
    /// Target collides with the source itself (e.g. user typed original name back) or another item
    /// already staged in the same batch: neither Merge nor Replace is allowed.
    SameEntry,
}

/// User action chosen for one conflict prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ConflictAction {
    /// Atomically overwrite the existing non-directory destination.
    Replace,
    /// Recursively merge the source directory into the existing destination directory.
    Merge,
    /// Transfer the source under a new leaf name.
    Rename(OsString),
    /// Skip this conflicting source and leave the existing destination untouched.
    Skip,
}

/// Decision returned by the conflict dialog, optionally applying to subsequent conflicts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConflictResolution {
    pub action: ConflictAction,
    pub apply_to_all: bool,
}

/// One concrete transfer item queued inside a [`PasteJob`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TransferTask {
    pub source: PathBuf,
    pub destination_dir: PathBuf,
    pub target_name: OsString,
    pub policy: transfer::CollisionPolicy,
    pub user_renamed: bool,
    pub expand_merge: bool,
    pub root_source: PathBuf,
}

/// The conflict to ask the user about, with metadata comparison, destination context, live
/// collision names, and a free-name suggestion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PasteConflict {
    pub task: TransferTask,
    pub kind: ConflictKind,
    pub source: EntryInfo,
    pub existing: EntryInfo,
    pub suggestion: OsString,
    /// Relative directory under the batch root destination (non-empty during nested folder merge).
    pub relative_dir: Option<PathBuf>,
    /// Names already occupied on disk or planned in `task.destination_dir`, for live rename checks.
    pub occupied_names: HashSet<OsString>,
    /// Number of queued items still waiting after this conflict.
    pub remaining_after_current: usize,
    pub has_more_conflicts_possible: bool,
}

impl PasteConflict {
    /// Display form of the conflicting leaf name, safe for dialog text.
    pub(crate) fn target_label(&self) -> String {
        self.task
            .target_name
            .to_string_lossy()
            .escape_debug()
            .to_string()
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

/// Pure domain state for one multi-pass paste/drop operation.
pub(crate) struct PasteJob {
    pub destination: PathBuf,
    pub mode: transfer::Mode,
    queue: VecDeque<TransferTask>,
    ready: Vec<TransferTask>,
    in_flight: Vec<TransferTask>,
    cleanup_dirs: Vec<PathBuf>,
    merged_root_sources: HashSet<PathBuf>,
    touched_dirs: Vec<PathBuf>,
    file_all: Option<FileAllPolicy>,
    dir_all: Option<DirAllPolicy>,
    mismatch_all: Option<MismatchAllPolicy>,
    succeeded: Vec<PathBuf>,
    cut_completed: Vec<PathBuf>,
    undo: Vec<history::Step>,
    committed: Vec<PathBuf>,
    failures: Vec<String>,
    skipped: usize,
    merged_dirs: usize,
    non_undoable: bool,
    cancelled: bool,
}

/// Background pre-flight result: execute ready transfers, complete with no remaining disk transfers
/// (e.g. all skipped or empty merged directories), prompt the user for one conflict, stop because
/// cancellation was requested, or stop on a filesystem inspection error.
pub(crate) enum Inspection {
    Ready(PasteJob),
    Done(PasteJob),
    Cancelled(PasteJob),
    Conflict {
        job: PasteJob,
        conflict: PasteConflict,
    },
    Failed {
        job: PasteJob,
        error: names::Error,
    },
}

/// Outcome of merging one completed transfer pass into a [`PasteJob`].
pub(crate) enum PassOutcome {
    Completed(PasteJob),
    RetryConflict(PasteJob),
}

/// Final result of one paste or transfer flow, merged across retried passes.
pub(crate) struct Summary {
    pub mode: transfer::Mode,
    pub succeeded: Vec<PathBuf>,
    #[cfg(test)]
    pub cut_completed: Vec<PathBuf>,
    pub undo: Vec<history::Step>,
    pub committed: Vec<PathBuf>,
    pub touched_dirs: Vec<PathBuf>,
    pub failures: Vec<String>,
    pub skipped: usize,
    pub merged_dirs: usize,
    pub non_undoable: bool,
    pub cancelled: bool,
    pub clipboard_error: Option<String>,
}

impl Summary {
    pub(crate) fn requires_history_reset(&self) -> bool {
        self.non_undoable || self.committed.len() > self.undo.len()
    }

    pub(crate) fn history_kind(&self) -> history::Kind {
        if self.mode == transfer::Mode::Move {
            history::Kind::Move
        } else {
            history::Kind::Copy
        }
    }
}

impl PasteJob {
    pub(crate) fn new(destination: PathBuf, mode: transfer::Mode, pending: Vec<PathBuf>) -> Self {
        let mut seen = HashSet::new();
        let queue = pending
            .into_iter()
            .filter(|path| seen.insert(path.clone()))
            .map(|source| {
                let target_name = source
                    .file_name()
                    .map_or_else(|| source.as_os_str().to_owned(), OsString::from);
                TransferTask {
                    root_source: source.clone(),
                    source,
                    destination_dir: destination.clone(),
                    target_name,
                    policy: transfer::CollisionPolicy::Fail,
                    user_renamed: false,
                    expand_merge: false,
                }
            })
            .collect();
        Self {
            destination,
            mode,
            queue,
            ready: Vec::new(),
            in_flight: Vec::new(),
            cleanup_dirs: Vec::new(),
            merged_root_sources: HashSet::new(),
            touched_dirs: Vec::new(),
            file_all: None,
            dir_all: None,
            mismatch_all: None,
            succeeded: Vec::new(),
            cut_completed: Vec::new(),
            undo: Vec::new(),
            committed: Vec::new(),
            failures: Vec::new(),
            skipped: 0,
            merged_dirs: 0,
            non_undoable: false,
            cancelled: false,
        }
    }

    /// True if at least one item has already written or failed on disk (in-memory merge expansion
    /// alone does not count as partial disk progress).
    pub(crate) fn has_disk_progress(&self) -> bool {
        !self.succeeded.is_empty() || !self.committed.is_empty() || !self.failures.is_empty()
    }

    /// True if any item has already completed or failed during earlier passes.
    pub(crate) fn has_recorded_outcomes(&self) -> bool {
        !self.succeeded.is_empty() || !self.failures.is_empty()
    }

    /// Root source paths whose move completed cleanly and can be cleared from a cut clipboard.
    pub(crate) fn completed_cut_paths(&self) -> Option<Vec<PathBuf>> {
        (!self.cut_completed.is_empty()).then(|| self.cut_completed.clone())
    }

    /// Discard all remaining unexecuted tasks (used when the user aborts a conflict dialog).
    pub(crate) fn abort_remaining(&mut self) {
        self.queue.clear();
        self.ready.clear();
    }

    /// Inspect queued items without cancellation (used in synchronous tests).
    #[cfg(test)]
    pub(crate) fn inspect(self) -> Inspection {
        self.inspect_cancellable(&CancellationToken::new())
    }

    /// Inspect queued items off the UI thread, auto-renaming same-directory copies, expanding
    /// approved folder merges, applying active batch policies, pausing on the first unresolved
    /// conflict, and honoring `cancel` between entries.
    pub(crate) fn inspect_cancellable(mut self, cancel: &CancellationToken) -> Inspection {
        while let Some(mut task) = self.queue.pop_front() {
            if cancel.is_cancelled() {
                self.cancelled = true;
                self.queue.clear();
                self.ready.clear();
                return Inspection::Cancelled(self);
            }
            if task.expand_merge {
                let dest_path = task.destination_dir.join(&task.target_name);
                if let Err(error) =
                    self.expand_merge(&task.source, &dest_path, &task.root_source, cancel)
                {
                    if cancel.is_cancelled() {
                        self.cancelled = true;
                        self.queue.clear();
                        self.ready.clear();
                        return Inspection::Cancelled(self);
                    }
                    return Inspection::Failed { job: self, error };
                }
                continue;
            }

            let is_same_path =
                match same_path(&task.source, &task.destination_dir, &task.target_name) {
                    Ok(same) => same,
                    Err(error) => return Inspection::Failed { job: self, error },
                };

            // Same-directory Copy automatically picks the next free numbered name without prompting.
            if is_same_path && self.mode == transfer::Mode::Copy && !task.user_renamed {
                let reserved = self.reserved_names_in(&task.destination_dir);
                match names::free_name(&task.destination_dir, &task.target_name, &reserved) {
                    Ok(free) => {
                        task.target_name = free;
                        self.ready.push(task);
                        continue;
                    }
                    Err(error) => return Inspection::Failed { job: self, error },
                }
            }

            // Same-directory Move is a silent no-op (leave the entry in place).
            if is_same_path && self.mode == transfer::Mode::Move && !task.user_renamed {
                self.skipped += 1;
                continue;
            }

            let planned_duplicate =
                self.ready_conflicts_with(&task.destination_dir, &task.target_name);
            let dest_path = task.destination_dir.join(&task.target_name);
            let dest_exists = match path_exists(&dest_path) {
                Ok(exists) => exists,
                Err(error) => return Inspection::Failed { job: self, error },
            };

            if !planned_duplicate && !dest_exists {
                self.ready.push(task);
                continue;
            }

            let source_info = match inspect_entry_info(&task.source) {
                Ok(info) => info,
                Err(error) => return Inspection::Failed { job: self, error },
            };

            // Refuse moving/copying/merging a directory into itself or any descendant before
            // prompting or expanding.
            if source_info.kind == EntryKind::Directory
                && let Err(error) = transfer::check_into_self(&task.source, &task.destination_dir)
            {
                let label = task
                    .source
                    .as_os_str()
                    .to_string_lossy()
                    .escape_debug()
                    .to_string();
                self.failures.push(format!("{label}: {error}"));
                continue;
            }

            let existing_info = if dest_exists {
                match inspect_entry_info(&dest_path) {
                    Ok(info) => info,
                    Err(error) => return Inspection::Failed { job: self, error },
                }
            } else {
                match self.ready_entry_info(&task.destination_dir, &task.target_name) {
                    Ok(info) => info,
                    Err(error) => return Inspection::Failed { job: self, error },
                }
            };

            let same_hard_link = self.mode == transfer::Mode::Move
                && source_info
                    .snapshot
                    .zip(existing_info.snapshot)
                    .is_some_and(|(src, dst)| src.same_inode(&dst));

            let kind = if is_same_path || planned_duplicate || same_hard_link {
                ConflictKind::SameEntry
            } else {
                match (source_info.kind, existing_info.kind) {
                    (EntryKind::Directory, EntryKind::Directory) => {
                        ConflictKind::DirectoryIntoDirectory
                    }
                    (EntryKind::Directory, _) | (_, EntryKind::Directory) => {
                        ConflictKind::TypeMismatch
                    }
                    _ => ConflictKind::FileIntoFile,
                }
            };

            // Honor any active "Apply to all" policy matching this conflict kind.
            match kind {
                ConflictKind::DirectoryIntoDirectory => match self.dir_all {
                    Some(DirAllPolicy::Merge) => {
                        if let Err(error) =
                            self.expand_merge(&task.source, &dest_path, &task.root_source, cancel)
                        {
                            if cancel.is_cancelled() {
                                self.cancelled = true;
                                self.queue.clear();
                                self.ready.clear();
                                return Inspection::Cancelled(self);
                            }
                            return Inspection::Failed { job: self, error };
                        }
                        continue;
                    }
                    Some(DirAllPolicy::Skip) => {
                        self.skipped += 1;
                        continue;
                    }
                    Some(DirAllPolicy::AutoRename) => {
                        let reserved = self.reserved_names_in(&task.destination_dir);
                        match names::free_name(&task.destination_dir, &task.target_name, &reserved)
                        {
                            Ok(free) => {
                                task.target_name = free;
                                task.policy = transfer::CollisionPolicy::Fail;
                                self.ready.push(task);
                                continue;
                            }
                            Err(error) => return Inspection::Failed { job: self, error },
                        }
                    }
                    None => {}
                },
                ConflictKind::FileIntoFile => match self.file_all {
                    Some(FileAllPolicy::Replace) => {
                        if let Some(expected) = existing_info.snapshot {
                            task.policy =
                                transfer::CollisionPolicy::ReplaceNonDirectory { expected };
                            self.ready.push(task);
                            continue;
                        }
                    }
                    Some(FileAllPolicy::Skip) => {
                        self.skipped += 1;
                        continue;
                    }
                    Some(FileAllPolicy::AutoRename) => {
                        let reserved = self.reserved_names_in(&task.destination_dir);
                        match names::free_name(&task.destination_dir, &task.target_name, &reserved)
                        {
                            Ok(free) => {
                                task.target_name = free;
                                task.policy = transfer::CollisionPolicy::Fail;
                                self.ready.push(task);
                                continue;
                            }
                            Err(error) => return Inspection::Failed { job: self, error },
                        }
                    }
                    None => {}
                },
                ConflictKind::TypeMismatch | ConflictKind::SameEntry => match self.mismatch_all {
                    Some(MismatchAllPolicy::Skip) => {
                        self.skipped += 1;
                        continue;
                    }
                    Some(MismatchAllPolicy::AutoRename) => {
                        let reserved = self.reserved_names_in(&task.destination_dir);
                        match names::free_name(&task.destination_dir, &task.target_name, &reserved)
                        {
                            Ok(free) => {
                                task.target_name = free;
                                task.policy = transfer::CollisionPolicy::Fail;
                                self.ready.push(task);
                                continue;
                            }
                            Err(error) => return Inspection::Failed { job: self, error },
                        }
                    }
                    None => {}
                },
            }

            let reserved = self.reserved_names_in(&task.destination_dir);
            let suggestion =
                match names::free_name(&task.destination_dir, &task.target_name, &reserved) {
                    Ok(suggestion) => suggestion,
                    Err(error) => return Inspection::Failed { job: self, error },
                };
            let mut occupied_names = list_directory_names(&task.destination_dir);
            occupied_names.extend(reserved);
            occupied_names.insert(task.target_name.clone());
            let relative_dir = task
                .destination_dir
                .strip_prefix(&self.destination)
                .ok()
                .filter(|rel| !rel.as_os_str().is_empty())
                .map(Path::to_path_buf);
            let remaining_after_current = self.queue.len();
            let has_more_conflicts_possible =
                remaining_after_current > 0 || kind == ConflictKind::DirectoryIntoDirectory;
            return Inspection::Conflict {
                job: self,
                conflict: PasteConflict {
                    task,
                    kind,
                    source: source_info,
                    existing: existing_info,
                    suggestion,
                    relative_dir,
                    occupied_names,
                    remaining_after_current,
                    has_more_conflicts_possible,
                },
            };
        }

        if self.ready.is_empty() {
            self.cleanup_merged_sources();
            Inspection::Done(self)
        } else {
            Inspection::Ready(self)
        }
    }

    /// Apply the user's choice for the paused conflict without performing blocking filesystem I/O.
    /// The next [`Self::inspect_cancellable`] pass runs off the UI thread to expand merges or
    /// re-check names.
    pub(crate) fn resolve_conflict(
        &mut self,
        conflict: PasteConflict,
        resolution: ConflictResolution,
    ) {
        let mut task = conflict.task;
        match resolution.action {
            ConflictAction::Replace
                if conflict.kind == ConflictKind::FileIntoFile
                    && let Some(expected) = conflict.existing.snapshot =>
            {
                task.policy = transfer::CollisionPolicy::ReplaceNonDirectory { expected };
                self.ready.push(task);
                if resolution.apply_to_all {
                    self.file_all = Some(FileAllPolicy::Replace);
                }
            }
            ConflictAction::Merge if conflict.kind == ConflictKind::DirectoryIntoDirectory => {
                task.expand_merge = true;
                self.queue.push_front(task);
                if resolution.apply_to_all {
                    self.dir_all = Some(DirAllPolicy::Merge);
                }
            }
            ConflictAction::Rename(name) => {
                task.target_name = name;
                task.policy = transfer::CollisionPolicy::Fail;
                task.user_renamed = true;
                task.expand_merge = false;
                self.queue.push_front(task);
                if resolution.apply_to_all {
                    match conflict.kind {
                        ConflictKind::FileIntoFile => {
                            self.file_all = Some(FileAllPolicy::AutoRename);
                        }
                        ConflictKind::DirectoryIntoDirectory => {
                            self.dir_all = Some(DirAllPolicy::AutoRename);
                        }
                        ConflictKind::TypeMismatch | ConflictKind::SameEntry => {
                            self.mismatch_all = Some(MismatchAllPolicy::AutoRename);
                        }
                    }
                }
            }
            ConflictAction::Skip => {
                self.skipped += 1;
                if resolution.apply_to_all {
                    match conflict.kind {
                        ConflictKind::FileIntoFile => {
                            self.file_all = Some(FileAllPolicy::Skip);
                        }
                        ConflictKind::DirectoryIntoDirectory => {
                            self.dir_all = Some(DirAllPolicy::Skip);
                        }
                        ConflictKind::TypeMismatch | ConflictKind::SameEntry => {
                            self.mismatch_all = Some(MismatchAllPolicy::Skip);
                        }
                    }
                }
            }
            // Defensive fallback if an inapplicable action or missing snapshot was supplied.
            ConflictAction::Replace | ConflictAction::Merge => {
                self.queue.push_front(task);
            }
        }
    }

    fn expand_merge(
        &mut self,
        source_dir: &Path,
        dest_dir: &Path,
        root_source: &Path,
        cancel: &CancellationToken,
    ) -> Result<(), names::Error> {
        let mut children: Vec<OsString> = Vec::new();
        let entries = fs::read_dir(source_dir).map_err(|source| names::Error::Filesystem {
            path: source_dir.to_owned(),
            source,
        })?;
        for entry in entries {
            if cancel.is_cancelled() {
                return Err(names::Error::Filesystem {
                    path: source_dir.to_owned(),
                    source: io::Error::new(io::ErrorKind::Interrupted, "operation cancelled"),
                });
            }
            let entry = entry.map_err(|source| names::Error::Filesystem {
                path: source_dir.to_owned(),
                source,
            })?;
            children.push(entry.file_name());
        }
        children.sort();

        self.non_undoable = true;
        self.merged_dirs += 1;
        self.touched_dirs.push(dest_dir.to_owned());
        if self.mode == transfer::Mode::Move {
            self.cleanup_dirs.push(source_dir.to_owned());
            if source_dir == root_source {
                self.merged_root_sources.insert(source_dir.to_owned());
            }
        }

        for child_name in children.into_iter().rev() {
            let child_source = source_dir.join(&child_name);
            self.queue.push_front(TransferTask {
                source: child_source,
                destination_dir: dest_dir.to_owned(),
                target_name: child_name,
                policy: transfer::CollisionPolicy::Fail,
                user_renamed: false,
                expand_merge: false,
                root_source: root_source.to_owned(),
            });
        }
        Ok(())
    }

    fn ready_conflicts_with(&self, dir: &Path, name: &OsString) -> bool {
        self.ready
            .iter()
            .any(|item| item.destination_dir == dir && &item.target_name == name)
    }

    fn ready_entry_info(&self, dir: &Path, name: &OsString) -> Result<EntryInfo, names::Error> {
        let existing = self
            .ready
            .iter()
            .find(|item| item.destination_dir == dir && &item.target_name == name);
        match existing {
            Some(item) => inspect_entry_info(&item.source),
            None => Ok(EntryInfo {
                path: dir.join(name),
                name: name.clone(),
                kind: EntryKind::Other,
                size: None,
                items: None,
                modified: None,
                snapshot: None,
            }),
        }
    }

    /// Planned target names in `dir` across already-ready and still-queued tasks.
    fn reserved_names_in(&self, dir: &Path) -> HashSet<OsString> {
        self.ready
            .iter()
            .chain(self.queue.iter())
            .filter(|task| task.destination_dir == dir)
            .map(|task| task.target_name.clone())
            .collect()
    }

    /// Build the next transfer batch from all ready tasks.
    ///
    /// # Errors
    /// Propagates batch validation errors from [`transfer::Batch::planned`].
    pub(crate) fn prepare_batch(&mut self) -> Result<transfer::Batch, transfer::Error> {
        let entries: Vec<transfer::PlannedEntry> = self
            .ready
            .iter()
            .map(|task| transfer::PlannedEntry {
                source: task.source.clone(),
                destination_dir: task.destination_dir.clone(),
                target_name: task.target_name.clone(),
                policy: task.policy,
            })
            .collect();
        let batch = transfer::Batch::planned(self.mode, entries)?;
        self.in_flight = std::mem::take(&mut self.ready);
        Ok(batch)
    }

    /// Merge one completed pass; a conflict that appeared after inspection is queued for another
    /// inspection pass instead of silently overwriting the target.
    pub(crate) fn apply_pass(mut self, report: transfer::Report) -> PassOutcome {
        let in_flight = std::mem::take(&mut self.in_flight);
        let mut retry: Vec<TransferTask> = Vec::new();
        self.undo.extend(history::transfer_steps(&report));
        for (task, item) in in_flight.into_iter().zip(report.items) {
            match item.outcome {
                transfer::TransferOutcome::Completed(committed) => {
                    if committed.disposition == transfer::CommitDisposition::Replaced {
                        self.non_undoable = true;
                    }
                    self.committed.push(item.destination);
                    if task.source == task.root_source {
                        self.cut_completed.push(task.root_source);
                    }
                    self.succeeded.push(item.source);
                }
                transfer::TransferOutcome::SameInodeNoop => {
                    // POSIX rename between two hard links to the same inode is a no-op; never
                    // mark the source moved, clear cut clipboard, or reset undo history.
                    self.skipped += 1;
                }
                transfer::TransferOutcome::CommittedWithPostError { committed, error } => {
                    if committed.disposition == transfer::CommitDisposition::Replaced {
                        self.non_undoable = true;
                    }
                    tracing::warn!(
                        "File transfer post-commit step failed for {}: {error}",
                        item.source.display()
                    );
                    let label = item
                        .source
                        .as_os_str()
                        .to_string_lossy()
                        .escape_debug()
                        .to_string();
                    self.committed.push(item.destination);
                    self.failures.push(format!("{label}: {error}"));
                }
                transfer::TransferOutcome::Failed(transfer::Error::Conflict { .. }) => {
                    let mut retry_task = task;
                    retry_task.policy = transfer::CollisionPolicy::Fail;
                    retry.push(retry_task);
                }
                transfer::TransferOutcome::Failed(transfer::Error::Cancelled) => {
                    self.cancelled = true;
                }
                transfer::TransferOutcome::Failed(error) => {
                    tracing::warn!(
                        "File transfer failed for {}: {error}",
                        item.source.display()
                    );
                    let label = item
                        .source
                        .as_os_str()
                        .to_string_lossy()
                        .escape_debug()
                        .to_string();
                    self.failures.push(format!("{label}: {error}"));
                }
            }
        }
        if self.cancelled {
            self.queue.clear();
            PassOutcome::Completed(self)
        } else if retry.is_empty() && self.queue.is_empty() {
            PassOutcome::Completed(self)
        } else {
            for task in retry.into_iter().rev() {
                self.queue.push_front(task);
            }
            PassOutcome::RetryConflict(self)
        }
    }

    /// After a Move merge completes, removes now-empty merged source directories bottom-up without
    /// ever deleting skipped or concurrently added children.
    pub(crate) fn cleanup_merged_sources(&mut self) {
        if self.mode != transfer::Mode::Move || self.cleanup_dirs.is_empty() {
            return;
        }
        let dirs = std::mem::take(&mut self.cleanup_dirs);
        for dir in dirs.into_iter().rev() {
            match transfer::remove_empty_dir_if_empty(&dir) {
                Ok(true) => {
                    if let Some(parent) = dir.parent() {
                        self.touched_dirs.push(parent.to_owned());
                    }
                    self.touched_dirs.push(dir.clone());
                    if self.merged_root_sources.remove(&dir) {
                        self.cut_completed.push(dir);
                    }
                }
                Ok(false) => {}
                Err(error) => {
                    let label = dir.as_os_str().to_string_lossy().escape_debug().to_string();
                    self.failures.push(format!("{label}: {error}"));
                }
            }
        }
    }

    pub(crate) fn record_abort(&mut self, detail: String) {
        self.failures.push(detail);
    }

    pub(crate) fn into_summary(self, clipboard_error: Option<String>) -> Summary {
        Summary {
            mode: self.mode,
            succeeded: self.succeeded,
            #[cfg(test)]
            cut_completed: self.cut_completed,
            undo: self.undo,
            committed: self.committed,
            touched_dirs: self.touched_dirs,
            failures: self.failures,
            skipped: self.skipped,
            merged_dirs: self.merged_dirs,
            non_undoable: self.non_undoable,
            cancelled: self.cancelled,
            clipboard_error,
        }
    }
}

fn path_exists(path: &Path) -> Result<bool, names::Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(names::Error::Filesystem {
            path: path.to_owned(),
            source,
        }),
    }
}

fn same_path(
    source: &Path,
    destination_dir: &Path,
    target_name: &OsString,
) -> Result<bool, names::Error> {
    let Some(source_leaf) = source.file_name() else {
        return Ok(false);
    };
    if source_leaf != target_name.as_os_str() {
        return Ok(false);
    }
    let Some(source_parent) = source.parent() else {
        return Ok(false);
    };
    if source_parent == destination_dir {
        return Ok(true);
    }
    let canonical_source_parent =
        source_parent
            .canonicalize()
            .map_err(|error| names::Error::Filesystem {
                path: source_parent.to_owned(),
                source: error,
            })?;
    let canonical_dest_dir =
        destination_dir
            .canonicalize()
            .map_err(|error| names::Error::Filesystem {
                path: destination_dir.to_owned(),
                source: error,
            })?;
    Ok(canonical_source_parent == canonical_dest_dir)
}

fn inspect_entry_info(path: &Path) -> Result<EntryInfo, names::Error> {
    let metadata = fs::symlink_metadata(path).map_err(|source| names::Error::Filesystem {
        path: path.to_owned(),
        source,
    })?;
    let kind = EntryKind::of(metadata.file_type());
    let (size, items) = match kind {
        EntryKind::Directory => (None, count_direct_children(path)),
        EntryKind::File | EntryKind::Symlink | EntryKind::Other => (Some(metadata.len()), None),
    };
    let name = path
        .file_name()
        .map_or_else(|| path.as_os_str().to_owned(), OsString::from);
    Ok(EntryInfo {
        path: path.to_owned(),
        name,
        kind,
        size,
        items,
        modified: metadata.modified().ok(),
        snapshot: Some(Snapshot::from_metadata(&metadata)),
    })
}

fn list_directory_names(dir: &Path) -> HashSet<OsString> {
    let Ok(entries) = fs::read_dir(dir) else {
        return HashSet::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.file_name())
        .collect()
}

fn count_direct_children(dir: &Path) -> Option<ChildItems> {
    let entries = fs::read_dir(dir).ok()?;
    let mut count = 0usize;
    let mut truncated = false;
    for entry in entries {
        if entry.is_err() {
            continue;
        }
        if count >= CONFLICT_DIR_ITEM_LIMIT {
            truncated = true;
            break;
        }
        count += 1;
    }
    Some(ChildItems { count, truncated })
}

#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
mod tests;
