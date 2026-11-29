//! Local paste, mixed local+remote URI paste, external file-drop transfer, and conflict-resolution orchestration.

use std::{
    cell::RefCell,
    path::{Component, Path, PathBuf},
    rc::Rc,
};

use gds::i18n as gds_i18n;
use gds::service::desktop::file_transfer;
use gds::ui::drag::ExternalFileDrop;
use tokio::sync::{mpsc, watch};
use zgui::prelude::{DragAction, DropHandle};
use zgui::reactive::spawn_local;

use super::super::{
    navigation::Navigator,
    state::context::{Context, TaskLease},
};
use super::lifecycle::Lifecycle;
use crate::{
    entities::file::ui::EntryPresentation,
    features::file_operations::{
        history,
        paste::{self, Inspection, PassOutcome, PasteJob},
        remote::{self as remote_transfer, Resource},
        transfer,
    },
    shared::{i18n, lib::clipboard},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DropOutcome {
    Completed,
    Rejected,
}

/// RAII wrapper around an optional Wayland [`DropHandle`] that defaults to rejecting on drop so
/// an aborted or torn-down paste never leaves an external move source stranded or deleting files.
struct DropSettlement(RefCell<Option<DropHandle>>);

impl DropSettlement {
    fn new(handle: Option<DropHandle>) -> Self {
        Self(RefCell::new(handle))
    }

    fn take_handle(&self) -> Option<DropHandle> {
        self.0.borrow_mut().take()
    }

    fn settle(&self, outcome: DropOutcome) {
        let Some(handle) = self.0.borrow_mut().take() else {
            return;
        };
        match outcome {
            DropOutcome::Completed => handle.complete(),
            DropOutcome::Rejected => handle.reject(),
        }
    }
}

impl Drop for DropSettlement {
    fn drop(&mut self) {
        self.settle(DropOutcome::Rejected);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HistoryPolicy {
    Record,
    Skip,
}

enum ClipboardCutSource {
    None,
    Owned(clipboard::Snapshot),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BatchCompletion {
    Finished,
    Aborted,
    Cancelled,
}

impl BatchCompletion {
    fn is_clean(self) -> bool {
        matches!(self, Self::Finished)
    }
}

/// Optional remote copy leg executed immediately after the local leg of a mixed URI paste,
/// sharing the same window operation lease, cancellation token, inhibit guard, and Undo entry.
pub(super) struct RemotePasteLeg {
    pub(super) sources: Vec<Resource>,
    pub(super) destination: PathBuf,
}

struct DropTargetValidation {
    paths: Vec<PathBuf>,
    destination: PathBuf,
    explicit_copy: bool,
}

enum InspectWorkerOutcome {
    DropDisposition(DropTargetDisposition),
    Inspected(Inspection),
}

struct PasteOptions {
    cut_source: ClipboardCutSource,
    history: HistoryPolicy,
    drop: DropSettlement,
    drop_validation: Option<DropTargetValidation>,
    remote_leg: Option<RemotePasteLeg>,
}

struct ActivePaste {
    cut_source: ClipboardCutSource,
    history: HistoryPolicy,
    drop: DropSettlement,
    drop_validation: Option<DropTargetValidation>,
    lease: TaskLease,
    remote_leg: Option<RemotePasteLeg>,
}

/// Outcome of pre-validating a local file drop against its destination directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pages::workspace) enum DropTargetDisposition {
    /// Proceed with the file transfer.
    Transfer,
    /// Common accidental no-op (dropping onto the source itself or moving into its own parent
    /// folder); settle quietly without showing an error notice.
    SilentNoop,
    /// Invalid drop of a folder into one of its strict descendant subfolders.
    IntoDescendant,
}

impl DropTargetDisposition {
    /// Purely lexical UI-thread classification (zero filesystem I/O).
    ///
    /// Symlink aliases are verified off the UI thread by [`Self::classify_canonical`] before
    /// executing a drop transfer.
    pub(in crate::pages::workspace) fn classify(
        paths: &[PathBuf],
        destination: &Path,
        explicit_copy: bool,
    ) -> Self {
        let norm_dst = normalize_lexical(destination);
        if paths
            .iter()
            .any(|src| is_lexical_strict_descendant(&normalize_lexical(src), &norm_dst))
        {
            return Self::IntoDescendant;
        }
        if paths.iter().any(|src| normalize_lexical(src) == norm_dst) {
            return Self::SilentNoop;
        }
        let same_parent = !paths.is_empty()
            && paths.iter().all(|path| {
                normalize_lexical(path)
                    .parent()
                    .is_some_and(|parent| parent == norm_dst)
            });
        if same_parent && !explicit_copy {
            return Self::SilentNoop;
        }
        Self::Transfer
    }

    /// Blocking-worker canonical check resolving symlink aliases to self, parent, or descendants.
    pub(crate) fn classify_canonical(
        paths: &[PathBuf],
        destination: &Path,
        explicit_copy: bool,
    ) -> Self {
        match Self::classify(paths, destination, explicit_copy) {
            Self::Transfer => {}
            other => return other,
        }
        if paths
            .iter()
            .any(|src| is_canonical_strict_descendant(src, destination))
        {
            return Self::IntoDescendant;
        }
        if paths
            .iter()
            .any(|src| canonical_paths_equal(src, destination))
        {
            return Self::SilentNoop;
        }
        let same_parent = !paths.is_empty()
            && paths.iter().all(|path| {
                path.parent()
                    .is_some_and(|parent| canonical_paths_equal(parent, destination))
            });
        if same_parent && !explicit_copy {
            return Self::SilentNoop;
        }
        Self::Transfer
    }
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        if component != Component::CurDir {
            normalized.push(component.as_os_str());
        }
    }
    normalized
}

fn is_lexical_strict_descendant(source: &Path, destination: &Path) -> bool {
    destination != source && destination.starts_with(source)
}

fn canonical_paths_equal(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    matches!((a.canonicalize(), b.canonicalize()), (Ok(ca), Ok(cb)) if ca == cb)
}

fn is_canonical_strict_descendant(source: &Path, destination: &Path) -> bool {
    if std::fs::symlink_metadata(source).is_ok_and(|meta| meta.is_dir())
        && let (Ok(canon_src), Ok(canon_dst)) = (source.canonicalize(), destination.canonicalize())
    {
        return canon_dst != canon_src && canon_dst.starts_with(&canon_src);
    }
    false
}

pub(in crate::pages::workspace) struct PasteOps<'a>(pub &'a Context);

impl PasteOps<'_> {
    pub(super) fn start_local_paste(&self, destination: PathBuf, snapshot: clipboard::Snapshot) {
        let mode = match snapshot.mode {
            clipboard::Mode::Cut => transfer::Mode::Move,
            clipboard::Mode::Copy => transfer::Mode::Copy,
        };
        let cut_source = match snapshot.mode {
            clipboard::Mode::Cut => ClipboardCutSource::Owned(snapshot.clone()),
            clipboard::Mode::Copy => ClipboardCutSource::None,
        };
        let job = PasteJob::new(destination, mode, snapshot.paths);
        self.start_paste_job(
            job,
            PasteOptions {
                cut_source,
                history: HistoryPolicy::Record,
                drop: DropSettlement::new(None),
                drop_validation: None,
                remote_leg: None,
            },
        );
    }

    pub(super) fn start_copy_paste(&self, destination: PathBuf, paths: Vec<PathBuf>) {
        let job = PasteJob::new(destination, transfer::Mode::Copy, paths);
        self.start_paste_job(
            job,
            PasteOptions {
                cut_source: ClipboardCutSource::None,
                history: HistoryPolicy::Record,
                drop: DropSettlement::new(None),
                drop_validation: None,
                remote_leg: None,
            },
        );
    }

    pub(super) fn start_mixed_uri_paste(
        &self,
        destination: PathBuf,
        local_paths: Vec<PathBuf>,
        remote_sources: Vec<Resource>,
    ) {
        let job = PasteJob::new(destination.clone(), transfer::Mode::Copy, local_paths);
        self.start_paste_job(
            job,
            PasteOptions {
                cut_source: ClipboardCutSource::None,
                history: HistoryPolicy::Record,
                drop: DropSettlement::new(None),
                drop_validation: None,
                remote_leg: Some(RemotePasteLeg {
                    sources: remote_sources,
                    destination,
                }),
            },
        );
    }

    pub(in crate::pages::workspace) fn handle_external_file_drop(
        &self,
        destination: PathBuf,
        drop: ExternalFileDrop,
    ) {
        let offers_portal = drop.offers_portal_file_transfer();
        let portal_payload_key = drop
            .portal_transfer_payload()
            .and_then(file_transfer::decode_transfer_key);
        let ExternalFileDrop {
            paths,
            action,
            handle,
            ..
        } = drop;
        if !paths.is_empty() && !offers_portal {
            self.start_local_external_drop(destination, paths, action, handle);
            return;
        }
        if !paths.is_empty() && offers_portal && !file_transfer::is_sandboxed() {
            // Check local path accessibility off the UI thread before deciding between direct
            // paths and xdg-document-portal retrieval.
            let settlement = DropSettlement::new(handle);
            let probe_paths = paths.clone();
            self.0.blocking(
                "Check dropped file access",
                move || Ok(file_transfer::all_paths_accessible(&probe_paths)),
                move |ctx, result| {
                    let handle = settlement.take_handle();
                    if matches!(result, Ok(true)) {
                        PasteOps(ctx).start_local_external_drop(destination, paths, action, handle);
                    } else {
                        PasteOps(ctx).finish_portal_external_drop(
                            destination,
                            portal_payload_key,
                            true,
                            handle,
                        );
                    }
                },
            );
            return;
        }
        self.finish_portal_external_drop(destination, portal_payload_key, offers_portal, handle);
    }

    fn finish_portal_external_drop(
        &self,
        destination: PathBuf,
        portal_payload_key: Option<String>,
        offers_portal: bool,
        handle: Option<DropHandle>,
    ) {
        if let Some(key) = portal_payload_key {
            self.retrieve_and_start_portal_drop(destination, key, handle);
            return;
        }
        if offers_portal && let Some(handle) = handle {
            if handle.can_read_mime() {
                self.read_secondary_portal_drop(destination, handle);
                return;
            }
            handle.reject();
            self.0
                .report_notice(i18n::text_untracked("drop-no-local-files"));
            return;
        }
        if let Some(handle) = handle {
            handle.reject();
        }
        self.0
            .report_notice(i18n::text_untracked("drop-no-local-files"));
    }

    fn read_secondary_portal_drop(&self, destination: PathBuf, handle: DropHandle) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        handle.read_mime(file_transfer::MIME_TYPE, 4096, move |payload| {
            let _ = tx.send(payload);
        });
        let weak = self.0.downgrade();
        self.0.0.owner.with(|| {
            drop(spawn_local(async move {
                let maybe_payload = rx.await.ok().flatten();
                let Some(ctx) = weak.upgrade() else {
                    handle.reject();
                    return;
                };
                let Some(key) = maybe_payload
                    .as_ref()
                    .and_then(|entry| file_transfer::decode_transfer_key(&entry.bytes))
                else {
                    handle.reject();
                    ctx.report_notice(i18n::text_untracked("drop-no-local-files"));
                    return;
                };
                PasteOps(&ctx).retrieve_and_start_portal_drop(destination, key, Some(handle));
            }));
        });
    }

    fn retrieve_and_start_portal_drop(
        &self,
        destination: PathBuf,
        key: String,
        handle: Option<DropHandle>,
    ) {
        let settlement = DropSettlement::new(handle);
        let task = self
            .0
            .scope()
            .spawn_named("Retrieve dropped portal files", async move {
                file_transfer::retrieve_files(&key).await
            });
        let weak = self.0.downgrade();
        self.0.0.owner.with(|| {
            drop(spawn_local(async move {
                let result = task.await;
                let Some(ctx) = weak.upgrade() else {
                    settlement.settle(DropOutcome::Rejected);
                    return;
                };
                match result {
                    Ok(Ok(paths)) => {
                        // Portal-exported paths live behind xdg-document-portal; always copy
                        // rather than attempting cross-sandbox moves.
                        PasteOps(&ctx).start_local_external_drop(
                            destination,
                            paths,
                            Some(DragAction::Copy),
                            settlement.take_handle(),
                        );
                    }
                    Ok(Err(error)) => {
                        settlement.settle(DropOutcome::Rejected);
                        ctx.report_notice(gds::t_untracked!(
                            "portal-file-transfer-failed",
                            error = error.to_string()
                        ));
                    }
                    Err(error) => {
                        settlement.settle(DropOutcome::Rejected);
                        ctx.report_notice(gds::t_untracked!(
                            "portal-file-transfer-failed",
                            error = error.to_string()
                        ));
                    }
                }
            }));
        });
    }

    fn start_local_external_drop(
        &self,
        destination: PathBuf,
        paths: Vec<PathBuf>,
        action: Option<DragAction>,
        handle: Option<DropHandle>,
    ) {
        let settlement = DropSettlement::new(handle);
        if paths.is_empty() {
            settlement.settle(DropOutcome::Rejected);
            self.0
                .report_notice(i18n::text_untracked("drop-no-local-files"));
            return;
        }
        let explicit_copy = action == Some(DragAction::Copy);
        match DropTargetDisposition::classify(&paths, &destination, explicit_copy) {
            DropTargetDisposition::IntoDescendant => {
                settlement.settle(DropOutcome::Rejected);
                self.0.report_notice(i18n::text_untracked("drop-into-self"));
                return;
            }
            DropTargetDisposition::SilentNoop => {
                settlement.settle(DropOutcome::Rejected);
                return;
            }
            DropTargetDisposition::Transfer => {}
        }

        let mode = if action == Some(DragAction::Move) {
            transfer::Mode::Move
        } else {
            transfer::Mode::Copy
        };
        let validation = DropTargetValidation {
            paths: paths.clone(),
            destination: destination.clone(),
            explicit_copy,
        };
        let job = PasteJob::new(destination, mode, paths);
        self.start_paste_job(
            job,
            PasteOptions {
                cut_source: ClipboardCutSource::None,
                history: HistoryPolicy::Record,
                drop: settlement,
                drop_validation: Some(validation),
                remote_leg: None,
            },
        );
    }

    pub(in crate::pages::workspace) fn inspect_paste(
        &self,
        transfer: paste::PasteJob,
        cut: bool,
        history: bool,
        finish: Option<Vec<String>>,
    ) {
        let cut_source = if cut && finish.is_some() {
            match self.0.0.clipboard.snapshot_untracked() {
                Some(snap) => ClipboardCutSource::Owned((*snap).clone()),
                None => ClipboardCutSource::None,
            }
        } else {
            ClipboardCutSource::None
        };
        let history_policy = if history {
            HistoryPolicy::Record
        } else {
            HistoryPolicy::Skip
        };
        self.start_paste_job(
            transfer,
            PasteOptions {
                cut_source,
                history: history_policy,
                drop: DropSettlement::new(None),
                drop_validation: None,
                remote_leg: None,
            },
        );
    }

    fn start_paste_job(&self, job: PasteJob, options: PasteOptions) {
        let Some(mut lease) =
            Lifecycle(self.0).acquire_operation(&i18n::text_untracked("paste-working"))
        else {
            options.drop.settle(DropOutcome::Rejected);
            self.0
                .report_notice(i18n::text_untracked("file-operation-busy"));
            return;
        };
        lease.begin_transfer_inhibit(
            &self.0.scope(),
            i18n::text_untracked("transfer-inhibit-reason"),
        );
        let active = ActivePaste {
            cut_source: options.cut_source,
            history: options.history,
            drop: options.drop,
            drop_validation: options.drop_validation,
            lease,
            remote_leg: options.remote_leg,
        };
        self.inspect_paste_step(job, active);
    }

    fn inspect_paste_step(&self, mut job: PasteJob, mut active: ActivePaste) {
        active.lease.set_on_cancel(None);
        if active.lease.is_cancelled() {
            job.abort_remaining();
            self.after_local_paste(job, active, BatchCompletion::Cancelled);
            return;
        }
        let cancel = active.lease.token().expect("cancellable paste lease");
        let drop_validation = active.drop_validation.take();
        let task = self
            .0
            .scope()
            .spawn_blocking_named("Inspect paste conflicts", move || {
                if let Some(validation) = drop_validation {
                    match DropTargetDisposition::classify_canonical(
                        &validation.paths,
                        &validation.destination,
                        validation.explicit_copy,
                    ) {
                        DropTargetDisposition::Transfer => {}
                        disposition => {
                            return InspectWorkerOutcome::DropDisposition(disposition);
                        }
                    }
                }
                InspectWorkerOutcome::Inspected(job.inspect_cancellable(&cancel))
            });
        let weak = self.0.downgrade();
        self.0.0.owner.with(|| {
            drop(spawn_local(async move {
                let result = task.await;
                let Some(ctx) = weak.upgrade() else {
                    drop(active);
                    return;
                };
                let Ok(worker_outcome) = result else {
                    active.drop.settle(DropOutcome::Rejected);
                    active.lease.finish();
                    if let Err(error) = result {
                        ctx.report_notice(error.to_string());
                    }
                    return;
                };
                let inspection = match worker_outcome {
                    InspectWorkerOutcome::DropDisposition(
                        DropTargetDisposition::IntoDescendant,
                    ) => {
                        active.drop.settle(DropOutcome::Rejected);
                        active.lease.finish();
                        ctx.report_notice(i18n::text_untracked("drop-into-self"));
                        return;
                    }
                    InspectWorkerOutcome::DropDisposition(
                        DropTargetDisposition::SilentNoop | DropTargetDisposition::Transfer,
                    ) => {
                        active.drop.settle(DropOutcome::Rejected);
                        active.lease.finish();
                        return;
                    }
                    InspectWorkerOutcome::Inspected(inspection) => inspection,
                };
                let paste_ops = PasteOps(&ctx);
                match inspection {
                    Inspection::Ready(ready_job) => {
                        paste_ops.execute_paste_step(ready_job, active);
                    }
                    Inspection::Done(done_job) => {
                        paste_ops.after_local_paste(done_job, active, BatchCompletion::Finished);
                    }
                    Inspection::Cancelled(cancelled_job) => {
                        paste_ops.after_local_paste(
                            cancelled_job,
                            active,
                            BatchCompletion::Cancelled,
                        );
                    }
                    Inspection::Failed { mut job, error } => {
                        if !job.has_disk_progress() {
                            active.drop.settle(DropOutcome::Rejected);
                            active.lease.finish();
                            ctx.report_notice(error.to_string());
                        } else {
                            job.record_abort(error.to_string());
                            paste_ops.after_local_paste(job, active, BatchCompletion::Aborted);
                        }
                    }
                    Inspection::Conflict { mut job, conflict } => {
                        if active.lease.is_cancelled() {
                            job.abort_remaining();
                            paste_ops.after_local_paste(job, active, BatchCompletion::Cancelled);
                        } else {
                            paste_ops.ask_paste_conflict(job, conflict, active);
                        }
                    }
                }
            }));
        });
    }

    fn ask_paste_conflict(
        &self,
        job: PasteJob,
        conflict: paste::PasteConflict,
        active: ActivePaste,
    ) {
        let mode = job.mode;
        let conflict_for_resolve = conflict.clone();
        let resolve_weak = self.0.downgrade();
        let cancel_weak = self.0.downgrade();
        let shared = Rc::new(RefCell::new(Some((job, active))));
        let resolve_slot = Rc::clone(&shared);
        let cancel_slot = Rc::clone(&shared);

        let conflict_id = self.0.conflict_prompt(
            mode,
            conflict,
            move |resolution| {
                let Some((mut next_job, active)) = resolve_slot.borrow_mut().take() else {
                    return;
                };
                active.lease.set_on_cancel(None);
                let Some(ctx) = resolve_weak.upgrade() else {
                    drop(active);
                    return;
                };
                if active.lease.is_cancelled() {
                    next_job.abort_remaining();
                    PasteOps(&ctx).after_local_paste(next_job, active, BatchCompletion::Cancelled);
                    return;
                }
                next_job.resolve_conflict(conflict_for_resolve.clone(), resolution);
                PasteOps(&ctx).inspect_paste_step(next_job, active);
            },
            move || {
                let Some((mut cancelled_job, active)) = cancel_slot.borrow_mut().take() else {
                    return;
                };
                // Cancelling a conflict prompt means the batch did not finish cleanly; reject any
                // pending Wayland drop offer immediately so a move source never deletes files.
                active.drop.settle(DropOutcome::Rejected);
                active.lease.set_on_cancel(None);
                cancelled_job.abort_remaining();
                let Some(ctx) = cancel_weak.upgrade() else {
                    drop(active);
                    return;
                };
                if !cancelled_job.has_recorded_outcomes() {
                    active.lease.finish();
                    ctx.report_notice(i18n::text_untracked("paste-cancelled"));
                } else {
                    PasteOps(&ctx).after_local_paste(
                        cancelled_job,
                        active,
                        BatchCompletion::Cancelled,
                    );
                }
            },
        );

        // Wire footer Tasks cancellation so cancelling "files" dismisses an active or queued
        // conflict prompt and settles the paste cleanly.
        if let Some((_, active)) = shared.borrow().as_ref() {
            let task_cancel_weak = self.0.downgrade();
            active.lease.set_on_cancel(Some(Rc::new(move || {
                if let Some(ctx) = task_cancel_weak.upgrade() {
                    let _ = ctx.cancel_conflict_prompt(conflict_id);
                }
            })));
        }
    }

    fn execute_paste_step(&self, mut job: PasteJob, active: ActivePaste) {
        active.lease.set_on_cancel(None);
        let buffer_bytes = self
            .0
            .0
            .preferences
            .snapshot()
            .files
            .transfer
            .local_buffer_bytes();
        let batch = match job
            .prepare_batch()
            .map(|batch| batch.with_buffer_size(buffer_bytes))
        {
            Ok(batch) => batch,
            Err(error) => {
                if !job.has_disk_progress() {
                    active.drop.settle(DropOutcome::Rejected);
                    active.lease.finish();
                    self.0.report_notice(error.to_string());
                } else {
                    job.record_abort(error.to_string());
                    self.after_local_paste(job, active, BatchCompletion::Aborted);
                }
                return;
            }
        };

        let task_cancel = active.lease.token().expect("cancellable paste lease");
        let task = self
            .0
            .scope()
            .spawn_blocking_named("Transfer pasted files", move || {
                let report = batch.execute_cancellable(task_cancel);
                match job.apply_pass(report) {
                    PassOutcome::Completed(mut done) => {
                        done.cleanup_merged_sources();
                        PassOutcome::Completed(done)
                    }
                    PassOutcome::RetryConflict(next_job) => PassOutcome::RetryConflict(next_job),
                }
            });
        let weak = self.0.downgrade();
        self.0.0.owner.with(|| {
            drop(spawn_local(async move {
                let result = task.await;
                let Some(ctx) = weak.upgrade() else {
                    drop(active);
                    return;
                };
                let paste_ops = PasteOps(&ctx);
                match result {
                    Ok(PassOutcome::Completed(done)) => {
                        let completion = if active.lease.is_cancelled() {
                            BatchCompletion::Cancelled
                        } else {
                            BatchCompletion::Finished
                        };
                        paste_ops.after_local_paste(done, active, completion);
                    }
                    Ok(PassOutcome::RetryConflict(next_job)) => {
                        paste_ops.inspect_paste_step(next_job, active);
                    }
                    Err(error) => {
                        active.drop.settle(DropOutcome::Rejected);
                        active.lease.finish();
                        ctx.report_notice(error.to_string());
                    }
                }
            }));
        });
    }

    fn after_local_paste(&self, job: PasteJob, active: ActivePaste, completion: BatchCompletion) {
        active.lease.set_on_cancel(None);
        let destination = job.destination.clone();
        if let ClipboardCutSource::Owned(snap) = &active.cut_source
            && let Some(moved) = job.completed_cut_paths()
        {
            let snap = snap.clone();
            let weak = self.0.downgrade();
            let clipboard = self.0.0.clipboard.clone();
            self.0.0.owner.with(|| {
                drop(spawn_local(async move {
                    let clipboard_error = clipboard
                        .finish_cut(snap, moved)
                        .await
                        .err()
                        .map(|error| error.to_string());
                    let Some(ctx) = weak.upgrade() else {
                        drop(active);
                        return;
                    };
                    let summary = job.into_summary(clipboard_error);
                    PasteOps(&ctx).continue_or_finish_paste(
                        summary,
                        destination,
                        active,
                        completion,
                    );
                }));
            });
            return;
        }
        let summary = job.into_summary(None);
        self.continue_or_finish_paste(summary, destination, active, completion);
    }

    fn continue_or_finish_paste(
        &self,
        summary: paste::Summary,
        destination: PathBuf,
        mut active: ActivePaste,
        completion: BatchCompletion,
    ) {
        let should_run_remote =
            completion.is_clean() && !summary.cancelled && !active.lease.is_cancelled();
        if should_run_remote && let Some(remote_leg) = active.remote_leg.take() {
            self.continue_remote_paste_leg(summary, destination, remote_leg, active);
            return;
        }
        let effective_completion = if summary.cancelled {
            BatchCompletion::Cancelled
        } else {
            completion
        };
        self.complete_paste_summary(summary, destination, active, effective_completion);
    }

    fn continue_remote_paste_leg(
        &self,
        mut summary: paste::Summary,
        destination: PathBuf,
        remote_leg: RemotePasteLeg,
        active: ActivePaste,
    ) {
        let buffer_size = self
            .0
            .0
            .preferences
            .snapshot()
            .files
            .transfer
            .remote_buffer_bytes();
        let scope = self.0.scope();
        let spawn_scope = scope.clone();
        let cancel = active.lease.token().expect("cancellable mixed paste lease");
        let remote_destination = remote_leg.destination.clone();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (updates_tx, mut updates_rx) = watch::channel(remote_transfer::Progress::default());
        drop(
            spawn_scope.spawn_named("Remote paste transfer", async move {
                let report = remote_transfer::copy(
                    scope,
                    remote_leg.sources,
                    Resource::Local(remote_leg.destination),
                    remote_transfer::CopyOptions { buffer_size },
                    cancel,
                    updates_tx,
                )
                .await;
                let _ = tx.send(report);
            }),
        );

        let progress_weak = self.0.downgrade();
        let weak = self.0.downgrade();
        self.0.0.owner.with(|| {
            drop(spawn_local(async move {
                while updates_rx.changed().await.is_ok() {
                    let Some(ctx) = progress_weak.upgrade() else {
                        break;
                    };
                    let detail = {
                        let p = updates_rx.borrow();
                        format!(
                            "{} · {} · {}",
                            p.files,
                            EntryPresentation::format_size(p.bytes),
                            p.current
                        )
                    };
                    ctx.set_background_task_detail(
                        super::super::state::model::FILES_TASK_KEY,
                        Some(detail),
                    );
                }
            }));
            drop(spawn_local(async move {
                let Some(report) = rx.recv().await else {
                    drop(active);
                    return;
                };
                let Some(ctx) = weak.upgrade() else {
                    drop(active);
                    return;
                };
                for resource in report.completed {
                    if let Ok(name) = resource.name() {
                        let committed_path = remote_destination.join(name);
                        summary.committed.push(committed_path.clone());
                        summary.succeeded.push(committed_path);
                    }
                }
                summary.undo.extend(report.undo);
                for (item, err) in report.failures {
                    summary.failures.push(format!("{item}: {err}"));
                }
                summary.cancelled |= report.cancelled;
                let completion = if summary.cancelled {
                    BatchCompletion::Cancelled
                } else {
                    BatchCompletion::Finished
                };
                PasteOps(&ctx).complete_paste_summary(summary, destination, active, completion);
            }));
        });
    }

    fn complete_paste_summary(
        &self,
        summary: paste::Summary,
        destination: PathBuf,
        active: ActivePaste,
        completion: BatchCompletion,
    ) {
        let aborted = !completion.is_clean() || summary.cancelled;
        let failed_count = summary.failures.len();
        let whole_batch_succeeded = failed_count == 0
            && summary.clipboard_error.is_none()
            && !aborted
            && summary.skipped == 0
            && (!summary.succeeded.is_empty() || summary.merged_dirs > 0);
        active.drop.settle(if whole_batch_succeeded {
            DropOutcome::Completed
        } else {
            DropOutcome::Rejected
        });
        active.lease.finish();

        let lifecycle = Lifecycle(self.0);
        let mut changed_paths = vec![destination];
        changed_paths.extend(summary.succeeded.iter().cloned());
        changed_paths.extend(summary.committed.iter().cloned());
        changed_paths.extend(summary.touched_dirs.iter().cloned());
        changed_paths.extend(summary.undo.iter().flat_map(history::Step::paths));
        if active.history == HistoryPolicy::Record {
            let kind = summary.history_kind();
            let reset = summary.requires_history_reset();
            if reset {
                lifecycle.clear_history();
            }
            if !summary.non_undoable {
                lifecycle.record_history(history::Entry::new(kind, summary.undo));
            }
        }
        lifecycle.refresh_affected(&changed_paths);
        if !summary.committed.is_empty() {
            Navigator(self.0).reveal_paths(summary.committed);
        }

        if failed_count > 0 || summary.clipboard_error.is_some() || aborted {
            if aborted
                && failed_count == 0
                && summary.clipboard_error.is_none()
                && summary.succeeded.is_empty()
                && summary.merged_dirs == 0
            {
                self.0
                    .report_notice(i18n::text_untracked("paste-cancelled"));
            } else {
                let headline = if aborted && failed_count == 0 {
                    gds::t_untracked!(
                        "paste-aborted-partial",
                        completed = summary.succeeded.len() as i64
                    )
                } else {
                    gds::t_untracked!(
                        "transfer-partial",
                        succeeded = summary.succeeded.len() as i64,
                        failed = failed_count as i64
                    )
                };
                let mut details = summary.failures;
                if let Some(err) = summary.clipboard_error {
                    details.push(gds::t_untracked!("clipboard-update-failed", error = err));
                }
                let message = if details.is_empty() {
                    headline.clone()
                } else {
                    format!("{headline}\n{}", details.join("\n"))
                };
                self.0.report_notice(message);
                self.0.notify_if_unfocused(
                    "local-transfer",
                    i18n::text_untracked("transfer-notify-failed-title"),
                    headline,
                    true,
                );
            }
        } else if !summary.succeeded.is_empty() && summary.skipped > 0 {
            let message = if summary.mode == transfer::Mode::Move {
                gds::t_untracked!(
                    "move-done-skipped",
                    succeeded = summary.succeeded.len() as i64,
                    skipped = summary.skipped as i64
                )
            } else {
                gds::t_untracked!(
                    "copy-done-skipped",
                    succeeded = summary.succeeded.len() as i64,
                    skipped = summary.skipped as i64
                )
            };
            self.0.report_success(message.clone());
            self.0.notify_if_unfocused(
                "local-transfer",
                i18n::text_untracked("transfer-notify-title"),
                message,
                false,
            );
        } else if !summary.succeeded.is_empty() {
            let key = if summary.mode == transfer::Mode::Move {
                "move-done"
            } else {
                "copy-done"
            };
            let message = gds_i18n::count_untracked(key, summary.succeeded.len());
            self.0.report_success(message.clone());
            self.0.notify_if_unfocused(
                "local-transfer",
                i18n::text_untracked("transfer-notify-title"),
                message,
                false,
            );
        } else if summary.merged_dirs > 0 && summary.skipped == 0 {
            let message = gds_i18n::count_untracked("paste-merged", summary.merged_dirs);
            self.0.report_success(message.clone());
            self.0.notify_if_unfocused(
                "local-transfer",
                i18n::text_untracked("transfer-notify-title"),
                message,
                false,
            );
        } else if summary.skipped > 0 {
            self.0
                .report_info(gds_i18n::count_untracked("paste-skipped", summary.skipped));
        }
        self.0.focus_content();
    }
}
