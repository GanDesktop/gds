//! Local filesystem mutations: folder/file/symlink creation, rename, delete, undo/redo, and copy.

use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use gds::i18n as gds_i18n;
use gds::ui::IconName;
use tokio::sync::mpsc;
use zgui::reactive::spawn_local;

use super::super::{
    navigation::Navigator,
    projection::Rows,
    state::{
        context::Context,
        model::{ConfirmOptions, Contents, Row, Tab, remote_task_key},
        name_form::{NameForm, NamePurpose},
    },
};
use super::lifecycle::{Lifecycle, freeze_name_preview, next_free_remote_name};
use crate::{
    entities::{file::directory, location::Location},
    features::file_operations::{
        Batch, Kind as DeleteKind, history, names, new_folder, recycle, rename, templates,
    },
    shared::{i18n, lib::clipboard},
};

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(super) enum CopyTarget {
    Empty,
    Remote(Vec<String>),
    Archive(Vec<String>),
    Local(Vec<PathBuf>),
}

pub(super) fn resolve_copy_target(tab: &Tab) -> CopyTarget {
    let selected = tab.selected();
    if selected.is_empty() || matches!(tab.contents, Contents::Trash(_)) {
        return CopyTarget::Empty;
    }
    if matches!(tab.contents, Contents::Remote { .. }) {
        let uris: Vec<String> = selected
            .into_iter()
            .filter_map(|row| match row {
                Row::Remote(entry) => Some(entry.address.uri().to_owned()),
                _ => None,
            })
            .collect();
        return if uris.is_empty() {
            CopyTarget::Empty
        } else {
            CopyTarget::Remote(uris)
        };
    }
    if matches!(tab.contents, Contents::Archive { .. }) {
        let uris: Vec<String> = selected
            .into_iter()
            .filter_map(|row| match row {
                Row::Archive(entry) => Some(entry.address.uri()),
                _ => None,
            })
            .collect();
        return if uris.is_empty() {
            CopyTarget::Empty
        } else {
            CopyTarget::Archive(uris)
        };
    }
    let paths: Vec<PathBuf> = selected
        .into_iter()
        .filter_map(|row| row.live_local_path().map(Path::to_path_buf))
        .collect();
    if paths.is_empty() {
        CopyTarget::Empty
    } else {
        CopyTarget::Local(paths)
    }
}

pub(in crate::pages::workspace) struct LocalOps<'a>(pub &'a Context);

