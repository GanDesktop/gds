//! Shared operation lifecycle, single-source history access, task leases, and affected-tab refresh.

use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use zgui::reactive::spawn_local;

use super::super::{
    navigation::Navigator,
    state::{
        context::{CancellableTaskLease, Context},
        model::{Contents, FILES_TASK_KEY},
    },
};
use crate::{
    features::file_operations::{history, names},
    shared::i18n,
};

const NAME_PREVIEW_LIMIT: usize = 5;

pub(super) fn sanitize_preview_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control() {
            for esc in ch.escape_default() {
                out.push(esc);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

pub(super) fn freeze_name_preview(names: impl IntoIterator<Item = String>) -> (Vec<String>, usize) {
    let mut preview = Vec::with_capacity(NAME_PREVIEW_LIMIT);
    let mut total = 0usize;
    for name in names {
        total += 1;
        if preview.len() < NAME_PREVIEW_LIMIT {
            preview.push(sanitize_preview_name(&name));
        }
    }
    let overflow = total.saturating_sub(preview.len());
    (preview, overflow)
}

pub(super) fn preview_slice(names: Vec<String>) -> (Vec<String>, usize) {
    let total = names.len();
    let overflow = total.saturating_sub(NAME_PREVIEW_LIMIT);
    let items = names.into_iter().take(NAME_PREVIEW_LIMIT).collect();
    (items, overflow)
}

pub(super) fn next_free_remote_name(default_name: &str, reserved: &HashSet<String>) -> String {
    let reserved_os: HashSet<OsString> = reserved.iter().map(OsString::from).collect();
    names::free_name_in_memory(OsStr::new(default_name), &reserved_os).map_or_else(
        |_| default_name.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

pub(in crate::pages::workspace) struct Lifecycle<'a>(pub &'a Context);

impl Lifecycle<'_> {
    pub(in crate::pages::workspace) fn record_history(&self, entry: history::Entry) {
        self.0.update(|state| {
            state.history.record(entry);
        });
    }

    pub(super) fn clear_history(&self) {
        self.0.update(|state| state.history.clear());
    }

    pub(super) fn peek_history_kind(&self, direction: history::Direction) -> Option<history::Kind> {
        self.0.read_untracked(|state| state.history.peek(direction))
    }

    pub(super) fn take_history_entry(
        &self,
        direction: history::Direction,
    ) -> Option<history::Entry> {
        self.0.update(|state| state.history.take(direction))
    }

    pub(super) fn finish_history_replay(
        &self,
        direction: history::Direction,
        report: &mut history::Report,
    ) {
        self.0.update(|state| {
            state.history.finish(direction, report);
        });
    }

    pub(in crate::pages::workspace) fn history_available(&self, redo: bool) -> bool {
        let direction = if redo {
            history::Direction::Redo
        } else {
            history::Direction::Undo
        };
        !self.0.is_files_task_busy_untracked() && self.peek_history_kind(direction).is_some()
    }

    pub(in crate::pages::workspace) fn history_label(&self, redo: bool) -> String {
        let direction = if redo {
            history::Direction::Redo
        } else {
            history::Direction::Undo
        };
        if let Some(kind) = self.peek_history_kind(direction) {
            let op_name = i18n::text_untracked(kind.label_id());
            if redo {
                gds::t_untracked!("redo-operation", operation = op_name)
            } else {
                gds::t_untracked!("undo-operation", operation = op_name)
            }
        } else {
            i18n::text_untracked(if redo { "redo" } else { "undo" })
        }
    }

    pub(in crate::pages::workspace) fn cancel_clipboard_cut(&self) -> bool {
        let clipboard = self.0.services().clipboard.clone();
        if let Some(snapshot) = clipboard
            .snapshot_untracked()
            .filter(|snap| snap.can_cancel())
        {
            let paths = snapshot.paths.clone();
            let weak = self.0.downgrade();
            self.0.services().owner.with(|| {
                drop(spawn_local(async move {
                    let result = clipboard.remove(snapshot, paths).await;
                    if let Some(ctx) = weak.upgrade() {
                        if let Err(error) = result {
                            ctx.report_notice(error.to_string());
                        }
                        ctx.changed();
                    }
                }));
            });
            return true;
        }
        let Some(uri_snapshot) = clipboard
            .uri_snapshot_untracked()
            .filter(|snap| snap.can_cancel())
        else {
            return false;
        };
        let uris = uri_snapshot.uris.clone();
        let weak = self.0.downgrade();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let result = clipboard.remove_uris(uri_snapshot, uris).await;
                if let Some(ctx) = weak.upgrade() {
                    if let Err(error) = result {
                        ctx.report_notice(error.to_string());
                    }
                    ctx.changed();
                }
            }));
        });
        true
    }

    pub(in crate::pages::workspace) fn refresh_affected(&self, paths: &[PathBuf]) {
        self.refresh_after_file_operation(paths, false);
    }

    pub(super) fn refresh_after_file_operation(&self, paths: &[PathBuf], trash_affected: bool) {
        let mut dir_tabs = Vec::new();
        let mut trash_tabs = Vec::new();
        let mut has_tag_tabs = false;
        let parents: HashSet<PathBuf> = paths
            .iter()
            .filter_map(|path| path.parent().map(Path::to_path_buf))
            .collect();
        self.0.read_untracked(|state| {
            for tab in &state.tabs {
                match tab.contents {
                    Contents::Directory => {
                        if let Some(dir) = tab.navigation.path()
                            && (paths.iter().any(|path| path == dir) || parents.contains(dir))
                        {
                            dir_tabs.push(tab.id);
                        }
                    }
                    Contents::Trash(_) if trash_affected => {
                        trash_tabs.push(tab.id);
                    }
                    Contents::Recent(_) => {
                        dir_tabs.push(tab.id);
                    }
                    Contents::Tags { .. } => {
                        has_tag_tabs = true;
                    }
                    _ => {}
                }
            }
        });
        let navigator = Navigator(self.0);
        for id in dir_tabs {
            navigator.refresh_tab(id);
        }
        for id in trash_tabs {
            navigator.refresh_tab(id);
        }
        if has_tag_tabs {
            navigator.refresh_tag_tabs();
        }
    }

    pub(in crate::pages::workspace) fn acquire_operation(
        &self,
        label: &str,
    ) -> Option<CancellableTaskLease> {
        self.0.acquire_cancellable_task(FILES_TASK_KEY, label)
    }

    #[cfg(test)]
    pub(in crate::pages::workspace) fn acquire_atomic_operation(
        &self,
        label: &str,
    ) -> Option<super::super::state::context::AtomicTaskLease> {
        self.0.acquire_atomic_task(FILES_TASK_KEY, label)
    }
}
