//! Pure menu surface, target snapshot, and column-scope state.

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    path::PathBuf,
};

use gds::service::plugins_js::ResolvedPluginMenu;
use tokio_util::sync::CancellationToken;
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RwSignal};

use super::{
    model::{Row, RowKey, State},
    ui_flags::StatusKind,
};
use crate::{
    entities::{
        file::columns::Layout,
        location::{Location, volumes},
    },
    shared::lib::selection::Selection,
};

#[derive(Clone, PartialEq, Eq)]
pub(in crate::pages::workspace) struct DirectoryTarget {
    tab: u64,
    path: PathBuf,
}

impl DirectoryTarget {
    pub(in crate::pages::workspace) fn from_state(state: &State) -> Option<Self> {
        let tab = state.tab();
        tab.navigation
            .path()
            .filter(|_| !tab.navigation.is_loading())
            .map(|path| Self {
                tab: tab.id,
                path: path.to_owned(),
            })
    }

    pub(in crate::pages::workspace) fn matches_state(&self, state: &State) -> bool {
        state.tab().id == self.tab && state.tab().navigation.path() == Some(self.path.as_path())
    }

    pub(in crate::pages::workspace) fn removal_in_progress(
        &self,
        volumes: &volumes::Service,
    ) -> bool {
        volumes.removal_in_progress(&self.path)
    }

    pub(in crate::pages::workspace) fn current_path(&self, state: &State) -> Option<PathBuf> {
        self.matches_state(state).then(|| self.path.clone())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(in crate::pages::workspace) struct SelectionTarget {
    tab: u64,
    location: Location,
    row: RowKey,
    selected: Selection<RowKey>,
}

impl SelectionTarget {
    pub(in crate::pages::workspace) fn from_state(state: &State, row: RowKey) -> Self {
        Self {
            tab: state.tab().id,
            location: state.tab().navigation.location().clone(),
            row,
            selected: state.tab().navigation.view().selection.clone(),
        }
    }

    pub(in crate::pages::workspace) fn matches_state(&self, state: &State) -> bool {
        let tab = state.tab();
        tab.id == self.tab
            && *tab.navigation.location() == self.location
            && tab.rows.iter().any(|row| row.key() == self.row)
            && tab.navigation.view().selection == self.selected
    }

    pub(in crate::pages::workspace) fn resolve_row(&self, state: &State) -> Option<Row> {
        state
            .tab()
            .rows
            .iter()
            .find(|row| row.key() == self.row)
            .cloned()
    }
}

#[derive(Clone, Copy)]
pub(in crate::pages::workspace) enum DirectoryAction {
    NewFolder,
    Paste,
    InternalTerminal,
    Terminal,
    Refresh,
}

impl DirectoryAction {
    pub(in crate::pages::workspace) fn label(self) -> &'static str {
        match self {
            Self::NewFolder => "new-folder",
            Self::Paste => "paste-files",
            Self::InternalTerminal => "files-terminal-open-here",
            Self::Terminal => "terminal-open-external",
            Self::Refresh => "refresh",
        }
    }
}

#[derive(Clone)]
pub(in crate::pages::workspace) enum Surface {
    Closed,
    Application,
    Page,
    Sort,
    Selection {
        target: SelectionTarget,
        x: f32,
        y: f32,
    },
    Directory {
        target: DirectoryTarget,
        x: f32,
        y: f32,
    },
    RemoteDirectory {
        tab: u64,
        address: gds::service::remote::Address,
        x: f32,
        y: f32,
    },
    ArchiveDirectory {
        tab: u64,
        address: gds::service::archive::ArchiveAddress,
        x: f32,
        y: f32,
    },
    Trash {
        tab: u64,
        x: f32,
        y: f32,
    },
    Tab {
        id: u64,
        x: f32,
        y: f32,
    },
    Volume {
        volume: volumes::Volume,
        x: f32,
        y: f32,
    },
    QuickAccessSection {
        x: f32,
        y: f32,
    },
    QuickAccessItem {
        path: PathBuf,
        x: f32,
        y: f32,
    },
    History {
        tab: u64,
        visits: Vec<(usize, Location)>,
        x: f32,
        y: f32,
    },
    Status(StatusKind),
    Columns {
        location: Location,
        layout: RwSignal<Layout, LocalStorage>,
        scope: RwSignal<ColumnScope, LocalStorage>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::pages::workspace) enum ColumnScope {
    Location,
    Default,
}

impl ColumnScope {
    pub(in crate::pages::workspace) fn as_value(self) -> &'static str {
        match self {
            Self::Location => "location",
            Self::Default => "default",
        }
    }

