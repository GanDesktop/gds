//! Archive extraction, paste-extract from `archive://` URIs, and Phase 2 archive creation.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
    ffi::OsStr,
    path::{Path, PathBuf},
    rc::Rc,
};

use gds::i18n as gds_i18n;
use gds::service::archive::{
    ArchiveAddress, ArchivePath, ConflictPolicy, CreateOptions, Progress, WriteFormat,
};
use tokio::sync::{mpsc, watch};
use zgui::reactive::spawn_local;

use super::super::{
    navigation::Navigator,
    state::{
        context::Context,
        model::{CompressRequest, Contents, Row, archive_task_key},
    },
};
use super::{lifecycle::Lifecycle, remote::RemoteOps};
use crate::{
    entities::file::ui::EntryPresentation,
    features::{
        file_operations::{
            archive::{
                ArchiveConflictPrompt, CreateOutcome, CreateRequest, ExtractDestination,
                ExtractOutcome, ExtractRequest, ExtractScope, default_archive_name, run_create,
                run_extract_interactive, unique_archive_destination,
            },
            transfer,
        },
        pick_files,
    },
    shared::i18n,
};

#[derive(Default)]
struct BatchAccum {
    extracted: usize,
    skipped: usize,
    reveal_paths: Vec<PathBuf>,
    refresh_dirs: Vec<PathBuf>,
}

/// Formats an archive extraction or creation progress snapshot for the footer Tasks popover.
pub(in crate::pages::workspace) fn format_archive_progress(progress: &Progress) -> Option<String> {
    let mut parts = Vec::with_capacity(3);
    if progress.entries_total > 0 {
        parts.push(format!(
            "{}/{}",
            progress.entries_done, progress.entries_total
        ));
    } else if progress.entries_done > 0 {
        parts.push(progress.entries_done.to_string());
    }
    if progress.bytes_done > 0 {
        let done = EntryPresentation::format_size(progress.bytes_done);
        if let Some(total) = progress.bytes_total.filter(|total| *total > 0) {
            let pct = u128::from(progress.bytes_done)
                .saturating_mul(100)
                .checked_div(u128::from(total))
                .unwrap_or(0)
                .min(100);
            parts.push(format!(
                "{pct}% · {done} / {}",
                EntryPresentation::format_size(total)
            ));
        } else {
            parts.push(done);
        }
    }
    if let Some(item) = progress.current_item.as_deref().filter(|s| !s.is_empty()) {
        parts.push(item.to_owned());
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Groups copied `archive://` URIs into ordered extraction requests preserving each entry's
/// immediate parent directory as `strip_prefix` so items paste directly into `destination`.
pub(super) fn group_archive_uris(
    addresses: Vec<ArchiveAddress>,
    destination: &Path,
) -> Vec<ExtractRequest> {
    let mut requests: Vec<ExtractRequest> = Vec::new();
    let mut group_indices: HashMap<(PathBuf, Option<ArchivePath>), usize> = HashMap::new();
    let mut group_seen: Vec<HashSet<ArchivePath>> = Vec::new();

    for addr in addresses {
        let archive_path = addr.archive_path().to_path_buf();
        if addr.inner().is_root() {
            requests.push(ExtractRequest {
                archive_path,
                scope: ExtractScope::All,
                destination: ExtractDestination::Directory(destination.to_path_buf()),
                password: None,
                conflict: ConflictPolicy::Rename,
            });
            group_seen.push(HashSet::new());
            continue;
        }
        let strip_prefix = addr.inner().parent().filter(|parent| !parent.is_root());
        let key = (archive_path.clone(), strip_prefix.clone());
        let entry_path = addr.inner().clone();
        if let Some(&idx) = group_indices.get(&key) {
            if group_seen[idx].insert(entry_path.clone())
                && let ExtractScope::Selected { entries, .. } = &mut requests[idx].scope
            {
                entries.push(entry_path);
            }
        } else {
            let idx = requests.len();
            let mut seen = HashSet::new();
            seen.insert(entry_path.clone());
            group_indices.insert(key, idx);
            group_seen.push(seen);
            requests.push(ExtractRequest {
                archive_path,
                scope: ExtractScope::Selected {
                    entries: vec![entry_path],
                    strip_prefix,
                },
                destination: ExtractDestination::Directory(destination.to_path_buf()),
                password: None,
                conflict: ConflictPolicy::Rename,
            });
        }
    }
    requests
}

fn archive_start_dir(ctx: &Context, archive_path: &Path) -> PathBuf {
    archive_path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| ctx.read_untracked(|state| state.home.clone()))
}

fn directory_picker_options() -> pick_files::Options {
    pick_files::Options {
        directory: true,
        multiple: false,
        ..pick_files::Options::new(Vec::new(), false)
    }
}

pub(in crate::pages::workspace) struct ArchiveOps<'a>(pub &'a Context);

