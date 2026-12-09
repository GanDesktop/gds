//! Terminal dock session lifecycle, CWD resolution, preferences sync, and keyboard shortcuts.

use std::{cell::Cell, path::PathBuf};

use gds::{
    app::Gds,
    i18n,
    service::{
        context_actions::CloseOnExit,
        terminal::{CommandLaunch, SpawnOptions, Status},
    },
    ui::terminal::{Event as TerminalEvent, Terminal},
};
use zgui::prelude::*;
use zgui::reactive::{
    RwSignal, UnsyncCallback, on_cleanup_local, provide_local_context, spawn_local,
    use_local_context,
};
use zgui::view::request_frame;
use zgui::vocab::{Key, KeyEvent, KeyLocation, Modifiers, NamedKey, PhysicalKey};

use super::TerminalDock;
use crate::{
    entities::preferences::Preferences,
    pages::workspace::{
        projection::{Geometry, Rows},
        state::{
            context::Context,
            dock::{MIN_CONTENT_HEIGHT, MIN_DOCK_HEIGHT, RenameDialogState, SessionEntry},
            model::Pane,
        },
    },
    shared::ui::actions::Command,
};

#[derive(Clone, Copy)]
struct RenameDraftSlot {
    draft: RwSignal<String, LocalStorage>,
    input_ref: NodeRef,
}

impl RenameDraftSlot {
    fn for_context(ctx: &Context) -> Self {
        if let Some(slot) = ctx.services().owner.with(use_local_context::<Self>) {
            return slot;
        }
        ctx.services().owner.with(|| {
            let slot = Self {
                draft: RwSignal::new_local(String::new()),
                input_ref: NodeRef::new(),
            };
            provide_local_context(slot);
            slot
        })
    }
}

