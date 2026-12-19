//! Execution phase, cache updates, conflict classification, and conflict-dialog payloads for
//! [`RemoteTransferJob`].

use std::{
    collections::VecDeque,
    ffi::{OsStr, OsString},
};

use gds::service::remote::{Address, EntryKind as RemoteKind};

use super::{
    CachedDir, DirAllPolicy, FileAllPolicy, MismatchAllPolicy, QueueItem, RemoteTask,
    RemoteTransferJob,
};
use crate::{
    entities::file::directory::EntryKind as LocalKind,
    features::file_operations::{
        names,
        paste::{ConflictAction, ConflictKind, EntryInfo, PasteConflict, TransferTask},
        remote::{
            Error, Resource,
            resource::{ResourceEntry, ResourceMeta},
            transfer::Work,
        },
        transfer::{CollisionPolicy, Mode},
    },
};

impl RemoteTransferJob {
    pub(super) async fn execute_transfer(
        &mut self,
        work: &mut Work,
        task: RemoteTask,
        target: Resource,
        source_meta: ResourceMeta,
    ) {
        work.progress.current = task.source.label();
        work.updates.send_replace(work.progress.clone());

        let dest_key = task.destination_dir.label();
        let src_parent = task.source.parent_resource();
        let same_scope_move =
            self.mode == Mode::Move && task.source.same_rename_scope(&task.destination_dir);

        if same_scope_move {
            match task.source.rename_to(&target, task.replace).await {
                Ok(()) => {
                    work.progress.files += 1;
                    work.updates.send_replace(work.progress.clone());
                    self.update_cache_after_transfer(
                        &dest_key,
                        &task.target_name,
                        &target,
                        &source_meta,
                        src_parent.as_ref(),
                        &task.source,
                        true,
                    );
                    self.report.completed_count += 1;
                    self.report.touch_dir(&task.destination_dir);
                    if let Some(parent) = src_parent.as_ref() {
                        self.report.touch_dir(parent);
                    }
                    if task.is_root {
                        self.report.record_cut_completed(&task.root_key);
                    }
                }
                Err(error) => {
                    self.blocked_roots.insert(task.root_key);
                    self.report
                        .failures
                        .push((task.source.label(), error.to_string()));
                }
            }
            return;
        }

        let local_policy = if task.replace {
            match task.replace_local_snapshot {
                Some(expected) => CollisionPolicy::ReplaceNonDirectory { expected },
                None => CollisionPolicy::Fail,
            }
        } else {
            CollisionPolicy::Fail
        };

        let copy_result = work
            .copy_entry(
                &task.source,
                &task.destination_dir,
                &task.target_name,
                local_policy,
                task.replace,
            )
            .await;

        match copy_result {
            Ok(commit) => {
                self.report.undo.extend(commit.undo);
                self.update_cache_after_transfer(
                    &dest_key,
                    &task.target_name,
                    &target,
                    &source_meta,
                    src_parent.as_ref(),
                    &task.source,
                    false,
                );
                self.report.touch_dir(&task.destination_dir);

                if let Some(post_error) = commit.post_error {
                    // Destination committed locally, but staging cleanup or a post-step failed:
                    // NEVER delete the source when destination commit wasn't 100% clean.
                    self.blocked_roots.insert(task.root_key);
                    self.report
                        .failures
                        .push((task.source.label(), post_error.to_string()));
                    return;
                }

                if self.mode == Mode::Copy {
                    self.report.completed_count += 1;
                    return;
                }

                // Mode::Move safety gate: only delete source if destination committed with zero
                // post-errors and cancellation was not triggered.
                if work.cancel.is_cancelled() {
                    self.report.cancelled = true;
                    return;
                }

                if let Some(parent) = src_parent.as_ref() {
                    self.report.touch_dir(parent);
                }
                match task.source.remove_tree(&work.cancel).await {
                    Ok(()) => {
                        if let Some(parent) = src_parent.as_ref()
                            && let Ok(old_name) = task.source.name()
                            && let Some(cached) = self.dir_cache.get_mut(&parent.label())
                        {
                            cached.entries.remove(&old_name);
                        }
                        self.report.completed_count += 1;
                        if task.is_root {
                            self.report.record_cut_completed(&task.root_key);
                        }
                    }
                    Err(Error::Cancelled) => {
                        // Destination is already safely committed — never roll back destination!
                        self.blocked_roots.insert(task.root_key);
                        self.report.cancelled = true;
                        self.report.failures.push((
                            task.source.label(),
                            "Copied to destination, but source removal was cancelled; both copies may remain".to_owned(),
                        ));
                    }
                    Err(error) => {
                        // Mainstream safety invariant: NEVER delete a committed destination when
                        // removing the source fails.
                        self.blocked_roots.insert(task.root_key);
                        self.report.failures.push((
                            task.source.label(),
                            format!("Saved to destination, but could not remove source: {error}"),
                        ));
                    }
                }
            }
            Err(Error::Cancelled) => {
                self.report.cancelled = true;
                self.queue.clear();
            }
            Err(error) => {
                self.blocked_roots.insert(task.root_key);
                self.report
                    .failures
                    .push((task.source.label(), error.to_string()));
                if work.cancel.is_cancelled() {
                    self.report.cancelled = true;
                    self.queue.clear();
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn update_cache_after_transfer(
        &mut self,
        dest_key: &str,
        target_name: &str,
        target: &Resource,
        source_meta: &ResourceMeta,
        src_parent: Option<&Resource>,
        source: &Resource,
        removed_source: bool,
    ) {
        if let Some(cached) = self.dir_cache.get_mut(dest_key) {
            cached.entries.insert(
                target_name.to_owned(),
                ResourceEntry {
                    resource: target.clone(),
                    name: target_name.to_owned(),
                    meta: source_meta.clone(),
                },
            );
        }
        if removed_source
            && let Some(parent) = src_parent
            && let Ok(old_name) = source.name()
            && let Some(cached) = self.dir_cache.get_mut(&parent.label())
        {
            cached.entries.remove(&old_name);
        }
    }

    pub(super) fn auto_policy_for(
        &self,
        kind: ConflictKind,
        dest_key: &str,
        target_name: &str,
    ) -> Option<ConflictAction> {
        let dir = self.dir_cache.get(dest_key)?;
        match kind {
            ConflictKind::FileIntoFile => match self.file_all? {
                FileAllPolicy::Replace => Some(ConflictAction::Replace),
                FileAllPolicy::Skip => Some(ConflictAction::Skip),
                FileAllPolicy::AutoRename => Some(ConflictAction::Rename(OsString::from(
                    dir.suggest_free_name(target_name),
                ))),
            },
            ConflictKind::DirectoryIntoDirectory => match self.dir_all? {
                DirAllPolicy::Merge => Some(ConflictAction::Merge),
                DirAllPolicy::Skip => Some(ConflictAction::Skip),
                DirAllPolicy::AutoRename => Some(ConflictAction::Rename(OsString::from(
                    dir.suggest_free_name(target_name),
                ))),
            },
            ConflictKind::TypeMismatch | ConflictKind::SameEntry => match self.mismatch_all? {
                MismatchAllPolicy::Skip => Some(ConflictAction::Skip),
                MismatchAllPolicy::AutoRename => Some(ConflictAction::Rename(OsString::from(
                    dir.suggest_free_name(target_name),
                ))),
            },
        }
    }
}

pub(super) fn validate_target_name(destination_dir: &Resource, name: &str) -> Result<(), Error> {
    names::validate(OsStr::new(name)).map_err(|_| Error::Unsupported("invalid target name"))?;
    if let Some(addr) = destination_dir.remote_address() {
        Address::validate_name(name, addr.protocol())?;
    }
    Ok(())
}

pub(super) fn same_parent(source: &Resource, destination_dir: &Resource) -> bool {
    match (source.remote_address(), destination_dir.remote_address()) {
        (Some(src), Some(dst)) => src.parent().as_ref() == Some(dst),
        (None, None) => match (source.local_path(), destination_dir.local_path()) {
            (Some(src), Some(dst)) => src.parent() == Some(dst),
            _ => false,
        },
        _ => false,
    }
}

fn same_resource(a: &Resource, b: &Resource) -> bool {
    match (a.remote_address(), b.remote_address()) {
        (Some(addr_a), Some(addr_b)) => addr_a == addr_b,
        (None, None) => a.local_path() == b.local_path(),
        _ => false,
    }
}

pub(super) async fn is_into_self(source: &Resource, target: &Resource) -> bool {
    if let (Some(src_addr), Some(dst_addr)) = (source.remote_address(), target.remote_address()) {
        return dst_addr.is_same_or_descendant_of(src_addr);
    }
    if let (Some(src_path), Some(dst_path)) = (source.local_path(), target.local_path())
        && let Ok(meta) = tokio::fs::symlink_metadata(src_path).await
        && meta.is_dir()
        && let (Ok(canon_src), Ok(canon_dst)) = (
            tokio::fs::canonicalize(src_path).await,
            tokio::fs::canonicalize(dst_path.parent().unwrap_or(dst_path)).await,
        )
    {
        return canon_dst.starts_with(&canon_src);
    }
    false
}

pub(super) fn classify_conflict(
    source: &Resource,
    source_meta: &ResourceMeta,
    existing: &ResourceEntry,
) -> ConflictKind {
    if same_resource(source, &existing.resource) {
        return ConflictKind::SameEntry;
    }
    match (source_meta.kind, existing.meta.kind) {
        (RemoteKind::Directory, RemoteKind::Directory) => ConflictKind::DirectoryIntoDirectory,
        (RemoteKind::Directory, _) | (_, RemoteKind::Directory) => ConflictKind::TypeMismatch,
        _ => ConflictKind::FileIntoFile,
    }
}

fn to_local_kind(kind: RemoteKind) -> LocalKind {
    match kind {
        RemoteKind::Directory => LocalKind::Directory,
        RemoteKind::File => LocalKind::File,
        RemoteKind::SymbolicLink => LocalKind::SymbolicLink,
        RemoteKind::Other => LocalKind::Other,
    }
}

pub(super) fn build_conflict(
    queue: &VecDeque<QueueItem>,
    existing: &ResourceEntry,
    source_meta: &ResourceMeta,
    kind: ConflictKind,
    cached_dir: &CachedDir,
) -> PasteConflict {
    let Some(QueueItem::Transfer(task)) = queue.front() else {
        unreachable!("conflict task sits at front of queue");
    };
    let remaining_after_current = queue
        .iter()
        .skip(1)
        .filter(|item| matches!(item, QueueItem::Transfer(_) | QueueItem::ExpandMerge { .. }))
        .count();
    let source_path = task.source.display_path();
    let dest_dir_path = task.destination_dir.display_path();
    let existing_path = existing.resource.display_path();
    let suggestion = OsString::from(cached_dir.suggest_free_name(&task.target_name));
    PasteConflict {
        task: TransferTask {
            source: source_path.clone(),
            destination_dir: dest_dir_path,
            target_name: OsString::from(&task.target_name),
            policy: CollisionPolicy::Fail,
            root_source: source_path.clone(),
        },
        kind,
        source: EntryInfo {
            path: source_path,
            name: OsString::from(
                task.source
                    .name()
                    .unwrap_or_else(|_| task.target_name.clone()),
            ),
            kind: to_local_kind(source_meta.kind),
            size: source_meta.size,
            items: None,
            modified: source_meta.modified,
            snapshot: source_meta.local_snapshot,
        },
        existing: EntryInfo {
            path: existing_path,
            name: OsString::from(&existing.name),
            kind: to_local_kind(existing.meta.kind),
            size: existing.meta.size,
            items: None,
            modified: existing.meta.modified,
            snapshot: existing.meta.local_snapshot,
        },
        suggestion,
        relative_dir: task.relative_dir.clone(),
        occupied_names: cached_dir.occupied_os_names(),
        remaining_after_current,
        has_more_conflicts_possible: remaining_after_current > 0
            || source_meta.kind == RemoteKind::Directory,
    }
}
