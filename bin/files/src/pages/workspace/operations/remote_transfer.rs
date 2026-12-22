//! Interactive multi-pass remote copy/move orchestration with conflict dialogs, CAS cut cleanup,
//! connection locks, sleep inhibition, and dual-side local/remote tab refresh.

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use gds::i18n as gds_i18n;
use gds::service::remote::{self, Address};
use tokio::sync::{mpsc, watch};
use zgui::reactive::spawn_local;

use super::super::{
    navigation::Navigator,
    state::{
        context::CancellableTaskLease,
        model::{FILES_TASK_KEY, remote_task_key},
    },
};
use super::{
    archive::ArchiveOps,
    lifecycle::Lifecycle,
    paste::PasteOps,
    remote::{RemoteOps, classify_uri_payload, format_transfer_progress, remote_connection_keys},
};
use crate::{
    features::file_operations::{
        history,
        paste::PasteConflict,
        remote::{
            self as remote_transfer, RemoteStep, RemoteTransferJob, RemoteTransferReport, Resource,
        },
        transfer,
    },
    shared::{i18n, lib::clipboard},
};

/// Clipboard source ownership for CAS cleanup when a remote move finishes.
pub(super) enum RemotePasteOrigin {
    Copy,
    LocalCut(clipboard::Snapshot),
    UriCut(clipboard::UriSnapshot),
}

pub(super) struct RemoteTransferRequest {
    pub(super) task_key: String,
    pub(super) origin_tab: Option<u64>,
    pub(super) mode: transfer::Mode,
    pub(super) sources: Vec<Resource>,
    pub(super) destination: Resource,
    pub(super) origin: RemotePasteOrigin,
    pub(super) record_local_history: bool,
}

struct ActiveRemoteTransfer {
    origin_tab: Option<u64>,
    origin: RemotePasteOrigin,
    record_local_history: bool,
    lease: CancellableTaskLease,
    updates_tx: watch::Sender<remote_transfer::Progress>,
}

