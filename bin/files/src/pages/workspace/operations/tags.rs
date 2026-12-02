//! Tag catalogue deletion operations.

use gds::i18n as gds_i18n;
use gds::ui::IconName;
use tokio::sync::mpsc;
use zgui::reactive::spawn_local;

use super::super::{
    navigation::Navigator,
    state::{
        context::Context,
        model::{ConfirmOptions, Contents, Row},
    },
};
use super::lifecycle::{Lifecycle, preview_slice};
use crate::{entities::tags, shared::i18n};

struct TagDeleteReport {
    deleted: usize,
    failures: Vec<String>,
    cancelled: bool,
}

pub(in crate::pages::workspace) struct TagOps<'a>(pub &'a Context);

impl TagOps<'_> {
    pub(in crate::pages::workspace) fn delete_tags(&self, rows: Vec<Row>) {
        if self.0.is_files_task_busy_untracked() {
            return;
        }
        let tags_to_delete: Vec<String> = rows
            .into_iter()
            .filter_map(|row| match row {
                Row::Tag(tag) if !tag.is_empty() => Some(tag),
                _ => None,
            })
            .collect();
        if tags_to_delete.is_empty() {
            return;
        }
        let backend = self.0.read_untracked(|state| match &state.tab().contents {
            Contents::Tags { backend, .. } => Some(backend.clone()),
            _ => None,
        });
        let commands = self.0.services().preferences.snapshot().tags.commands;
        let count = tags_to_delete.len();
        let (items, overflow_count) = preview_slice(tags_to_delete.clone());
        let title = i18n::text_untracked("tags-delete-title");
        let message = i18n::text_untracked("tags-delete-message");
        let primary = i18n::text_untracked("tags-delete");
        let options = ConfirmOptions {
            icon: Some(IconName::Trash),
            primary_icon: Some(IconName::Trash),
            destructive: true,
            items,
            overflow_count,
        };
        let weak = self.0.downgrade();
        self.0
            .confirm_with_options(title, message, primary, options, move || {
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                let Some(lease) = Lifecycle(&ctx)
                    .acquire_operation(&gds_i18n::count_untracked("delete-working", count))
                else {
                    return;
                };
                let cancel = lease.token();
                let tags_list = tags_to_delete.clone();
                let existing_backend = backend.clone();
                let cmds = commands.clone();
                let (tx, mut rx) = mpsc::unbounded_channel();
                drop(ctx.scope().spawn_named("Delete file tags", async move {
                    if cancel.is_cancelled() {
                        let _ = tx.send(Ok(TagDeleteReport {
                            deleted: 0,
                            failures: Vec::new(),
                            cancelled: true,
                        }));
                        return;
                    }
                    let backend = match existing_backend {
                        Some(backend) => Ok(Some(backend)),
                        None => {
                            tokio::select! {
                                biased;
                                () = cancel.cancelled() => Ok(None),
                                connected = tags::connect(&cmds) => {
                                    connected.map(Some).map_err(|err| err.to_string())
                                }
                            }
                        }
                    };
                    let outcome = match backend {
                        Ok(None) => Ok(TagDeleteReport {
                            deleted: 0,
                            failures: Vec::new(),
                            cancelled: true,
                        }),
                        Ok(Some(backend)) => {
                            let mut deleted = 0usize;
                            let mut failures = Vec::new();
                            let mut cancelled = false;
                            for tag in tags_list {
                                if cancel.is_cancelled() {
                                    cancelled = true;
                                    break;
                                }
                                match backend.remove_tag(&tag).await {
                                    Ok(()) => deleted += 1,
                                    Err(err) => failures.push(format!("{tag}: {err}")),
                                }
                            }
                            Ok(TagDeleteReport {
                                deleted,
                                failures,
                                cancelled,
                            })
                        }
                        Err(err) => Err(err),
                    };
                    let _ = tx.send(outcome);
                }));
                let weak = ctx.downgrade();
                ctx.services().owner.with(|| {
                    drop(spawn_local(async move {
                        let outcome = rx.recv().await;
                        lease.finish();
                        let Some(outcome) = outcome else {
                            return;
                        };
                        let Some(ctx) = weak.upgrade() else {
                            return;
                        };
                        Navigator(&ctx).refresh_tag_tabs();
                        match outcome {
                            Ok(report) if report.cancelled => {
                                ctx.report_notice(gds::t_untracked!(
                                    "tags-delete-cancelled",
                                    deleted = report.deleted as i64
                                ));
                            }
                            Ok(report) => {
                                if !report.failures.is_empty() {
                                    let headline = gds::t_untracked!(
                                        "delete-partial",
                                        succeeded = report.deleted as i64,
                                        failed = report.failures.len() as i64
                                    );
                                    ctx.report_notice(format!(
                                        "{headline}\n{}",
                                        report.failures.join("\n")
                                    ));
                                } else if report.deleted == 1 {
                                    ctx.report_success(i18n::text_untracked("tags-deleted"));
                                } else {
                                    ctx.report_success(gds_i18n::count_untracked(
                                        "delete-done",
                                        report.deleted,
                                    ));
                                }
                            }
                            Err(err) => ctx.report_notice(err),
                        }
                        ctx.restore_content_focus_if_idle();
                    }));
                });
            });
    }
}
