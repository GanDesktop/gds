//! Recent Files and Trash collection mutations on [`LocalOps`].

use std::path::PathBuf;

use gds::i18n as gds_i18n;
use gds::ui::IconName;
use zgui::reactive::spawn_local;

use super::super::{
    navigation::Navigator,
    state::model::{ConfirmOptions, Contents, Row, TRASH_TASK_KEY},
};
use super::{
    lifecycle::{Lifecycle, freeze_name_preview},
    local::LocalOps,
};
use crate::{
    entities::location::Location,
    features::file_operations::{history, recycle},
    shared::i18n,
};

impl LocalOps<'_> {
    pub(in crate::pages::workspace) fn remove_from_recent(&self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        self.0.blocking(
            "Remove recent files",
            move || {
                for path in &paths {
                    gds::service::desktop::recent_files::remove_default(path)
                        .map_err(|error| error.to_string())?;
                }
                Ok(())
            },
            |ctx, result| match result {
                Ok(()) => Navigator(ctx).refresh_location(&Location::Recent),
                Err(error) => ctx.report_notice(error),
            },
        );
    }

    pub(in crate::pages::workspace) fn clear_recent(&self) {
        let title = i18n::text_untracked("clear-recent-confirm-title");
        let message = i18n::text_untracked("clear-recent-confirm-message");
        let primary = i18n::text_untracked("clear-recent-confirm-ok");
        let options = ConfirmOptions {
            icon: Some(IconName::Broom),
            primary_icon: Some(IconName::Broom),
            destructive: true,
            items: Vec::new(),
            overflow_count: 0,
        };
        let weak = self.0.downgrade();
        self.0
            .confirm_with_options(title, message, primary, options, move || {
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                ctx.blocking(
                    "Clear recent files",
                    || {
                        gds::service::desktop::recent_files::clear_default()
                            .map_err(|error| error.to_string())
                    },
                    |ctx, result| match result {
                        Ok(()) => {
                            let recent_tabs: Vec<u64> = ctx.update(|state| {
                                state.places.clear_recent();
                                state
                                    .tabs
                                    .iter()
                                    .filter(|tab| {
                                        matches!(tab.navigation.location(), Location::Recent)
                                    })
                                    .map(|tab| tab.id)
                                    .collect()
                            });
                            ctx.save_places();
                            let navigator = Navigator(ctx);
                            for id in &recent_tabs {
                                navigator.refresh_tab(*id);
                            }
                            ctx.report_success(i18n::text_untracked("clear-recent-done"));
                        }
                        Err(error) => ctx.report_notice(error),
                    },
                );
            });
    }

    pub(in crate::pages::workspace) fn restore_trash(&self, purge: bool, all: bool) {
        if self.0.is_background_task_busy_untracked(TRASH_TASK_KEY) {
            return;
        }
        let entries: Vec<recycle::Entry> = self.0.read_untracked(|state| {
            let tab = state.tab();
            if !matches!(tab.contents, Contents::Trash(_)) || tab.navigation.is_loading() {
                return Vec::new();
            }
            let view = tab.navigation.view();
            tab.rows
                .iter()
                .filter_map(|row| match row {
                    Row::Trash(entry) if all || view.selection.contains(&row.key()) => {
                        Some(entry.clone())
                    }
                    _ => None,
                })
                .collect()
        });
        if entries.is_empty() {
            return;
        }
        if purge {
            let count = entries.len();
            let (items, overflow_count) = freeze_name_preview(
                entries
                    .iter()
                    .map(|entry| entry.name.to_string_lossy().into_owned()),
            );
            let (title, message, primary, icon) = if all {
                (
                    i18n::text_untracked("recycle-empty-confirm-title"),
                    gds_i18n::count_untracked("recycle-empty-confirm-message", count),
                    i18n::text_untracked("recycle-empty-confirm-ok"),
                    IconName::Broom,
                )
            } else {
                (
                    gds_i18n::count_untracked("recycle-purge-confirm-title", count),
                    i18n::text_untracked("recycle-purge-confirm-message"),
                    i18n::text_untracked("recycle-purge-confirm-ok"),
                    IconName::Trash,
                )
            };
            let options = ConfirmOptions {
                icon: Some(icon),
                primary_icon: Some(icon),
                destructive: true,
                items,
                overflow_count,
            };
            let weak = self.0.downgrade();
            self.0
                .confirm_with_options(title, message, primary, options, move || {
                    if let Some(ctx) = weak.upgrade() {
                        LocalOps(&ctx)
                            .execute_trash_action(recycle::Action::Purge, entries.clone());
                    }
                });
        } else {
            self.execute_trash_action(recycle::Action::Restore, entries);
        }
    }

    fn execute_trash_action(&self, action: recycle::Action, entries: Vec<recycle::Entry>) {
        let count = entries.len();
        let label = gds_i18n::count_untracked(
            match action {
                recycle::Action::Restore => "recycle-restore-working",
                recycle::Action::Purge => "recycle-purge-working",
            },
            count,
        );
        let Some(lease) = self.0.acquire_cancellable_task(TRASH_TASK_KEY, label) else {
            return;
        };
        let cancel = lease.token();
        let task = self
            .0
            .scope()
            .spawn_blocking_named("Trash operation", move || {
                recycle::perform_cancellable(action, entries, &cancel)
            });
        let weak = self.0.downgrade();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let result = task.await;
                lease.finish();
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                let Ok(outcomes) = result else {
                    if let Err(error) = result {
                        ctx.report_notice(error.to_string());
                    }
                    return;
                };
                let mut succeeded = 0usize;
                let mut failed = Vec::new();
                let mut undo_steps = Vec::new();
                let mut changed_paths = Vec::new();
                for outcome in outcomes {
                    match outcome.result {
                        Ok(()) => {
                            succeeded += 1;
                            if matches!(action, recycle::Action::Restore) {
                                changed_paths.push(outcome.entry.original_path.clone());
                                if let Some(snapshot) = outcome.restored {
                                    undo_steps.push(history::Step::undo_restore(
                                        &outcome.entry,
                                        snapshot,
                                    ));
                                }
                            }
                        }
                        Err(error) => {
                            failed
                                .push(format!("{}: {error}", outcome.entry.name.to_string_lossy()));
                        }
                    }
                }
                let lifecycle = Lifecycle(&ctx);
                if !undo_steps.is_empty() {
                    lifecycle
                        .record_history(history::Entry::new(history::Kind::Restore, undo_steps));
                }
                lifecycle.refresh_after_file_operation(&changed_paths, true);
                if !failed.is_empty() {
                    let headline = match action {
                        recycle::Action::Restore => gds::t_untracked!(
                            "recycle-restore-partial",
                            succeeded = succeeded as i64,
                            failed = failed.len() as i64
                        ),
                        recycle::Action::Purge => gds::t_untracked!(
                            "recycle-purge-partial",
                            succeeded = succeeded as i64,
                            failed = failed.len() as i64
                        ),
                    };
                    ctx.report_notice(format!("{headline}\n{}", failed.join("\n")));
                } else {
                    let key = match action {
                        recycle::Action::Restore => "recycle-restore-done",
                        recycle::Action::Purge => "recycle-purge-done",
                    };
                    ctx.report_success(gds_i18n::count_untracked(key, succeeded));
                }
                ctx.restore_content_focus_if_idle();
            }));
        });
    }
}