    pub(in crate::pages::workspace) fn from_value(value: &str) -> Self {
        match value {
            "default" => Self::Default,
            _ => Self::Location,
        }
    }
}

/// Per-open reactive state for asynchronous JS plugin context-menu probing and grace window.
pub(in crate::pages::workspace) struct PluginMenuProbe {
    open_id: Cell<u64>,
    active_cancel: RefCell<Option<CancellationToken>>,
    resolved: RwSignal<Option<(u64, ResolvedPluginMenu)>, LocalStorage>,
    holding_popup: RwSignal<bool, LocalStorage>,
    generation: RwSignal<u64, LocalStorage>,
    /// Deduplicates dynamic probe error toasts within the same plugin catalog revision; resets on
    /// hot reload so editing a broken plugin immediately reports any remaining errors.
    reported_probe_errors: RefCell<(u64, HashSet<String>)>,
}

impl PluginMenuProbe {
    fn new() -> Self {
        Self {
            open_id: Cell::new(0),
            active_cancel: RefCell::new(None),
            resolved: RwSignal::new_local(None),
            holding_popup: RwSignal::new_local(false),
            generation: RwSignal::new_local(0),
            reported_probe_errors: RefCell::new((0, HashSet::new())),
        }
    }

    pub(in crate::pages::workspace) fn take_new_probe_errors(
        &self,
        catalog_revision: u64,
        errors: &[String],
    ) -> Vec<String> {
        if errors.is_empty() {
            return Vec::new();
        }
        let mut guard = self.reported_probe_errors.borrow_mut();
        if guard.0 != catalog_revision {
            guard.0 = catalog_revision;
            guard.1.clear();
        }
        let mut fresh = Vec::new();
        for err in errors {
            if guard.1.insert(err.clone()) {
                fresh.push(err.clone());
            }
        }
        fresh
    }

    pub(in crate::pages::workspace) fn generation(&self) -> RwSignal<u64, LocalStorage> {
        self.generation
    }

    pub(in crate::pages::workspace) fn bump_generation(&self) {
        let _ = self.generation.try_update(|g| *g = g.saturating_add(1));
    }

    pub(in crate::pages::workspace) fn reset(&self) {
        if let Some(cancel) = self.active_cancel.borrow_mut().take() {
            cancel.cancel();
        }
        self.open_id.set(self.open_id.get().wrapping_add(1));
        let _ = self.resolved.try_set(None);
        let _ = self.holding_popup.try_set(false);
    }

    pub(in crate::pages::workspace) fn begin_probe(
        &self,
        hold_popup: bool,
    ) -> (u64, CancellationToken) {
        self.reset();
        let id = self.open_id.get();
        let cancel = CancellationToken::new();
        *self.active_cancel.borrow_mut() = Some(cancel.clone());
        let _ = self.holding_popup.try_set(hold_popup);
        (id, cancel)
    }

    pub(in crate::pages::workspace) fn is_current(&self, id: u64) -> bool {
        self.open_id.get() == id
    }

    pub(in crate::pages::workspace) fn finish_grace_window(&self, id: u64) {
        if self.open_id.get() == id {
            let _ = self.holding_popup.try_set(false);
        }
    }

    pub(in crate::pages::workspace) fn commit_resolved(
        &self,
        id: u64,
        menu: ResolvedPluginMenu,
    ) -> bool {
        if self.open_id.get() != id {
            return false;
        }
        let was_holding = self.holding_popup.try_get_untracked().unwrap_or(false);
        let has_nodes = !menu.is_empty();
        let _ = self.resolved.try_set(Some((id, menu)));
        let _ = self.holding_popup.try_set(false);
        // Only patch an already-visible popup; when releasing the grace hold, PointMenu opens
        // freshly from `None -> Some(pos)` and renders the merged entries on first paint.
        if !was_holding && has_nodes {
            self.bump_generation();
        }
        true
    }

    pub(in crate::pages::workspace) fn holding_popup(&self) -> bool {
        self.holding_popup.get()
    }

    pub(in crate::pages::workspace) fn current_resolved(&self) -> Option<ResolvedPluginMenu> {
        let id = self.open_id.get();
        self.resolved
            .try_with_untracked(|slot| {
                slot.as_ref()
                    .and_then(|(slot_id, menu)| (*slot_id == id).then(|| menu.clone()))
            })
            .flatten()
    }
}

pub(in crate::pages::workspace) struct Menus {
    pub(in crate::pages::workspace) surface: RwSignal<Surface, LocalStorage>,
    pub(in crate::pages::workspace) plugin_probe: PluginMenuProbe,
}

impl Menus {
    pub(in crate::pages::workspace) fn new() -> Self {
        Self {
            surface: RwSignal::new_local(Surface::Closed),
            plugin_probe: PluginMenuProbe::new(),
        }
    }

    pub(in crate::pages::workspace) fn is_open(&self) -> bool {
        !matches!(self.surface.get_untracked(), Surface::Closed)
    }

    pub(in crate::pages::workspace) fn set_surface(&self, next: Surface) {
        let previous = self.surface.try_get_untracked();
        if matches!((&previous, &next), (Some(Surface::Closed), Surface::Closed)) {
            return;
        }
        self.plugin_probe.reset();
        let next_columns = match &next {
            Surface::Columns { layout, scope, .. } => Some((*layout, *scope)),
            _ => None,
        };
        let _ = self.surface.try_set(next);
        if let Some(Surface::Columns { layout, scope, .. }) = previous {
            if next_columns.is_none_or(|(next_layout, _)| next_layout != layout) {
                layout.dispose();
            }
            if next_columns.is_none_or(|(_, next_scope)| next_scope != scope) {
                scope.dispose();
            }
        }
    }

    pub(in crate::pages::workspace) fn close(&self) {
        self.set_surface(Surface::Closed);
    }
}