impl LocalOps<'_> {
    pub(in crate::pages::workspace) fn new_folder(&self) {
        enum NewFolderTarget {
            Local {
                directory: PathBuf,
                folder_label: String,
                reserved: HashSet<OsString>,
            },
            Remote {
                tab_id: u64,
                parent_address: gds::service::remote::Address,
                session: gds::service::remote::Session,
                folder_label: String,
                reserved: HashSet<String>,
            },
        }

        let rows = Rows(self.0);
        let target = self.0.read_untracked(|state| {
            let tab = state.tab();
            if tab.navigation.is_loading() {
                return None;
            }
            match &tab.contents {
                Contents::Directory => {
                    if self.0.is_files_task_busy_untracked() {
                        return None;
                    }
                    let directory = tab.navigation.path()?.to_path_buf();
                    let folder_label = rows.location_title(tab.navigation.location());
                    let reserved: HashSet<OsString> = tab
                        .navigation
                        .directory_entries()
                        .map(|entries| entries.iter().map(|entry| entry.name.clone()).collect())
                        .unwrap_or_default();
                    Some(NewFolderTarget::Local {
                        directory,
                        folder_label,
                        reserved,
                    })
                }
                Contents::Remote { listing, session } => {
                    if self.0.is_files_task_busy_untracked()
                        || self
                            .0
                            .is_background_task_busy_untracked(&remote_task_key(tab.id))
                    {
                        return None;
                    }
                    let folder_label = rows.location_title(tab.navigation.location());
                    let reserved: HashSet<String> = listing
                        .entries
                        .iter()
                        .map(|entry| entry.name.clone())
                        .collect();
                    Some(NewFolderTarget::Remote {
                        tab_id: tab.id,
                        parent_address: listing.address.clone(),
                        session: session.clone(),
                        folder_label,
                        reserved,
                    })
                }
                _ => None,
            }
        });

        let Some(target) = target else {
            return;
        };

        match target {
            NewFolderTarget::Local {
                directory,
                folder_label,
                reserved,
            } => {
                let default_name = i18n::text_untracked("new-folder-default-name");
                let suggestion = names::free_name_in_memory(OsStr::new(&default_name), &reserved)
                    .unwrap_or_else(|_| OsString::from(&default_name));
                let title = gds::t_untracked!("new-folder-title", folder = folder_label);
                let form = NameForm::new(NamePurpose::NewFolder, title, suggestion);
                let weak = self.0.downgrade();
                self.0.name_form(form, move |name| {
                    let Some(ctx) = weak.upgrade() else {
                        return;
                    };
                    let Some(lease) = Lifecycle(&ctx)
                        .acquire_operation(&i18n::text_untracked("new-folder-working"))
                    else {
                        return;
                    };
                    let cancel = lease.token();
                    let parent = directory.clone();
                    let request = new_folder::Request {
                        directory: parent.clone(),
                        name,
                    };
                    let task = request.spawn(&ctx.scope(), cancel);
                    let weak = ctx.downgrade();
                    ctx.services().owner.with(|| {
                        drop(spawn_local(async move {
                            let result = task.await;
                            lease.finish();
                            let Some(ctx) = weak.upgrade() else {
                                return;
                            };
                            let lifecycle = Lifecycle(&ctx);
                            match result {
                                Ok(Ok(created)) => {
                                    let label = created
                                        .path
                                        .file_name()
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_default();
                                    if let Some(expected) = created.snapshot {
                                        lifecycle.record_history(history::Entry::new(
                                            history::Kind::NewFolder,
                                            vec![history::Step::trash_empty_directory(
                                                created.path.clone(),
                                                expected,
                                            )],
                                        ));
                                    }
                                    Navigator(&ctx).reveal_paths(vec![created.path.clone()]);
                                    lifecycle.refresh_affected(&[parent]);
                                    ctx.report_success(gds::t_untracked!(
                                        "new-folder-done",
                                        name = label
                                    ));
                                    ctx.restore_content_focus_if_idle();
                                }
                                Ok(Err(error)) => {
                                    let message = match error {
                                        new_folder::Error::Exists { name, .. } => {
                                            gds::t_untracked!("new-folder-exists", name = name)
                                        }
                                        other => gds::t_untracked!(
                                            "new-folder-failed",
                                            error = other.to_string()
                                        ),
                                    };
                                    ctx.report_notice(message);
                                }
                                Err(error) => {
                                    ctx.report_notice(gds::t_untracked!(
                                        "new-folder-failed",
                                        error = error.to_string()
                                    ));
                                }
                            }
                        }));
                    });
                });
            }
            NewFolderTarget::Remote {
                tab_id,
                parent_address,
                session,
                folder_label,
                reserved,
            } => {
                let default_name = i18n::text_untracked("new-folder-default-name");
                let suggestion = next_free_remote_name(&default_name, &reserved);
                let title = gds::t_untracked!("new-folder-title", folder = folder_label);
                let form = NameForm::new(NamePurpose::NewFolder, title, OsString::from(suggestion));
                let weak = self.0.downgrade();
                self.0.name_form(form, move |os_name| {
                    let Some(ctx) = weak.upgrade() else {
                        return;
                    };
                    let Some(name_str) = os_name.to_str() else {
                        ctx.report_notice(i18n::text_untracked("rename-not-text"));
                        return;
                    };
                    let Ok(child_address) = parent_address.child(name_str) else {
                        ctx.report_notice(i18n::text_untracked("rename-error-invalid"));
                        return;
                    };
                    let task_key = remote_task_key(tab_id);
                    // Remote mkdir is a single atomic RPC that cannot be cancelled truthfully once sent.
                    let Some(lease) = ctx
                        .acquire_atomic_task(task_key, i18n::text_untracked("new-folder-working"))
                    else {
                        return;
                    };
                    lease.bind_remote_connections(vec![parent_address.connection_key()]);
                    let session = session.clone();
                    let parent_location = Location::Remote(parent_address.clone());
                    let display_name = name_str.to_owned();
                    let (tx, mut rx) = mpsc::unbounded_channel();
                    drop(ctx.scope().spawn_named("Create remote folder", async move {
                        let result = session.mkdir(&child_address).await;
                        let _ = tx.send(result);
                    }));
                    let weak = ctx.downgrade();
                    ctx.services().owner.with(|| {
                        drop(spawn_local(async move {
                            let result = rx.recv().await;
                            lease.finish();
                            let Some(result) = result else {
                                return;
                            };
                            let Some(ctx) = weak.upgrade() else {
                                return;
                            };
                            match result {
                                Ok(()) => {
                                    Navigator(&ctx).refresh_location(&parent_location);
                                    ctx.report_success(gds::t_untracked!(
                                        "new-folder-done",
                                        name = display_name
                                    ));
                                }
                                Err(error) => {
                                    ctx.report_notice(gds::t_untracked!(
                                        "new-folder-failed",
                                        error = error.to_string()
                                    ));
                                }
                            }
                            ctx.restore_content_focus_if_idle();
                        }));
                    });
                });
            }
        }
    }

    pub(in crate::pages::workspace) fn create_from_template(
        &self,
        directory: PathBuf,
        template: PathBuf,
    ) {
        if self.0.services().volumes.removal_in_progress(&directory)
            || self.0.is_files_task_busy_untracked()
            || self
                .0
                .read_untracked(|state| state.tab().navigation.is_loading())
        {
            return;
        }
        let Some(lease) =
            Lifecycle(self.0).acquire_operation(&i18n::text_untracked("template-create-working"))
        else {
            return;
        };
        let cancel = lease.token();
        let parent = directory.clone();
        let request = templates::Request {
            template,
            directory,
        };
        let task = request.spawn(&self.0.scope(), cancel);
        let weak = self.0.downgrade();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let result = task.await;
                lease.finish();
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                let lifecycle = Lifecycle(&ctx);
                match result {
                    Ok(Ok(created)) => {
                        let label = created
                            .path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        if recycle::supported()
                            && let Some(expected) = created.snapshot
                        {
                            lifecycle.record_history(history::Entry::new(
                                history::Kind::NewFile,
                                vec![history::Step::trash(created.path.clone(), expected)],
                            ));
                        }
                        Navigator(&ctx).reveal_paths(vec![created.path.clone()]);
                        lifecycle.refresh_affected(&[parent]);
                        if created.warnings.is_empty() {
                            ctx.report_success(gds::t_untracked!(
                                "template-create-done",
                                name = label
                            ));
                        } else {
                            ctx.report_notice(gds::t_untracked!(
                                "template-create-warning",
                                name = label,
                                warnings = created.warnings.join("; ")
                            ));
                        }
                        ctx.restore_content_focus_if_idle();
                    }
                    Ok(Err(templates::Error::Cancelled)) => {
                        ctx.report_notice(i18n::text_untracked("template-create-cancelled"));
                    }
                    Ok(Err(error)) => {
                        ctx.report_notice(gds::t_untracked!(
                            "template-create-failed",
                            error = error.to_string()
                        ));
                    }
                    Err(error) => {
                        ctx.report_notice(gds::t_untracked!(
                            "template-create-failed",
                            error = error.to_string()
                        ));
                    }
                }
            }));
        });
    }

    #[cfg(unix)]
    pub(in crate::pages::workspace) fn create_symlink(&self, target: PathBuf) {
        if self.0.is_files_task_busy_untracked() {
            return;
        }
        let directory = self.0.read_untracked(|state| {
            let tab = state.tab();
            if !matches!(tab.contents, Contents::Directory) || tab.navigation.is_loading() {
                return None;
            }
            tab.navigation.path().map(Path::to_path_buf)
        });
        let Some(directory) = directory else {
            return;
        };
        if self.0.services().volumes.removal_in_progress(&directory) {
            return;
        }
        let Some(lease) =
            Lifecycle(self.0).acquire_operation(&i18n::text_untracked("create-symlink-working"))
        else {
            return;
        };
        let cancel = lease.token();
        let parent = directory.clone();
        let request = crate::features::file_operations::symlink::Request {
            target,
            directory,
            link_suffix: i18n::text_untracked("create-symlink-suffix"),
        };
        let task = request.spawn(&self.0.scope(), cancel);
        let weak = self.0.downgrade();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let result = task.await;
                lease.finish();
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                let lifecycle = Lifecycle(&ctx);
                match result {
                    Ok(Ok(created)) => {
                        let label = created
                            .path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        if let Some(expected) = created.snapshot {
                            lifecycle.record_history(history::Entry::new(
                                history::Kind::CreateLink,
                                vec![history::Step::RemoveSymlink {
                                    path: created.path.clone(),
                                    target: created.target,
                                    expected,
                                }],
                            ));
                        }
                        Navigator(&ctx).reveal_paths(vec![created.path.clone()]);
                        lifecycle.refresh_affected(&[parent]);
                        ctx.report_success(gds::t_untracked!("create-symlink-done", name = label));
                        ctx.restore_content_focus_if_idle();
                    }
                    Ok(Err(error)) => {
                        ctx.report_notice(gds::t_untracked!(
                            "create-symlink-failed",
                            error = error.to_string()
                        ));
                    }
                    Err(error) => {
                        ctx.report_notice(gds::t_untracked!(
                            "create-symlink-failed",
                            error = error.to_string()
                        ));
                    }
                }
            }));
        });
    }

    pub(super) fn rename_local(&self, entry: directory::Entry) {
        let source = entry.path.clone();
        let current_name = entry.name.clone();
        let display = current_name.to_string_lossy().into_owned();
        let form = NameForm::new(
            NamePurpose::Rename,
            gds::t_untracked!("rename-title", name = display),
            current_name.clone(),
        );
        let weak = self.0.downgrade();
        self.0.name_form(form, move |name| {
            let Some(ctx) = weak.upgrade() else {
                return;
            };
            if name == current_name {
                ctx.restore_content_focus_if_idle();
                return;
            }
            let Some(lease) =
                Lifecycle(&ctx).acquire_operation(&i18n::text_untracked("rename-working"))
            else {
                return;
            };
            let cancel = lease.token();
            let src = source.clone();
            let request = rename::Request {
                source: src.clone(),
                name,
            };
            let task = request.spawn(&ctx.scope(), cancel);
            let weak = ctx.downgrade();
            ctx.services().owner.with(|| {
                drop(spawn_local(async move {
                    let result = task.await;
                    lease.finish();
                    let Some(ctx) = weak.upgrade() else {
                        return;
                    };
                    let lifecycle = Lifecycle(&ctx);
                    match result {
                        Ok(Ok(renamed)) => {
                            let display_new = renamed
                                .destination
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            if let Some(expected) = renamed.snapshot {
                                lifecycle.record_history(history::Entry::new(
                                    history::Kind::Rename,
                                    vec![history::Step::Move {
                                        source: renamed.destination.clone(),
                                        destination: src.clone(),
                                        expected,
                                    }],
                                ));
                            }
                            Navigator(&ctx).reveal_paths(vec![renamed.destination.clone()]);
                            lifecycle.refresh_affected(&[src, renamed.destination]);
                            ctx.report_success(gds::t_untracked!(
                                "rename-done",
                                name = display_new
                            ));
                            ctx.restore_content_focus_if_idle();
                        }
                        Ok(Err(error)) => {
                            let message = match error {
                                rename::Error::Exists { name, .. } => {
                                    gds::t_untracked!("rename-target-exists", name = name)
                                }
                                rename::Error::Name(err) => i18n::text_untracked(err.label_id()),
                                other => {
                                    gds::t_untracked!("rename-failed", error = other.to_string())
                                }
                            };
                            ctx.report_notice(message);
                        }
                        Err(error) => {
                            ctx.report_notice(gds::t_untracked!(
                                "rename-failed",
                                error = error.to_string()
                            ));
                        }
                    }
                }));
            });
        });
    }

    pub(super) fn delete_local(&self, paths: Vec<PathBuf>, permanent: bool) {
        if paths.is_empty() {
            return;
        }
        let batch = match Batch::new(paths) {
            Ok(batch) => batch,
            Err(error) => {
                self.0.report_notice(error.to_string());
                return;
            }
        };
        let actually_permanent = permanent || !recycle::supported();
        if actually_permanent {
            let count = batch.paths().len();
            let (items, overflow_count) = freeze_name_preview(batch.paths().iter().map(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string())
            }));
            let title = gds_i18n::count_untracked("delete-confirm-title", count);
            let message = i18n::text_untracked("delete-confirm-message");
            let primary = gds_i18n::count_untracked("delete-selected", count);
            let options = ConfirmOptions {
                icon: Some(IconName::Trash),
                primary_icon: Some(IconName::Trash),
                destructive: true,
                items,
                overflow_count,
            };
            let weak = self.0.downgrade();
            let paths = batch.paths().to_vec();
            self.0
                .confirm_with_options(title, message, primary, options, move || {
                    let Some(ctx) = weak.upgrade() else {
                        return;
                    };
                    if let Ok(batch) = Batch::new(paths.clone()) {
                        LocalOps(&ctx).execute_delete(batch, DeleteKind::PermanentDelete);
                    }
                });
        } else {
            self.execute_delete(batch, DeleteKind::Trash);
        }
    }

    fn execute_delete(&self, batch: Batch, kind: DeleteKind) {
        let count = batch.paths().len();
        let label = gds_i18n::count_untracked(
            if kind == DeleteKind::Trash {
                "trash-working"
            } else {
                "delete-working"
            },
            count,
        );
        let Some(mut lease) = Lifecycle(self.0).acquire_operation(&label) else {
            return;
        };
        lease.begin_transfer_inhibit(
            &self.0.scope(),
            i18n::text_untracked("transfer-inhibit-reason"),
        );
        let cancel = lease.token();
        let affected = batch.paths().to_vec();
        let task = self
            .0
            .scope()
            .spawn_blocking_named("Delete files", move || {
                batch.execute_cancellable(kind, &cancel)
            });
        let weak = self.0.downgrade();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let result = task.await;
                lease.finish();
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                let lifecycle = Lifecycle(&ctx);
                let Ok(report) = result else {
                    if let Err(error) = result {
                        ctx.report_notice(error.to_string());
                    }
                    return;
                };
                let succeeded = report.succeeded_paths();
                let failed: Vec<String> = report
                    .failed_items()
                    .map(|item| {
                        let name = item.path.display().to_string();
                        match &item.result {
                            Ok(()) => name,
                            Err(err) => format!("{name}: {err}"),
                        }
                    })
                    .collect();
                if report.kind == DeleteKind::Trash && !report.receipts.is_empty() {
                    let steps = report
                        .receipts
                        .into_iter()
                        .map(history::Step::Restore)
                        .collect();
                    lifecycle.record_history(history::Entry::new(history::Kind::Trash, steps));
                }
                lifecycle.refresh_after_file_operation(&affected, report.kind == DeleteKind::Trash);
                if !failed.is_empty() {
                    let headline = if report.kind == DeleteKind::Trash {
                        gds::t_untracked!(
                            "trash-partial",
                            succeeded = succeeded.len() as i64,
                            failed = failed.len() as i64
                        )
                    } else {
                        gds::t_untracked!(
                            "delete-partial",
                            succeeded = succeeded.len() as i64,
                            failed = failed.len() as i64
                        )
                    };
                    let detail = failed.join("\n");
                    ctx.report_notice(format!("{headline}\n{detail}"));
                } else {
                    let key = if report.kind == DeleteKind::Trash {
                        "trash-done"
                    } else {
                        "delete-done"
                    };
                    ctx.report_success(gds_i18n::count_untracked(key, succeeded.len()));
                }
                if !report.history_errors.is_empty() {
                    ctx.report_notice(report.history_errors.join("; "));
                }
                ctx.restore_content_focus_if_idle();
            }));
        });
    }

    pub(in crate::pages::workspace) fn replay(&self, redo: bool) {
        if self.0.is_files_task_busy_untracked() {
            return;
        }
        let direction = if redo {
            history::Direction::Redo
        } else {
            history::Direction::Undo
        };
        let lifecycle = Lifecycle(self.0);
        // Peek first and acquire the operation lease BEFORE popping from history so task
        // admission failure can never silently lose or clear undo/redo history.
        let Some(kind) = lifecycle.peek_history_kind(direction) else {
            return;
        };
        let op_name = i18n::text_untracked(kind.label_id());
        let label = if redo {
            gds::t_untracked!("redo-operation", operation = op_name)
        } else {
            gds::t_untracked!("undo-operation", operation = op_name)
        };
        let Some(lease) = lifecycle.acquire_operation(&label) else {
            return;
        };
        let Some(entry) = lifecycle.take_history_entry(direction) else {
            lease.finish();
            return;
        };
        let cancel = lease.token();
        let task = self
            .0
            .scope()
            .spawn_blocking_named("Replay file operation", move || {
                entry.execute_cancellable(&cancel)
            });
        let weak = self.0.downgrade();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let result = task.await;
                lease.finish();
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                let lifecycle = Lifecycle(&ctx);
                let Ok(mut report) = result else {
                    if let Err(error) = result {
                        ctx.report_notice(error.to_string());
                    }
                    return;
                };
                let changed = report.changed.clone();
                let errors = report.errors.clone();
                let kind = report.kind;
                let trash_affected = matches!(
                    kind,
                    history::Kind::Trash
                        | history::Kind::Restore
                        | history::Kind::NewFolder
                        | history::Kind::NewFile
                );
                lifecycle.finish_history_replay(direction, &mut report);
                lifecycle.refresh_after_file_operation(&changed, trash_affected);
                if errors.is_empty() {
                    ctx.report_success(i18n::text_untracked(if redo {
                        "redo-done"
                    } else {
                        "undo-done"
                    }));
                } else {
                    let headline =
                        i18n::text_untracked(if redo { "redo-failed" } else { "undo-failed" });
                    ctx.report_notice(format!("{headline}: {}", errors.join("; ")));
                }
                ctx.restore_content_focus_if_idle();
            }));
        });
    }

    pub(in crate::pages::workspace) fn copy(&self, cut: bool) {
        let target = self
            .0
            .read_untracked(|state| resolve_copy_target(state.tab()));
        match target {
            CopyTarget::Empty => {}
            CopyTarget::Remote(uris) => self.write_uri_clipboard(uris, cut),
            CopyTarget::Archive(uris) if !cut => self.write_uri_clipboard(uris, false),
            CopyTarget::Archive(_) => {}
            CopyTarget::Local(paths) => {
                let batch = match Batch::new(paths) {
                    Ok(batch) => batch,
                    Err(error) => {
                        self.0.report_notice(error.to_string());
                        return;
                    }
                };
                let paths = batch.paths().to_vec();
                let count = paths.len();
                let mode = if cut {
                    clipboard::Mode::Cut
                } else {
                    clipboard::Mode::Copy
                };
                let weak = self.0.downgrade();
                let clipboard = self.0.services().clipboard.clone();
                self.0.services().owner.with(|| {
                    drop(spawn_local(async move {
                        let result = clipboard.write(mode, paths).await;
                        let Some(ctx) = weak.upgrade() else {
                            return;
                        };
                        match result {
                            Ok(_) => {
                                ctx.report_success(gds_i18n::count_untracked(
                                    "copy-prepared",
                                    count,
                                ));
                                ctx.changed();
                            }
                            Err(error) => ctx.report_notice(error.to_string()),
                        }
                    }));
                });
            }
        }
    }

    fn write_uri_clipboard(&self, uris: Vec<String>, cut: bool) {
        if uris.is_empty() {
            return;
        }
        let count = uris.len();
        let mode = if cut {
            clipboard::Mode::Cut
        } else {
            clipboard::Mode::Copy
        };
        let weak = self.0.downgrade();
        let clipboard = self.0.services().clipboard.clone();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let result = clipboard.write_uris(mode, uris).await;
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                match result {
                    Ok(_) => {
                        ctx.report_success(gds_i18n::count_untracked(
                            if cut { "cut-prepared" } else { "copy-prepared" },
                            count,
                        ));
                        ctx.changed();
                    }
                    Err(error) => ctx.report_notice(error.to_string()),
                }
            }));
        });
    }

    pub(in crate::pages::workspace) fn select_context(&self, index: usize) {
        let mut changed = false;
        {
            let mut state = self.0.0.state.borrow_mut();
            let tab = state.tab_mut();
            let Some(key) = tab.rows.get(index).map(Row::key) else {
                return;
            };
            let view = tab.navigation.view_mut();
            if view.selection.contains(&key) {
                if view.cursor.as_ref() != Some(&key) {
                    view.cursor = Some(key);
                    changed = true;
                }
            } else {
                view.selection.replace([key.clone()]);
                view.anchor = Some(key.clone());
                view.cursor = Some(key);
                changed = true;
            }
        }
        if changed {
            self.0.update_selection(|_| {});
        }
    }
}