impl TerminalDock<'_> {
    pub(in crate::pages::workspace) fn terminal_visible(&self) -> bool {
        self.0.chrome().terminal.try_get().unwrap_or(false)
            && self
                .0
                .services()
                .preferences
                .state()
                .with(Preferences::terminal_enabled)
            && self.0.pane() == Pane::Files
            && self.0.read(|state| state.picker.is_none())
    }

    pub(super) fn terminal_visible_untracked(&self) -> bool {
        self.0
            .chrome()
            .terminal
            .try_get_untracked()
            .unwrap_or(false)
            && self.0.services().preferences.snapshot().terminal_enabled()
            && self.0.pane_untracked() == Pane::Files
            && self.0.read_untracked(|state| state.picker.is_none())
    }

    pub(in crate::pages::workspace) fn terminal_focused(&self) -> bool {
        if self.0.services().terminals.inner.sealed.get() || !self.terminal_visible_untracked() {
            return false;
        }
        let Some(focused) = zgui::view::current_host()
            .and_then(|host| host.focused().try_get_untracked().flatten())
        else {
            return false;
        };
        let dock_node = self.0.services().terminals.inner.dock_node;
        dock_node.get_untracked() == Some(focused) || dock_node.contains(focused)
    }

    pub(super) fn active_local_directory(&self) -> Option<PathBuf> {
        if self.0.read(|state| state.picker.is_some()) {
            return None;
        }
        let (location, available) = self.0.read(|state| {
            let tab = state.tab();
            let loc = tab.navigation.location().clone();
            let ready = tab.navigation.has_directory()
                && !tab.navigation.is_loading()
                && tab
                    .navigation
                    .path()
                    .is_some_and(|path| !self.0.services().volumes.removal_in_progress(path));
            (loc, ready)
        });
        if !available {
            return None;
        }
        Rows(self.0)
            .resolve_path(&location)
            .filter(|path| path.is_absolute())
    }

    fn active_local_directory_untracked(&self) -> Option<PathBuf> {
        if self.0.read_untracked(|state| state.picker.is_some()) {
            return None;
        }
        let (location, available) = self.0.read_untracked(|state| {
            let tab = state.tab();
            let loc = tab.navigation.location().clone();
            let ready = tab.navigation.has_directory()
                && !tab.navigation.is_loading()
                && tab
                    .navigation
                    .path()
                    .is_some_and(|path| !self.0.services().volumes.removal_in_progress(path));
            (loc, ready)
        });
        if !available {
            return None;
        }
        Rows(self.0)
            .resolve_path_untracked(&location)
            .filter(|path| path.is_absolute())
    }

    fn default_terminal_cwd(&self) -> Option<PathBuf> {
        if self.0.read_untracked(|state| state.picker.is_some())
            || !self.0.services().preferences.snapshot().terminal_enabled()
        {
            return None;
        }
        self.active_local_directory_untracked().or_else(|| {
            let home = self.0.read_untracked(|state| state.home.clone());
            home.is_absolute().then_some(home)
        })
    }

    fn focus_active_terminal(&self) {
        if self.0.services().terminals.inner.sealed.get() {
            return;
        }
        if let Some(id) = self
            .0
            .services()
            .terminals
            .active
            .try_get_untracked()
            .flatten()
            && let Some(entry) = self.0.services().terminals.find_session(id)
            && !entry.closing.get()
        {
            entry.terminal.focus();
        } else {
            self.0.services().terminals.inner.rail_node.focus();
        }
    }

    fn cycle_terminal_session(&self, backward: bool) {
        if self.0.services().terminals.inner.sealed.get() {
            return;
        }
        let next_id = {
            let sessions = self.0.services().terminals.inner.sessions.borrow();
            if sessions.len() <= 1 {
                return;
            }
            let active = self
                .0
                .services()
                .terminals
                .active
                .try_get_untracked()
                .flatten();
            let current = active
                .and_then(|id| sessions.iter().position(|entry| entry.id == id))
                .unwrap_or(0);
            let target = if backward {
                (current + sessions.len() - 1) % sessions.len()
            } else {
                (current + 1) % sessions.len()
            };
            sessions
                .get(target)
                .map(|entry| (entry.id, entry.terminal.clone()))
        };
        if let Some((id, terminal)) = next_id {
            let _ = self.0.services().terminals.active.try_set(Some(id));
            terminal.focus();
        }
    }

    pub(super) fn close_terminal_session(&self, id: u64) {
        if self.0.services().terminals.inner.sealed.get() {
            return;
        }
        let rail_was_focused = zgui::view::current_host()
            .and_then(|host| host.focused().try_get_untracked().flatten())
            .is_some_and(|node| {
                let rail = self.0.services().terminals.inner.rail_node;
                rail.get_untracked() == Some(node) || rail.contains(node)
            });
        let dock_was_focused = self.terminal_focused();

        let removed_and_next = {
            let mut sessions = self.0.services().terminals.inner.sessions.borrow_mut();
            let Some(pos) = sessions.iter().position(|entry| entry.id == id) else {
                return;
            };
            let removed = sessions.remove(pos);
            removed.closing.set(true);
            let current_active = self
                .0
                .services()
                .terminals
                .active
                .try_get_untracked()
                .flatten();
            let was_active = current_active == Some(id);
            let next_active = if was_active {
                sessions
                    .get(pos)
                    .or_else(|| pos.checked_sub(1).and_then(|i| sessions.get(i)))
                    .map(|entry| entry.id)
            } else {
                current_active
            };
            (removed, was_active, next_active)
        };

        let (removed, was_active, next_active) = removed_and_next;
        if self
            .0
            .services()
            .terminals
            .inner
            .rename_dialog
            .try_get_untracked()
            .flatten()
            .is_some_and(|dlg| dlg.session_id == id)
        {
            let _ = self
                .0
                .services()
                .terminals
                .inner
                .rename_dialog
                .try_set(None);
        }

        let _ = self.0.services().terminals.active.try_set(next_active);
        self.0.services().terminals.bump();

        let shutdown_scope = self
            .0
            .services()
            .terminals
            .shutdown_scope()
            .or_else(|| Gds::try_current().map(|gds| gds.tasks().scope()));
        if let Some(scope) = shutdown_scope {
            scope.spawn_named("Shut down closed terminal", removed.terminal.shutdown());
        } else {
            self.0.services().owner.with(|| {
                drop(spawn_local(removed.terminal.shutdown()));
            });
        }

        if was_active && dock_was_focused {
            if let Some(next_id) = next_active
                && let Some(next_entry) = self.0.services().terminals.find_session(next_id)
            {
                if rail_was_focused {
                    self.0.services().terminals.inner.rail_node.focus();
                } else {
                    next_entry.terminal.focus();
                }
            } else {
                self.0.services().terminals.inner.rail_node.focus();
            }
        }
    }

    pub(super) fn begin_terminal_rename(&self, id: u64) {
        if self.0.services().terminals.inner.sealed.get() {
            return;
        }
        let Some(entry) = self.0.services().terminals.find_session(id) else {
            return;
        };
        let current = entry.display_title_untracked();
        let slot = RenameDraftSlot::for_context(self.0);
        let _ = slot.draft.try_set(current.clone());
        let draft = slot.draft;
        let input_ref = slot.input_ref;
        let _ = self
            .0
            .services()
            .terminals
            .inner
            .rename_dialog
            .try_set(Some(RenameDialogState {
                session_id: id,
                draft,
                input_ref,
            }));

        let dock = self.0.services().terminals.clone();
        let initial = current;
        let handle = self.0.services().owner.with(|| {
            request_frame(move |_| {
                if dock.inner.sealed.get() {
                    return;
                }
                if dock
                    .inner
                    .rename_dialog
                    .try_get_untracked()
                    .flatten()
                    .is_some_and(|state| state.session_id == id)
                    && input_ref.is_bound()
                {
                    input_ref.focus();
                    input_ref.set_value(&initial);
                    input_ref.select_all();
                }
            })
        });
        *self
            .0
            .services()
            .terminals
            .inner
            .pending_rename_focus
            .borrow_mut() = Some(handle);
    }

    pub(super) fn finish_terminal_rename(&self, accept: bool) {
        *self
            .0
            .services()
            .terminals
            .inner
            .pending_rename_focus
            .borrow_mut() = None;
        if self.0.services().terminals.inner.sealed.get() {
            return;
        }
        let Some(dialog) = self
            .0
            .services()
            .terminals
            .inner
            .rename_dialog
            .try_get_untracked()
            .flatten()
        else {
            return;
        };
        let _ = self
            .0
            .services()
            .terminals
            .inner
            .rename_dialog
            .try_set(None);
        if let Some(entry) = self.0.services().terminals.find_session(dialog.session_id) {
            if accept && let Some(raw) = dialog.draft.try_get_untracked() {
                let trimmed = raw.trim();
                let _ = entry
                    .custom_title
                    .try_set((!trimmed.is_empty()).then(|| trimmed.to_owned()));
            }
            entry.terminal.focus();
        } else {
            self.focus_active_terminal();
        }
    }

    pub(in crate::pages::workspace) fn apply_terminal_preferences(
        &self,
        preferences: &Preferences,
    ) {
        if self.0.services().terminals.inner.sealed.get() {
            return;
        }
        if !preferences.terminal_enabled() {
            let _ = self.0.chrome().terminal.try_set(false);
            let _ = self.0.services().terminals.inner.maximized.try_set(false);
        }
        if let Some(content_height) = preferences.files.terminal_content_height
            && let Some((_, available)) = self
                .0
                .services()
                .terminals
                .inner
                .workspace_size
                .try_get_untracked()
            && available > MIN_CONTENT_HEIGHT + MIN_DOCK_HEIGHT
        {
            let target = self
                .0
                .services()
                .terminals
                .clamped_height((available - content_height).max(MIN_DOCK_HEIGHT));
            let _ = self.0.services().terminals.inner.height.try_set(target);
        }
        let term_prefs = preferences.terminal.clone();
        let terminals: Vec<Terminal> = self
            .0
            .services()
            .terminals
            .inner
            .sessions
            .borrow()
            .iter()
            .map(|entry| entry.terminal.clone())
            .collect();
        for terminal in terminals {
            terminal.apply_preferences(term_prefs.clone());
        }
    }

    pub(in crate::pages::workspace) fn toggle_terminal(&self) {
        if self.0.services().terminals.inner.sealed.get() {
            return;
        }
        if self.0.read_untracked(|state| state.picker.is_some())
            || !self.0.services().preferences.snapshot().terminal_enabled()
        {
            let _ = self.0.chrome().terminal.try_set(false);
            let _ = self.0.services().terminals.inner.maximized.try_set(false);
            return;
        }
        if self.0.pane_untracked() != Pane::Files {
            self.0.show_files();
            if !self
                .0
                .chrome()
                .terminal
                .try_get_untracked()
                .unwrap_or(false)
            {
                let _ = self.0.chrome().terminal.try_set(true);
            }
            let empty = self
                .0
                .services()
                .terminals
                .inner
                .sessions
                .borrow()
                .is_empty();
            if empty && self.0.services().terminals.inner.next_id.get() == 1 {
                self.new_terminal();
            } else {
                self.focus_active_terminal();
            }
            return;
        }

        let next = !self
            .0
            .chrome()
            .terminal
            .try_get_untracked()
            .unwrap_or(false);
        let _ = self.0.chrome().terminal.try_set(next);
        if next {
            let empty = self
                .0
                .services()
                .terminals
                .inner
                .sessions
                .borrow()
                .is_empty();
            if empty {
                self.new_terminal();
            } else {
                self.focus_active_terminal();
            }
        } else {
            if Geometry(self.0).height_tier_untracked() == gds::ui::window::HeightTier::Normal {
                let _ = self.0.services().terminals.inner.maximized.try_set(false);
            }
            self.0.focus_content();
        }
    }

    pub(in crate::pages::workspace) fn new_terminal(&self) {
        if self.0.services().terminals.inner.sealed.get()
            || self.0.read_untracked(|state| state.picker.is_some())
            || !self.0.services().preferences.snapshot().terminal_enabled()
        {
            return;
        }
        let Some(cwd) = self.default_terminal_cwd() else {
            self.0
                .report_notice(i18n::text_untracked("files-terminal-cwd-unavailable"));
            return;
        };
        self.new_terminal_at(cwd);
    }

    pub(in crate::pages::workspace) fn new_terminal_at(&self, path: PathBuf) {
        if self.0.services().terminals.inner.sealed.get()
            || self.0.read_untracked(|state| state.picker.is_some())
            || !self.0.services().preferences.snapshot().terminal_enabled()
        {
            return;
        }
        if !path.is_absolute() {
            self.0
                .report_notice(i18n::text_untracked("files-terminal-cwd-unavailable"));
            return;
        }
        let options = SpawnOptions {
            cwd: path.clone(),
            ..SpawnOptions::default()
        };
        self.spawn_session(path, options, None, CloseOnExit::Always);
    }

    pub(in crate::pages::workspace) fn run_command_at(
        &self,
        title: String,
        cwd: PathBuf,
        command: CommandLaunch,
        close_on_exit: CloseOnExit,
    ) {
        if self.0.services().terminals.inner.sealed.get()
            || self.0.read_untracked(|state| state.picker.is_some())
        {
            return;
        }
        if !self.0.services().preferences.snapshot().terminal_enabled() {
            self.0
                .report_notice(i18n::text_untracked("custom-action-terminal-disabled"));
            return;
        }
        if !cwd.is_absolute() {
            self.0
                .report_notice(i18n::text_untracked("files-terminal-cwd-unavailable"));
            return;
        }
        let options = SpawnOptions::for_command(cwd.clone(), command);
        self.spawn_session(cwd, options, Some(title), close_on_exit);
    }

    fn spawn_session(
        &self,
        path: PathBuf,
        options: SpawnOptions,
        custom_title: Option<String>,
        close_on_exit: CloseOnExit,
    ) {
        if self.0.pane_untracked() != Pane::Files {
            self.0.show_files();
        }
        let _ = self.0.chrome().terminal.try_set(true);

        let term_prefs = self.0.services().preferences.snapshot().terminal;
        let id = self.0.services().terminals.inner.next_id.get();
        let weak = self.0.downgrade();
        let spawned = self.0.services().owner.with(|| {
            Terminal::spawn(options, term_prefs, &self.0.services().tasks).map(|terminal| {
                let observed_term = terminal.clone();
                let on_event = UnsyncCallback::new(move |event| {
                    let Some(ctx) = weak.upgrade() else {
                        return;
                    };
                    if ctx.services().terminals.inner.sealed.get() {
                        return;
                    }
                    if let TerminalEvent::Closed(_) = event {
                        let policy = ctx
                            .services()
                            .terminals
                            .find_session(id)
                            .map_or(CloseOnExit::Always, |entry| entry.close_on_exit);
                        let should_close =
                            match (policy, observed_term.status().try_get_untracked()) {
                                (CloseOnExit::Never, _) => false,
                                (
                                    CloseOnExit::OnSuccess,
                                    Some(Status::Exited {
                                        code: 0,
                                        signal: None,
                                    }),
                                ) => true,
                                (
                                    CloseOnExit::Always,
                                    Some(Status::Exited { .. } | Status::Closed),
                                ) => true,
                                _ => false,
                            };
                        if should_close {
                            TerminalDock(&ctx).close_terminal_session(id);
                        }
                    }
                });
                terminal.on_event(on_event);
                let entry = SessionEntry {
                    id,
                    terminal: terminal.clone(),
                    view_ref: NodeRef::new(),
                    started_in: path,
                    custom_title: RwSignal::new_local(custom_title),
                    close_on_exit,
                    closing: Cell::new(false),
                };
                (terminal, entry)
            })
        });

        let (terminal, entry) = match spawned {
            Ok(pair) => pair,
            Err(err) => {
                self.0.report_notice(err.to_string());
                return;
            }
        };

        self.0.services().terminals.inner.next_id.set(id + 1);
        {
            self.0
                .services()
                .terminals
                .inner
                .sessions
                .borrow_mut()
                .push(entry);
        }
        let _ = self.0.services().terminals.active.try_set(Some(id));
        self.0.services().terminals.bump();
        terminal.focus();
    }

    pub(super) fn switch_terminal_directory(&self) {
        if self.0.services().terminals.inner.sealed.get()
            || self
                .0
                .services()
                .terminals
                .inner
                .rename_dialog
                .try_get_untracked()
                .flatten()
                .is_some()
        {
            return;
        }
        let active_running = self
            .0
            .services()
            .terminals
            .active
            .try_get_untracked()
            .flatten()
            .and_then(|id| self.0.services().terminals.find_session(id))
            .is_some_and(|entry| {
                !entry.closing.get()
                    && entry.terminal.status().try_get_untracked() == Some(Status::Running)
            });
        if !active_running {
            return;
        }
        let Some(dir) = self.active_local_directory_untracked() else {
            return;
        };
        // Never inject a cd/Enter command into an existing shell buffer: start a fresh session at cwd.
        self.new_terminal_at(dir);
    }

    pub(super) fn paste_paths_to_active_terminal(&self, paths: &[PathBuf]) -> bool {
        if self.0.services().terminals.inner.sealed.get()
            || paths.is_empty()
            || !self.terminal_visible_untracked()
        {
            return false;
        }
        if let Some(id) = self
            .0
            .services()
            .terminals
            .active
            .try_get_untracked()
            .flatten()
            && let Some(entry) = self.0.services().terminals.find_session(id)
            && !entry.closing.get()
        {
            entry.terminal.paste_paths(paths);
            entry.terminal.focus();
            return true;
        }
        false
    }

    pub(in crate::pages::workspace) fn observe_terminals(&self) {
        if let Some(content_height) = self
            .0
            .services()
            .preferences
            .snapshot()
            .files
            .terminal_content_height
            && let Some((_, available)) = self
                .0
                .services()
                .terminals
                .inner
                .workspace_size
                .try_get_untracked()
            && available > MIN_CONTENT_HEIGHT + MIN_DOCK_HEIGHT
        {
            let target = self
                .0
                .services()
                .terminals
                .clamped_height((available - content_height).max(MIN_DOCK_HEIGHT));
            let _ = self.0.services().terminals.inner.height.try_set(target);
        }

        // Folder navigation NEVER injects auto-cd commands into running shells.
        // Pre-capture the shutdown scope so window-close cleanup never queries `Gds::try_current()`
        // during `on_cleanup_local`.
        let shutdown_scope = Gds::try_current()
            .map(|gds| gds.tasks().scope())
            .unwrap_or_else(|| self.0.scope());
        self.0
            .services()
            .terminals
            .set_shutdown_scope(shutdown_scope.clone());
        let shutdown_dock = self.0.services().terminals.clone();

        self.0.services().owner.with(|| {
            on_cleanup_local(move || {
                shutdown_dock.shutdown_all(Some(&shutdown_scope));
            });
        });
    }

    pub(super) fn handle_terminal_shortcut(&self, key: &Key, modifiers: Modifiers) -> bool {
        if self.0.services().terminals.inner.sealed.get() {
            return false;
        }
        let key_event = KeyEvent {
            key: key.clone(),
            key_without_modifiers: key.clone(),
            physical: PhysicalKey::Unidentified(0),
            location: KeyLocation::Standard,
            repeat: false,
        };
        if Command::Terminal.matches(&key_event, modifiers) {
            self.toggle_terminal();
            return true;
        }
        if Command::NextTab.matches(&key_event, modifiers) {
            self.cycle_terminal_session(false);
            return true;
        }
        if Command::PreviousTab.matches(&key_event, modifiers) {
            self.cycle_terminal_session(true);
            return true;
        }
        if *key == Key::Named(NamedKey::F6) && modifiers.is_empty() {
            if Geometry(self.0).height_tier_untracked() == gds::ui::window::HeightTier::Micro {
                let _ = self.0.chrome().terminal.try_set(false);
            } else {
                let _ = self.0.services().terminals.inner.maximized.try_set(false);
            }
            self.0.focus_content();
            return true;
        }
        if *key == Key::Named(NamedKey::F2) && modifiers.is_empty() {
            if let Some(id) = self
                .0
                .services()
                .terminals
                .active
                .try_get_untracked()
                .flatten()
            {
                self.begin_terminal_rename(id);
            }
            return true;
        }
        let ctrl_only = modifiers.contains(Modifiers::CONTROL)
            && !modifiers.contains(Modifiers::ALT)
            && !modifiers.contains(Modifiers::META);
        if ctrl_only && let Key::Character(ch) = key {
            if ch.eq_ignore_ascii_case("n") {
                self.new_terminal();
                return true;
            }
            if ch.eq_ignore_ascii_case("w") {
                if let Some(id) = self
                    .0
                    .services()
                    .terminals
                    .active
                    .try_get_untracked()
                    .flatten()
                {
                    self.close_terminal_session(id);
                }
                return true;
            }
        }
        false
    }
}
