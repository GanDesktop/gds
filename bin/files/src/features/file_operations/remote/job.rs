//! Multi-pass async remote copy/move state machine with mainstream interactive conflict resolution,
//! same-share atomic rename, cross-end copy-verify-then-delete, and folder merge expansion.

mod execute;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::{OsStr, OsString},
    path::PathBuf,
};

use execute::{build_conflict, classify_conflict, is_into_self, same_parent, validate_target_name};
use gds::service::{
    remote::{Address, EntryKind as RemoteKind},
    task_manager::Scope,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::{CopyOptions, Error, Progress, Resource, resource::ResourceEntry, transfer::Work};
use crate::features::file_operations::{
    history, names,
    paste::{ConflictAction, ConflictKind, ConflictResolution, PasteConflict},
    snapshot::Snapshot,
    transfer::Mode,
};

/// Stable root identifier used for compare-and-swap (CAS) cut-clipboard cleanup and merged-dir
/// completion tracking.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RootKey {
    Local(PathBuf),
    Remote(String),
}

impl RootKey {
    pub(crate) fn from_resource(resource: &Resource) -> Self {
        match resource.remote_address() {
            Some(addr) => Self::Remote(addr.uri().to_owned()),
            None => Self::Local(
                resource
                    .local_path()
                    .expect("local resource path")
                    .to_path_buf(),
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetNaming {
    Original,
    UserChosen,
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

struct RemoteTask {
    source: Resource,
    destination_dir: Resource,
    target_name: String,
    replace: bool,
    replace_local_snapshot: Option<Snapshot>,
    root_key: RootKey,
    is_root: bool,
    relative_dir: Option<PathBuf>,
    naming: TargetNaming,
}

enum QueueItem {
    Transfer(RemoteTask),
    ExpandMerge {
        source: Resource,
        destination: Resource,
        root_key: RootKey,
        is_root: bool,
        relative_dir: PathBuf,
    },
    CleanupMergedDir {
        source_dir: Resource,
        root_key: RootKey,
        is_root: bool,
    },
}

#[derive(Default)]
struct CachedDir {
    entries: HashMap<String, ResourceEntry>,
}

impl CachedDir {
    fn occupied_os_names(&self) -> HashSet<OsString> {
        self.entries.keys().map(OsString::from).collect()
    }

    fn suggest_free_name(&self, original: &str) -> String {
        let occupied = self.occupied_os_names();
        let original_os = OsStr::new(original);
        for index in 2..=10_000 {
            let candidate = names::numbered(original_os, index);
            if !occupied.contains(&candidate) {
                return candidate.to_string_lossy().into_owned();
            }
        }
        format!("{original} (copy)")
    }
}

/// Accumulated result of a remote copy/move batch across all conflict-resolution passes.
pub(crate) struct RemoteTransferReport {
    pub(crate) mode: Mode,
    pub(crate) completed_count: usize,
    pub(crate) cut_completed_uris: Vec<String>,
    pub(crate) cut_completed_paths: Vec<PathBuf>,
    pub(crate) undo: Vec<history::Step>,
    pub(crate) skipped: usize,
    pub(crate) merged_dirs: usize,
    pub(crate) failures: Vec<(String, String)>,
    pub(crate) cancelled: bool,
    pub(crate) touched_local_dirs: Vec<PathBuf>,
    pub(crate) touched_remote_dirs: Vec<Address>,
}

impl RemoteTransferReport {
    fn new(mode: Mode) -> Self {
        Self {
            mode,
            completed_count: 0,
            cut_completed_uris: Vec::new(),
            cut_completed_paths: Vec::new(),
            undo: Vec::new(),
            skipped: 0,
            merged_dirs: 0,
            failures: Vec::new(),
            cancelled: false,
            touched_local_dirs: Vec::new(),
            touched_remote_dirs: Vec::new(),
        }
    }

    fn touch_dir(&mut self, dir: &Resource) {
        if let Some(path) = dir.local_path() {
            if !self.touched_local_dirs.iter().any(|p| p == path) {
                self.touched_local_dirs.push(path.to_path_buf());
            }
        } else if let Some(addr) = dir.remote_address()
            && !self.touched_remote_dirs.iter().any(|a| a == addr)
        {
            self.touched_remote_dirs.push(addr.clone());
        }
    }

    fn record_cut_completed(&mut self, root_key: &RootKey) {
        match root_key {
            RootKey::Local(path) => {
                if !self.cut_completed_paths.contains(path) {
                    self.cut_completed_paths.push(path.clone());
                }
            }
            RootKey::Remote(uri) => {
                if !self.cut_completed_uris.contains(uri) {
                    self.cut_completed_uris.push(uri.clone());
                }
            }
        }
    }
}

/// Outcome of advancing a [`RemoteTransferJob`] until it either needs a user conflict decision or
/// completes.
pub(crate) enum RemoteStep {
    Conflict(PasteConflict),
    Finished(RemoteTransferReport),
}

/// Multi-pass remote copy/move engine supporting same-share atomic rename, cross-end
/// copy-verify-then-delete, folder merge expansion, and interactive conflict prompts.
pub(crate) struct RemoteTransferJob {
    mode: Mode,
    options: CopyOptions,
    queue: VecDeque<QueueItem>,
    dir_cache: HashMap<String, CachedDir>,
    blocked_roots: HashSet<RootKey>,
    file_all: Option<FileAllPolicy>,
    dir_all: Option<DirAllPolicy>,
    mismatch_all: Option<MismatchAllPolicy>,
    progress: Progress,
    report: RemoteTransferReport,
}

impl RemoteTransferJob {
    pub(crate) fn new(
        mode: Mode,
        sources: Vec<Resource>,
        destination: Resource,
        options: CopyOptions,
    ) -> Self {
        let mut queue = VecDeque::with_capacity(sources.len());
        let mut seen = HashSet::new();
        for source in sources {
            let root_key = RootKey::from_resource(&source);
            if !seen.insert(root_key.clone()) {
                continue;
            }
            let target_name = source.name().unwrap_or_default();
            queue.push_back(QueueItem::Transfer(RemoteTask {
                source,
                destination_dir: destination.clone(),
                target_name,
                replace: false,
                replace_local_snapshot: None,
                root_key,
                is_root: true,
                relative_dir: None,
                naming: TargetNaming::Original,
            }));
        }
        let mut report = RemoteTransferReport::new(mode);
        report.touch_dir(&destination);
        Self {
            mode,
            options,
            queue,
            dir_cache: HashMap::new(),
            blocked_roots: HashSet::new(),
            file_all: None,
            dir_all: None,
            mismatch_all: None,
            progress: Progress::default(),
            report,
        }
    }

    pub(crate) fn mode(&self) -> Mode {
        self.mode
    }

    pub(crate) fn has_recorded_outcomes(&self) -> bool {
        self.report.completed_count > 0 || !self.report.failures.is_empty()
    }

    /// Abort all remaining queued items and return the truthful partial report accumulated so far.
    pub(crate) fn abort_remaining(mut self) -> RemoteTransferReport {
        self.queue.clear();
        self.report.cancelled = true;
        self.report
    }

    /// Apply the user's conflict dialog resolution to the waiting front item before resuming
    /// [`Self::step`].
    pub(crate) fn resolve_conflict(
        &mut self,
        conflict: &PasteConflict,
        resolution: ConflictResolution,
    ) {
        let Some(QueueItem::Transfer(mut task)) = self.queue.pop_front() else {
            return;
        };
        if resolution.apply_to_all {
            match conflict.kind {
                ConflictKind::FileIntoFile => {
                    self.file_all = match &resolution.action {
                        ConflictAction::Replace => Some(FileAllPolicy::Replace),
                        ConflictAction::Skip => Some(FileAllPolicy::Skip),
                        ConflictAction::Rename(_) => Some(FileAllPolicy::AutoRename),
                        ConflictAction::Merge => None,
                    };
                }
                ConflictKind::DirectoryIntoDirectory => {
                    self.dir_all = match &resolution.action {
                        ConflictAction::Merge => Some(DirAllPolicy::Merge),
                        ConflictAction::Skip => Some(DirAllPolicy::Skip),
                        ConflictAction::Rename(_) => Some(DirAllPolicy::AutoRename),
                        ConflictAction::Replace => None,
                    };
                }
                ConflictKind::TypeMismatch | ConflictKind::SameEntry => {
                    self.mismatch_all = match &resolution.action {
                        ConflictAction::Skip => Some(MismatchAllPolicy::Skip),
                        ConflictAction::Rename(_) => Some(MismatchAllPolicy::AutoRename),
                        ConflictAction::Replace | ConflictAction::Merge => None,
                    };
                }
            }
        }
        match resolution.action {
            ConflictAction::Skip => {
                self.report.skipped += 1;
                self.blocked_roots.insert(task.root_key);
            }
            ConflictAction::Replace => {
                task.replace = true;
                task.replace_local_snapshot = conflict.existing.snapshot;
                self.queue.push_front(QueueItem::Transfer(task));
            }
            ConflictAction::Merge => {
                if let Ok(dest_child) = task.destination_dir.child(&task.target_name) {
                    let next_rel = match &task.relative_dir {
                        Some(rel) => rel.join(&task.target_name),
                        None => PathBuf::from(&task.target_name),
                    };
                    self.queue.push_front(QueueItem::ExpandMerge {
                        source: task.source,
                        destination: dest_child,
                        root_key: task.root_key,
                        is_root: task.is_root,
                        relative_dir: next_rel,
                    });
                } else {
                    self.blocked_roots.insert(task.root_key);
                    self.report.failures.push((
                        task.source.label(),
                        "invalid merge target directory name".to_owned(),
                    ));
                }
            }
            ConflictAction::Rename(new_name) => {
                task.target_name = new_name.to_string_lossy().into_owned();
                task.naming = TargetNaming::UserChosen;
                task.replace = false;
                task.replace_local_snapshot = None;
                self.queue.push_front(QueueItem::Transfer(task));
            }
        }
    }

    /// Drive the queue until completion, cancellation, or a conflict requiring user confirmation.
    pub(crate) async fn step(
        &mut self,
        tasks: Scope,
        cancel: CancellationToken,
        updates: watch::Sender<Progress>,
    ) -> RemoteStep {
        let mut work = Work {
            tasks,
            cancel: cancel.clone(),
            updates,
            progress: self.progress.clone(),
            buffer: vec![0; self.options.buffer_size.max(4096)],
        };

        while let Some(item) = self.queue.pop_front() {
            if cancel.is_cancelled() {
                self.report.cancelled = true;
                break;
            }
            match item {
                QueueItem::CleanupMergedDir {
                    source_dir,
                    root_key,
                    is_root,
                } => {
                    if self.blocked_roots.contains(&root_key) {
                        continue;
                    }
                    if let Some(parent) = source_dir.parent_resource() {
                        self.report.touch_dir(&parent);
                    }
                    match source_dir.remove(RemoteKind::Directory).await {
                        Ok(()) => {
                            if is_root {
                                self.report.record_cut_completed(&root_key);
                            }
                        }
                        Err(error) => {
                            self.blocked_roots.insert(root_key);
                            self.report.failures.push((
                                source_dir.label(),
                                format!(
                                    "Merged into destination, but could not remove source folder: {error}"
                                ),
                            ));
                        }
                    }
                }
                QueueItem::ExpandMerge {
                    source,
                    destination,
                    root_key,
                    is_root,
                    relative_dir,
                } => {
                    if is_into_self(&source, &destination).await {
                        self.blocked_roots.insert(root_key);
                        self.report.failures.push((
                            source.label(),
                            Error::Unsupported("moving or copying a directory into itself")
                                .to_string(),
                        ));
                        continue;
                    }
                    let children = match source.children().await {
                        Ok(children) => children,
                        Err(error) => {
                            self.blocked_roots.insert(root_key);
                            self.report
                                .failures
                                .push((source.label(), error.to_string()));
                            continue;
                        }
                    };
                    self.report.merged_dirs += 1;
                    self.report.touch_dir(&destination);
                    if self.mode == Mode::Move {
                        self.queue.push_front(QueueItem::CleanupMergedDir {
                            source_dir: source,
                            root_key: root_key.clone(),
                            is_root,
                        });
                    }
                    for child in children.into_iter().rev() {
                        let target_name = child.name().unwrap_or_default();
                        self.queue.push_front(QueueItem::Transfer(RemoteTask {
                            source: child,
                            destination_dir: destination.clone(),
                            target_name,
                            replace: false,
                            replace_local_snapshot: None,
                            root_key: root_key.clone(),
                            is_root: false,
                            relative_dir: Some(relative_dir.clone()),
                            naming: TargetNaming::Original,
                        }));
                    }
                }
                QueueItem::Transfer(task) => {
                    if let Some(conflict) = self.process_transfer(&mut work, task).await {
                        self.progress = work.progress;
                        return RemoteStep::Conflict(conflict);
                    }
                }
            }
        }

        self.progress = work.progress;
        RemoteStep::Finished(std::mem::replace(
            &mut self.report,
            RemoteTransferReport::new(self.mode),
        ))
    }

    async fn process_transfer(
        &mut self,
        work: &mut Work,
        mut task: RemoteTask,
    ) -> Option<PasteConflict> {
        let source_name = match task.source.name() {
            Ok(name) => name,
            Err(error) => {
                self.blocked_roots.insert(task.root_key);
                self.report
                    .failures
                    .push((task.source.label(), error.to_string()));
                return None;
            }
        };
        if task.target_name.is_empty() {
            task.target_name = source_name.clone();
        }
        if let Err(error) = validate_target_name(&task.destination_dir, &task.target_name) {
            self.blocked_roots.insert(task.root_key);
            self.report
                .failures
                .push((task.source.label(), error.to_string()));
            return None;
        }

        // Mainstream file-manager convention: moving an item into its own parent under the same
        // name is a silent no-op (never deletes the source and never shows a spurious conflict).
        if self.mode == Mode::Move
            && task.naming == TargetNaming::Original
            && task.target_name == source_name
            && same_parent(&task.source, &task.destination_dir)
        {
            return None;
        }

        let target = match task.destination_dir.child(&task.target_name) {
            Ok(target) => target,
            Err(error) => {
                self.blocked_roots.insert(task.root_key);
                self.report
                    .failures
                    .push((task.source.label(), error.to_string()));
                return None;
            }
        };

        if is_into_self(&task.source, &target).await {
            self.blocked_roots.insert(task.root_key);
            self.report.failures.push((
                task.source.label(),
                Error::Unsupported("moving or copying a directory into itself").to_string(),
            ));
            return None;
        }

        let source_meta = match task.source.inspect_entry().await {
            Ok(meta) => meta,
            Err(error) => {
                self.blocked_roots.insert(task.root_key);
                self.report
                    .failures
                    .push((task.source.label(), error.to_string()));
                return None;
            }
        };

        let same_scope_move =
            self.mode == Mode::Move && task.source.same_rename_scope(&task.destination_dir);
        if !same_scope_move && !matches!(source_meta.kind, RemoteKind::File | RemoteKind::Directory)
        {
            self.blocked_roots.insert(task.root_key);
            self.report.failures.push((
                task.source.label(),
                Error::Unsupported("symbolic links and special files").to_string(),
            ));
            return None;
        }

        // Load destination directory snapshot once per folder for conflict inspection and live
        // rename collision checks.
        let dest_key = task.destination_dir.label();
        if !self.dir_cache.contains_key(&dest_key) {
            match task.destination_dir.list_entries().await {
                Ok(entries) => {
                    let map = entries
                        .into_iter()
                        .map(|entry| (entry.name.clone(), entry))
                        .collect();
                    self.dir_cache
                        .insert(dest_key.clone(), CachedDir { entries: map });
                }
                Err(error) => {
                    self.blocked_roots.insert(task.root_key);
                    self.report
                        .failures
                        .push((task.source.label(), error.to_string()));
                    return None;
                }
            }
        }

        if !task.replace
            && let Some(existing) = self
                .dir_cache
                .get(&dest_key)
                .and_then(|dir| dir.entries.get(&task.target_name))
                .cloned()
        {
            let kind = classify_conflict(&task.source, &source_meta, &existing);
            if let Some(auto_action) = self.auto_policy_for(kind, &dest_key, &task.target_name) {
                self.queue.push_front(QueueItem::Transfer(task));
                let dummy_conflict = build_conflict(
                    &self.queue,
                    &existing,
                    &source_meta,
                    kind,
                    self.dir_cache.get(&dest_key).expect("cached dest dir"),
                );
                self.resolve_conflict(
                    &dummy_conflict,
                    ConflictResolution {
                        action: auto_action,
                        apply_to_all: false,
                    },
                );
                return None;
            }

            self.queue.push_front(QueueItem::Transfer(task));
            let conflict = build_conflict(
                &self.queue,
                &existing,
                &source_meta,
                kind,
                self.dir_cache.get(&dest_key).expect("cached dest dir"),
            );
            return Some(conflict);
        }

        self.execute_transfer(work, task, target, source_meta).await;
        None
    }
}

#[cfg(test)]
mod tests;