impl ArchiveOps<'_> {
    pub(in crate::pages::workspace) fn extract_here(&self, archive_path: PathBuf) {
        self.start_extract_request(ExtractRequest {
            archive_path,
            scope: ExtractScope::All,
            destination: ExtractDestination::Here,
            password: None,
            conflict: ConflictPolicy::Rename,
        });
    }

    pub(in crate::pages::workspace) fn extract_to_picker(&self, archive_path: PathBuf) {
        let start = archive_start_dir(self.0, &archive_path);
        RemoteOps(self.0).open_transfer_picker_at(
            i18n::text_untracked("archive-extract-to"),
            start,
            directory_picker_options(),
            move |ctx, paths| {
                let Some(dest) = paths.into_iter().next() else {
                    return;
                };
                ArchiveOps(ctx).start_extract_request(ExtractRequest {
                    archive_path: archive_path.clone(),
                    scope: ExtractScope::All,
                    destination: ExtractDestination::Directory(dest),
                    password: None,
                    conflict: ConflictPolicy::Rename,
                });
            },
        );
    }

    pub(in crate::pages::workspace) fn extract_all_from_tab(&self) {
        let target = self.0.read_untracked(|state| match &state.tab().contents {
            Contents::Archive { address, index, .. } => {
                let _ = address;
                Some(index.archive_path().to_path_buf())
            }
            _ => None,
        });
        let Some(archive_path) = target else {
            return;
        };
        let start = archive_start_dir(self.0, &archive_path);
        RemoteOps(self.0).open_transfer_picker_at(
            i18n::text_untracked("archive-extract-all"),
            start,
            directory_picker_options(),
            move |ctx, paths| {
                let Some(dest) = paths.into_iter().next() else {
                    return;
                };
                ArchiveOps(ctx).start_extract_request(ExtractRequest {
                    archive_path: archive_path.clone(),
                    scope: ExtractScope::All,
                    destination: ExtractDestination::Directory(dest),
                    password: None,
                    conflict: ConflictPolicy::Rename,
                });
            },
        );
    }

    pub(in crate::pages::workspace) fn extract_selected_from_tab(&self) {
        let target = self.0.read_untracked(|state| {
            let tab = state.tab();
            let Contents::Archive { address, .. } = &tab.contents else {
                return None;
            };
            let entries: Vec<ArchivePath> = tab
                .selected()
                .into_iter()
                .filter_map(|row| match row {
                    Row::Archive(item) => Some(item.meta.inner_path),
                    _ => None,
                })
                .collect();
            if entries.is_empty() {
                return None;
            }
            let strip_prefix = (!address.inner().is_root()).then(|| address.inner().clone());
            Some((address.archive_path().to_path_buf(), entries, strip_prefix))
        });
        let Some((archive_path, entries, strip_prefix)) = target else {
            return;
        };
        let start = archive_start_dir(self.0, &archive_path);
        RemoteOps(self.0).open_transfer_picker_at(
            i18n::text_untracked("archive-extract-selected"),
            start,
            directory_picker_options(),
            move |ctx, paths| {
                let Some(dest) = paths.into_iter().next() else {
                    return;
                };
                ArchiveOps(ctx).start_extract_request(ExtractRequest {
                    archive_path: archive_path.clone(),
                    scope: ExtractScope::Selected {
                        entries: entries.clone(),
                        strip_prefix: strip_prefix.clone(),
                    },
                    destination: ExtractDestination::Directory(dest),
                    password: None,
                    conflict: ConflictPolicy::Rename,
                });
            },
        );
    }

    pub(in crate::pages::workspace) fn extract_uris_to_local(
        &self,
        addresses: Vec<ArchiveAddress>,
        destination: PathBuf,
    ) {
        let batches = group_archive_uris(addresses, &destination);
        if batches.is_empty() {
            return;
        }
        let tab_id = self.0.read_untracked(|state| state.tab().id);
        self.run_extract_batches(
            archive_task_key(tab_id),
            VecDeque::from(batches),
            BatchAccum::default(),
        );
    }

    pub(in crate::pages::workspace) fn start_extract_request(&self, request: ExtractRequest) {
        let tab_id = self.0.read_untracked(|state| state.tab().id);
        let mut queue = VecDeque::with_capacity(1);
        queue.push_back(request);
        self.run_extract_batches(archive_task_key(tab_id), queue, BatchAccum::default());
    }

    fn run_extract_batches(
        &self,
        task_key: String,
        mut remaining: VecDeque<ExtractRequest>,
        mut accum: BatchAccum,
    ) {
        let Some(current) = remaining.pop_front() else {
            self.finish_extract_batches(accum, None);
            return;
        };
        if self.0.is_background_task_busy_untracked(&task_key) {
            self.0
                .report_notice(i18n::text_untracked("archive-task-running"));
            return;
        }
        let Some(mut lease) = self
            .0
            .acquire_cancellable_task(task_key.clone(), i18n::text_untracked("archive-extracting"))
        else {
            self.0
                .report_notice(i18n::text_untracked("archive-task-running"));
            return;
        };
        let scope = self.0.scope();
        lease.begin_transfer_inhibit(&scope, i18n::text_untracked("transfer-inhibit-reason"));
        let cancel = lease.token();
        let cache = self.0.services().archives.clone();
        let (updates_tx, updates_rx) = watch::channel(Progress::default());
        self.0
            .bind_task_progress(task_key.clone(), updates_rx, format_archive_progress);

        let archive_name = current
            .archive_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| current.archive_path.display().to_string());
        self.0
            .set_background_task_detail(&task_key, Some(archive_name));

        let (conflict_tx, mut conflict_rx) = mpsc::unbounded_channel();
        let active_conflict_id: Rc<Cell<Option<u64>>> = Rc::new(Cell::new(None));
        {
            let cancel_conflict_id = Rc::clone(&active_conflict_id);
            let cancel_weak = self.0.downgrade();
            lease.set_on_cancel(Some(Rc::new(move || {
                if let Some(id) = cancel_conflict_id.take()
                    && let Some(ctx) = cancel_weak.upgrade()
                {
                    let _ = ctx.cancel_conflict_prompt(id);
                }
            })));
        }

        let weak = self.0.downgrade();
        let current_for_retry = current.clone();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let mut extract_fut = std::pin::pin!(run_extract_interactive(
                    scope,
                    cache,
                    current,
                    cancel.clone(),
                    updates_tx,
                    Some(conflict_tx),
                ));
                let outcome = loop {
                    enum Step {
                        Done(ExtractOutcome),
                        Prompt(Option<ArchiveConflictPrompt>),
                    }
                    let step = tokio::select! {
                        res = &mut extract_fut => Step::Done(res),
                        prompt = conflict_rx.recv() => Step::Prompt(prompt),
                    };
                    match step {
                        Step::Done(outcome) => break outcome,
                        Step::Prompt(None) => break extract_fut.await,
                        Step::Prompt(Some(prompt)) => {
                            if cancel.is_cancelled() {
                                drop(prompt.reply);
                                continue;
                            }
                            let Some(ctx) = weak.upgrade() else {
                                drop(prompt.reply);
                                continue;
                            };
                            let reply_slot = Rc::new(RefCell::new(Some(prompt.reply)));
                            let reply_resolve = Rc::clone(&reply_slot);
                            let reply_cancel = Rc::clone(&reply_slot);
                            let id_on_resolve = Rc::clone(&active_conflict_id);
                            let id_on_cancel = Rc::clone(&active_conflict_id);
                            let conflict_id = ctx.conflict_prompt(
                                transfer::Mode::Copy,
                                prompt.conflict,
                                move |resolution| {
                                    id_on_resolve.set(None);
                                    let tx = reply_resolve.borrow_mut().take();
                                    if let Some(tx) = tx {
                                        let _ = tx.try_send(Some(resolution));
                                    }
                                },
                                move || {
                                    id_on_cancel.set(None);
                                    let tx = reply_cancel.borrow_mut().take();
                                    if let Some(tx) = tx {
                                        let _ = tx.try_send(None);
                                    }
                                },
                            );
                            active_conflict_id.set(Some(conflict_id));
                            if cancel.is_cancelled() {
                                active_conflict_id.set(None);
                                let _ = ctx.cancel_conflict_prompt(conflict_id);
                            }
                        }
                    }
                };
                if let Some(id) = active_conflict_id.take()
                    && let Some(ctx) = weak.upgrade()
                {
                    let _ = ctx.cancel_conflict_prompt(id);
                }
                lease.set_on_cancel(None);
                lease.finish();
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                match outcome {
                    ExtractOutcome::Completed(done) => {
                        accum.extracted += done.extracted.len();
                        accum.skipped += done.skipped.len();
                        for path in done.reveal_paths {
                            if !accum.reveal_paths.contains(&path) {
                                accum.reveal_paths.push(path);
                            }
                        }
                        if !accum.refresh_dirs.contains(&done.destination_dir) {
                            accum.refresh_dirs.push(done.destination_dir);
                        }
                        if remaining.is_empty() {
                            ArchiveOps(&ctx).finish_extract_batches(accum, None);
                        } else {
                            ArchiveOps(&ctx).run_extract_batches(task_key, remaining, accum);
                        }
                    }
                    ExtractOutcome::PasswordRequired | ExtractOutcome::WrongPassword => {
                        let wrong = matches!(outcome, ExtractOutcome::WrongPassword);
                        let retry_path = current_for_retry.archive_path.clone();
                        let initial_error = if wrong {
                            ctx.services().archives.clear_password(&retry_path);
                            Some(i18n::text_untracked("archive-password-wrong"))
                        } else {
                            None
                        };
                        remaining.push_front(current_for_retry);
                        let retry_weak = ctx.downgrade();
                        let prompt_path = retry_path.clone();
                        let pending = std::cell::RefCell::new(Some((remaining, accum)));
                        ctx.archive_password_prompt(&prompt_path, initial_error, move |response| {
                            let Some((queue, accum)) = pending.borrow_mut().take() else {
                                return;
                            };
                            let Some(ctx) = retry_weak.upgrade() else {
                                return;
                            };
                            let Some(password) = response else {
                                if accum.extracted > 0 || accum.skipped > 0 {
                                    ArchiveOps(&ctx).finish_extract_batches(accum, None);
                                } else {
                                    ctx.restore_content_focus_if_idle();
                                }
                                return;
                            };
                            ctx.services().archives.set_password(&retry_path, password);
                            ArchiveOps(&ctx).run_extract_batches(task_key.clone(), queue, accum);
                        });
                    }
                    ExtractOutcome::Cancelled => {
                        ArchiveOps(&ctx).finish_extract_batches(
                            accum,
                            Some(i18n::text_untracked("archive-extract-cancelled")),
                        );
                    }
                    ExtractOutcome::Failed(error) => {
                        ArchiveOps(&ctx).finish_extract_batches(
                            accum,
                            Some(gds::t_untracked!("archive-extract-failed", error = error)),
                        );
                    }
                }
            }));
        });
    }

    fn finish_extract_batches(&self, accum: BatchAccum, terminal_notice: Option<String>) {
        if !accum.reveal_paths.is_empty() {
            Navigator(self.0).reveal_paths(accum.reveal_paths);
        }
        if !accum.refresh_dirs.is_empty() {
            Lifecycle(self.0).refresh_affected(&accum.refresh_dirs);
        }
        if let Some(notice) = terminal_notice {
            self.0.report_notice(notice.clone());
            self.0.notify_if_unfocused(
                "archive-extract",
                i18n::text_untracked("archive-extract-notify-failed-title"),
                notice,
                true,
            );
            self.0.restore_content_focus_if_idle();
            return;
        }
        let message = if accum.skipped > 0 {
            gds::t_untracked!(
                "archive-extract-done-skipped",
                succeeded = accum.extracted as i64,
                skipped = accum.skipped as i64
            )
        } else {
            gds_i18n::count_untracked("archive-extract-done", accum.extracted)
        };
        self.0.report_success(message.clone());
        self.0.notify_if_unfocused(
            "archive-extract",
            i18n::text_untracked("archive-extract-notify-title"),
            message,
            false,
        );
        self.0.restore_content_focus_if_idle();
    }

    pub(in crate::pages::workspace) fn open_compress_dialog(&self, sources: Vec<PathBuf>) {
        if sources.is_empty() || self.0.read_untracked(|state| state.picker.is_some()) {
            return;
        }
        let parent_dir = sources[0]
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .or_else(|| {
                self.0
                    .read_untracked(|state| state.tab().navigation.path().map(Path::to_path_buf))
            })
            .unwrap_or_else(|| self.0.read_untracked(|state| state.home.clone()));
        let initial_format = WriteFormat::Zip;
        let initial_name = default_archive_name(&sources, initial_format)
            .to_string_lossy()
            .into_owned();
        let weak = self.0.downgrade();
        let sources_for_submit = sources.clone();
        let parent_for_submit = parent_dir.clone();
        self.0.compress_prompt(CompressRequest {
            sources,
            initial_name,
            initial_format,
            submit: std::rc::Rc::new(move |submission| {
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                ArchiveOps(&ctx).start_create(
                    sources_for_submit.clone(),
                    parent_for_submit.clone(),
                    submission.file_name,
                    submission.options,
                );
            }),
        });
    }

    pub(in crate::pages::workspace) fn start_create(
        &self,
        sources: Vec<PathBuf>,
        parent_dir: PathBuf,
        file_name: String,
        options: CreateOptions,
    ) {
        let tab_id = self.0.read_untracked(|state| state.tab().id);
        let task_key = archive_task_key(tab_id);
        let Some(mut lease) = self.0.acquire_cancellable_task(
            task_key.clone(),
            i18n::text_untracked("archive-compress-working"),
        ) else {
            self.0
                .report_notice(i18n::text_untracked("archive-task-running"));
            return;
        };
        let scope = self.0.scope();
        lease.begin_transfer_inhibit(&scope, i18n::text_untracked("transfer-inhibit-reason"));
        let cancel = lease.token();
        let (updates_tx, updates_rx) = watch::channel(Progress::default());
        self.0
            .bind_task_progress(task_key.clone(), updates_rx, format_archive_progress);
        self.0
            .set_background_task_detail(&task_key, Some(file_name.clone()));

        let weak = self.0.downgrade();
        let dest_parent = parent_dir.clone();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let dest_parent_task = dest_parent.clone();
                let name_task = file_name.clone();
                let destination = scope
                    .spawn_blocking_named("Resolve unique archive path", move || {
                        unique_archive_destination(&dest_parent_task, OsStr::new(&name_task))
                    })
                    .await;
                let outcome = match destination {
                    Ok(destination) => {
                        run_create(
                            scope,
                            CreateRequest {
                                sources,
                                destination,
                                options,
                            },
                            cancel,
                            updates_tx,
                        )
                        .await
                    }
                    Err(err) => CreateOutcome::Failed(err.to_string()),
                };
                lease.finish();
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                match outcome {
                    CreateOutcome::Completed(report) => {
                        let name = report
                            .destination
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or(file_name);
                        Navigator(&ctx).reveal_paths(vec![report.destination]);
                        Lifecycle(&ctx).refresh_affected(&[dest_parent]);
                        let message = gds::t_untracked!("archive-compress-done", name = name);
                        ctx.report_success(message.clone());
                        ctx.notify_if_unfocused(
                            "archive-compress",
                            i18n::text_untracked("archive-compress-notify-title"),
                            message,
                            false,
                        );
                    }
                    CreateOutcome::Cancelled => {
                        ctx.report_notice(i18n::text_untracked("archive-compress-cancelled"));
                    }
                    CreateOutcome::Failed(error) => {
                        let message = gds::t_untracked!("archive-compress-failed", error = error);
                        ctx.report_notice(message.clone());
                        ctx.notify_if_unfocused(
                            "archive-compress",
                            i18n::text_untracked("archive-compress-notify-failed-title"),
                            message,
                            true,
                        );
                    }
                }
                ctx.restore_content_focus_if_idle();
            }));
        });
    }
}

#[cfg(test)]
mod tests;