impl RemoteOps<'_> {
    /// Paste a remote or mixed URI clipboard payload (`Copy` or `Cut`) into a local directory.
    pub(super) fn paste_uri_payload_to_local(
        &self,
        snapshot: clipboard::UriSnapshot,
        destination: PathBuf,
    ) {
        let parsed = classify_uri_payload(&snapshot.uris);
        let is_cut = snapshot.mode == clipboard::Mode::Cut;
        if !parsed.archive.is_empty() && !is_cut {
            ArchiveOps(self.0).extract_uris_to_local(parsed.archive, destination.clone());
        }
        let Some(remote_resources) = self.resolve_remote_resources(parsed.remote) else {
            return;
        };
        match (parsed.local.is_empty(), remote_resources.is_empty()) {
            (true, true) => {}
            (false, true) if !is_cut => {
                PasteOps(self.0).start_copy_paste(destination, parsed.local);
            }
            (false, false) if !is_cut => {
                PasteOps(self.0).start_mixed_uri_paste(destination, parsed.local, remote_resources);
            }
            _ => {
                let mut sources: Vec<Resource> =
                    parsed.local.into_iter().map(Resource::Local).collect();
                sources.extend(remote_resources);
                let mode = if is_cut {
                    transfer::Mode::Move
                } else {
                    transfer::Mode::Copy
                };
                let origin = if is_cut {
                    RemotePasteOrigin::UriCut(snapshot)
                } else {
                    RemotePasteOrigin::Copy
                };
                self.run_remote_transfer(RemoteTransferRequest {
                    task_key: FILES_TASK_KEY.to_owned(),
                    origin_tab: None,
                    mode,
                    sources,
                    destination: Resource::Local(destination),
                    origin,
                    record_local_history: !is_cut,
                });
            }
        }
    }

    /// Paste a local file clipboard payload (`Copy` or `Cut`) into a remote folder.
    pub(super) fn paste_local_payload_to_remote(
        &self,
        snapshot: clipboard::Snapshot,
        tab_id: u64,
        address: Address,
        session: remote::Session,
    ) {
        if snapshot.paths.is_empty() {
            return;
        }
        let is_cut = snapshot.mode == clipboard::Mode::Cut;
        let sources = snapshot
            .paths
            .iter()
            .cloned()
            .map(Resource::Local)
            .collect();
        let mode = if is_cut {
            transfer::Mode::Move
        } else {
            transfer::Mode::Copy
        };
        let origin = if is_cut {
            RemotePasteOrigin::LocalCut(snapshot)
        } else {
            RemotePasteOrigin::Copy
        };
        self.run_remote_transfer(RemoteTransferRequest {
            task_key: remote_task_key(tab_id),
            origin_tab: Some(tab_id),
            mode,
            sources,
            destination: Resource::Remote { address, session },
            origin,
            record_local_history: false,
        });
    }

    /// Paste a remote or mixed URI clipboard payload (`Copy` or `Cut`) into a remote folder.
    pub(super) fn paste_uri_payload_to_remote(
        &self,
        snapshot: clipboard::UriSnapshot,
        tab_id: u64,
        address: Address,
        session: remote::Session,
    ) {
        let parsed = classify_uri_payload(&snapshot.uris);
        let has_archive = !parsed.archive.is_empty();
        let Some(remote_resources) = self.resolve_remote_resources(parsed.remote) else {
            return;
        };
        let mut sources: Vec<Resource> = parsed.local.into_iter().map(Resource::Local).collect();
        sources.extend(remote_resources);
        if sources.is_empty() {
            if has_archive {
                self.0
                    .report_notice(i18n::text_untracked("archive-paste-local-only"));
            }
            return;
        }
        let is_cut = snapshot.mode == clipboard::Mode::Cut;
        let mode = if is_cut {
            transfer::Mode::Move
        } else {
            transfer::Mode::Copy
        };
        let origin = if is_cut {
            RemotePasteOrigin::UriCut(snapshot)
        } else {
            RemotePasteOrigin::Copy
        };
        self.run_remote_transfer(RemoteTransferRequest {
            task_key: remote_task_key(tab_id),
            origin_tab: Some(tab_id),
            mode,
            sources,
            destination: Resource::Remote { address, session },
            origin,
            record_local_history: false,
        });
    }

    /// Validate all remote sessions upfront before launching any transfer so a disconnected host
    /// fails atomically instead of stranding half the batch.
    fn resolve_remote_resources(&self, addresses: Vec<Address>) -> Option<Vec<Resource>> {
        let mut resources = Vec::with_capacity(addresses.len());
        for address in addresses {
            let Some(session) = self.0.services().connector.session(&address) else {
                self.0
                    .report_notice(i18n::text_untracked("remote-connect-source"));
                return None;
            };
            resources.push(Resource::Remote { address, session });
        }
        Some(resources)
    }

    pub(super) fn run_remote_transfer(&self, request: RemoteTransferRequest) {
        let RemoteTransferRequest {
            task_key,
            origin_tab,
            mode,
            sources,
            destination,
            origin,
            record_local_history,
        } = request;
        if sources.is_empty() {
            return;
        }
        let count = sources.len();
        let label = gds_i18n::count_untracked("transfer-working", count);
        let Some(mut lease) = self.0.acquire_cancellable_task(task_key.clone(), label) else {
            self.0
                .report_notice(i18n::text_untracked("remote-task-running"));
            return;
        };
        lease.bind_remote_connections(remote_connection_keys(
            sources.iter().chain(std::iter::once(&destination)),
        ));
        let scope = self.0.scope();
        lease.begin_transfer_inhibit(&scope, i18n::text_untracked("transfer-inhibit-reason"));
        let buffer_size = self
            .0
            .services()
            .preferences
            .snapshot()
            .files
            .transfer
            .remote_buffer_bytes();
        let (updates_tx, updates_rx) = watch::channel(remote_transfer::Progress::default());
        self.0
            .bind_task_progress(task_key, updates_rx, format_transfer_progress);

        let job = RemoteTransferJob::new(
            mode,
            sources,
            destination,
            remote_transfer::CopyOptions { buffer_size },
        );
        let active = ActiveRemoteTransfer {
            origin_tab,
            origin,
            record_local_history,
            lease,
            updates_tx,
        };
        self.advance_remote_transfer(job, active);
    }

    fn advance_remote_transfer(&self, mut job: RemoteTransferJob, active: ActiveRemoteTransfer) {
        active.lease.set_on_cancel(None);
        let scope = self.0.scope();
        let cancel = active.lease.token();
        let updates_tx = active.updates_tx.clone();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let worker_scope = scope.clone();
        drop(scope.spawn_named("Remote file transfer step", async move {
            let step = job.step(worker_scope, cancel, updates_tx).await;
            let _ = tx.send((job, step));
        }));

        let weak = self.0.downgrade();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let outcome = rx.recv().await;
                let Some(ctx) = weak.upgrade() else {
                    drop(active);
                    return;
                };
                let Some((job, step)) = outcome else {
                    active.lease.finish();
                    return;
                };
                let ops = RemoteOps(&ctx);
                match step {
                    RemoteStep::Conflict(conflict) => {
                        if active.lease.is_cancelled() {
                            let report = job.abort_remaining();
                            ops.finish_remote_transfer(report, active);
                        } else {
                            ops.ask_remote_conflict(job, conflict, active);
                        }
                    }
                    RemoteStep::Finished(report) => {
                        ops.finish_remote_transfer(report, active);
                    }
                }
            }));
        });
    }

    fn ask_remote_conflict(
        &self,
        job: RemoteTransferJob,
        conflict: PasteConflict,
        active: ActiveRemoteTransfer,
    ) {
        let mode = job.mode();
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
                    let report = next_job.abort_remaining();
                    RemoteOps(&ctx).finish_remote_transfer(report, active);
                    return;
                }
                next_job.resolve_conflict(&conflict_for_resolve, resolution);
                RemoteOps(&ctx).advance_remote_transfer(next_job, active);
            },
            move || {
                let Some((cancelled_job, active)) = cancel_slot.borrow_mut().take() else {
                    return;
                };
                active.lease.set_on_cancel(None);
                let had_outcomes = cancelled_job.has_recorded_outcomes();
                let report = cancelled_job.abort_remaining();
                let Some(ctx) = cancel_weak.upgrade() else {
                    drop(active);
                    return;
                };
                if !had_outcomes {
                    active.lease.finish();
                    ctx.report_notice(i18n::text_untracked("paste-cancelled"));
                    ctx.restore_content_focus_if_idle();
                } else {
                    RemoteOps(&ctx).finish_remote_transfer(report, active);
                }
            },
        );

        let task_key = shared
            .borrow()
            .as_ref()
            .map(|(_, active)| active.lease.key().to_owned());
        if let Some(task_key) = task_key {
            let cancel_weak = self.0.downgrade();
            self.0.set_background_task_on_cancel(
                &task_key,
                Some(Rc::new(move || {
                    if let Some(ctx) = cancel_weak.upgrade() {
                        let _ = ctx.cancel_conflict_prompt(conflict_id);
                    }
                })),
            );
        }
    }

    fn finish_remote_transfer(&self, report: RemoteTransferReport, active: ActiveRemoteTransfer) {
        let ActiveRemoteTransfer {
            origin_tab,
            origin,
            record_local_history,
            lease,
            ..
        } = active;
        lease.finish();

        // Update clipboard via CAS before reporting so cut dimming clears immediately.
        let clipboard = self.0.services().clipboard.clone();
        match origin {
            RemotePasteOrigin::Copy => {}
            RemotePasteOrigin::LocalCut(snapshot) if !report.cut_completed_paths.is_empty() => {
                let completed = report.cut_completed_paths.clone();
                let weak = self.0.downgrade();
                self.0.services().owner.with(|| {
                    drop(spawn_local(async move {
                        if let Err(error) = clipboard.finish_cut(snapshot, completed).await
                            && let Some(ctx) = weak.upgrade()
                        {
                            ctx.report_notice(gds::t_untracked!(
                                "clipboard-update-failed",
                                error = error.to_string()
                            ));
                        }
                    }));
                });
            }
            RemotePasteOrigin::UriCut(snapshot) if !report.cut_completed_uris.is_empty() => {
                let completed = report.cut_completed_uris.clone();
                let weak = self.0.downgrade();
                self.0.services().owner.with(|| {
                    drop(spawn_local(async move {
                        if let Err(error) = clipboard.finish_uri_cut(snapshot, completed).await
                            && let Some(ctx) = weak.upgrade()
                        {
                            ctx.report_notice(gds::t_untracked!(
                                "clipboard-update-failed",
                                error = error.to_string()
                            ));
                        }
                    }));
                });
            }
            RemotePasteOrigin::LocalCut(_) | RemotePasteOrigin::UriCut(_) => {}
        }

        let lifecycle = Lifecycle(self.0);
        let undo = report.undo;
        if record_local_history && report.mode == transfer::Mode::Copy && !undo.is_empty() {
            lifecycle.record_history(history::Entry::new(history::Kind::Copy, undo));
        }

        let navigator = Navigator(self.0);
        if !report.touched_local_dirs.is_empty() {
            lifecycle.refresh_affected(&report.touched_local_dirs);
        }
        if !report.touched_remote_dirs.is_empty() {
            navigator.refresh_remote_locations(&report.touched_remote_dirs);
        } else if let Some(tab_id) = origin_tab {
            let open = self
                .0
                .read_untracked(|state| state.tabs.iter().any(|tab| tab.id == tab_id));
            if open {
                navigator.refresh_tab(tab_id);
            }
        }

        self.report_remote_transfer_outcome(
            report.mode,
            report.cancelled,
            report.completed_count,
            report.skipped,
            report.merged_dirs,
            report.failures,
        );
        self.0.restore_content_focus_if_idle();
    }

    fn report_remote_transfer_outcome(
        &self,
        mode: transfer::Mode,
        cancelled: bool,
        completed_count: usize,
        skipped: usize,
        merged_dirs: usize,
        failures: Vec<(String, String)>,
    ) {
        if cancelled {
            let message = if completed_count == 0 && failures.is_empty() {
                i18n::text_untracked("paste-cancelled")
            } else {
                i18n::text_untracked("remote-cancelled")
            };
            self.0.report_notice(message);
            return;
        }
        if !failures.is_empty() {
            let headline = gds::t_untracked!(
                "transfer-partial",
                succeeded = completed_count as i64,
                failed = failures.len() as i64
            );
            let details: Vec<String> = failures
                .into_iter()
                .map(|(item, err)| format!("{item}: {err}"))
                .collect();
            self.0
                .report_notice(format!("{headline}\n{}", details.join("\n")));
            self.0.notify_if_unfocused(
                "remote-transfer",
                i18n::text_untracked("transfer-notify-failed-title"),
                headline,
                true,
            );
            return;
        }
        if completed_count == 0 && skipped == 0 && merged_dirs == 0 {
            return;
        }
        let message = if completed_count > 0 && skipped > 0 {
            if mode == transfer::Mode::Move {
                gds::t_untracked!(
                    "move-done-skipped",
                    succeeded = completed_count as i64,
                    skipped = skipped as i64
                )
            } else {
                gds::t_untracked!(
                    "copy-done-skipped",
                    succeeded = completed_count as i64,
                    skipped = skipped as i64
                )
            }
        } else if completed_count > 0 {
            let key = if mode == transfer::Mode::Move {
                "move-done"
            } else {
                "copy-done"
            };
            gds_i18n::count_untracked(key, completed_count)
        } else if merged_dirs > 0 {
            gds_i18n::count_untracked("paste-merged", merged_dirs)
        } else {
            gds_i18n::count_untracked("paste-skipped", skipped)
        };
        self.0.report_success(message.clone());
        self.0.notify_if_unfocused(
            "remote-transfer",
            i18n::text_untracked("transfer-notify-title"),
            message,
            false,
        );
    }
}
