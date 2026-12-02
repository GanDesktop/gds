//! Drop-target registry, hit testing, sidebar gap resolution, and spring-loading timers.

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use gds::ui::drag::drop_hit_test;
use zgui::prelude::*;
use zgui::reactive::{RwSignal, Signal};
use zgui::view::{TimeoutHandle, Timers};

use super::DragCoordinator;
use super::geometry::{
    CssRect, GapIndicator, QUICK_ACCESS_GAP_EDGE_BAND, SidebarGapSection, SidebarGapTarget,
    TAB_GAP_EDGE_BAND, resolve_list_gap,
};
use crate::pages::workspace::{navigation::Navigator, projection::Rows, state::context::Context};

const SPRING_LOAD_DELAY: Duration = Duration::from_millis(600);

#[derive(Clone)]
pub(in super::super) enum TargetKind {
    Folder(PathBuf),
    Tab(u64),
    QuickAccessGap(usize),
    TabGap(usize),
    TerminalPane {
        is_visible: Rc<dyn Fn() -> bool>,
        on_drop: Rc<dyn Fn(&[PathBuf])>,
    },
    Unsupported,
}

#[derive(Clone)]
pub(super) struct RegisteredTarget {
    token: u64,
    pub(super) key: String,
    node: NodeRef,
    pub(super) kind: TargetKind,
}

#[derive(Clone)]
pub(super) struct RegisteredTab {
    token: u64,
    pub(super) id: u64,
    pub(super) pinned: bool,
    node: NodeRef,
}

#[derive(Clone)]
pub(super) struct RegisteredQuickAccess {
    token: u64,
    pub(super) path: PathBuf,
    node: NodeRef,
}

struct SpringLoad {
    _timer: TimeoutHandle,
}

#[derive(Clone, Copy)]
enum SpringSource {
    External,
    Overlay,
}

/// Encapsulated drop-target tables, sidebar insertion gap state, and spring-loading timers.
pub(super) struct DropRegistry {
    sidebar_gap: RwSignal<Option<SidebarGapTarget>, LocalStorage>,
    targets: RefCell<Vec<RegisteredTarget>>,
    tabs: RefCell<Vec<RegisteredTab>>,
    quick_access_zones: RefCell<Vec<(u64, NodeRef)>>,
    quick_access_rows: RefCell<Vec<RegisteredQuickAccess>>,
    spring: RefCell<Option<SpringLoad>>,
    external_spring_key: RefCell<Option<String>>,
    next_token: Cell<u64>,
}

impl DropRegistry {
    pub(super) fn new() -> Self {
        Self {
            sidebar_gap: RwSignal::new_local(None),
            targets: RefCell::new(Vec::new()),
            tabs: RefCell::new(Vec::new()),
            quick_access_zones: RefCell::new(Vec::new()),
            quick_access_rows: RefCell::new(Vec::new()),
            spring: RefCell::new(None),
            external_spring_key: RefCell::new(None),
            next_token: Cell::new(1),
        }
    }

    fn alloc_token(&self) -> u64 {
        let token = self.next_token.get();
        self.next_token.set(token.saturating_add(1));
        token
    }

    fn sidebar_gap_signal(&self) -> Signal<Option<SidebarGapTarget>, LocalStorage> {
        self.sidebar_gap.into()
    }

    fn set_sidebar_gap(&self, target: Option<SidebarGapTarget>) {
        if self.sidebar_gap.get_untracked() != target {
            self.sidebar_gap.set(target);
        }
    }

    fn clear_sidebar_gap(&self) {
        if self.sidebar_gap.get_untracked().is_some() {
            self.sidebar_gap.set(None);
        }
    }

    fn is_sidebar_gap_active(&self, section: SidebarGapSection) -> bool {
        self.sidebar_gap
            .get_untracked()
            .is_some_and(|gap| gap.section == section)
    }

    fn resolve_sidebar_gap(
        &self,
        ctx: &Context,
        section: SidebarGapSection,
        pos: (f32, f32),
        allow_edge_band: bool,
    ) -> Option<SidebarGapTarget> {
        match section {
            SidebarGapSection::Tabs => {
                let container = CssRect::from_node(&ctx.focus().tabs)?;
                if !container.contains(pos) {
                    return None;
                }
                let (tab_ids, pinned_end) = ctx.read_untracked(|state| {
                    let ids: Vec<u64> = state.tabs.iter().map(|tab| tab.id).collect();
                    let pinned_end = state
                        .tabs
                        .iter()
                        .position(|tab| !tab.pinned)
                        .unwrap_or(state.tabs.len());
                    (ids, pinned_end)
                });
                let tabs = self.tabs.borrow();
                let rows: Vec<CssRect> = tab_ids
                    .iter()
                    .filter_map(|id| {
                        tabs.iter()
                            .rev()
                            .filter(|item| item.id == *id)
                            .find_map(|item| CssRect::from_node(&item.node))
                    })
                    .collect();
                let edge_band = if allow_edge_band {
                    TAB_GAP_EDGE_BAND
                } else {
                    0.0
                };
                resolve_list_gap(
                    SidebarGapSection::Tabs,
                    container,
                    &rows,
                    pos,
                    edge_band,
                    pinned_end.min(rows.len()),
                )
            }
            SidebarGapSection::QuickAccess => {
                let zone = self
                    .quick_access_zones
                    .borrow()
                    .iter()
                    .rev()
                    .find_map(|(_, node)| CssRect::from_node(node))?;
                if !zone.contains(pos) {
                    return None;
                }
                let qa_paths = ctx.read_untracked(|state| {
                    state
                        .places
                        .quick_access
                        .iter()
                        .filter_map(|loc| loc.local_path().map(Path::to_path_buf))
                        .collect::<Vec<_>>()
                });
                let scroll = CssRect::from_node(&ctx.focus().quick_access);
                if let Some(scroll) = scroll
                    && scroll.contains(pos)
                {
                    let registered = self.quick_access_rows.borrow();
                    let rows: Vec<CssRect> = qa_paths
                        .iter()
                        .filter_map(|path| {
                            registered
                                .iter()
                                .rev()
                                .filter(|item| item.path == *path)
                                .find_map(|item| CssRect::from_node(&item.node))
                        })
                        .collect();
                    if rows.is_empty() {
                        return Some(SidebarGapTarget {
                            section: SidebarGapSection::QuickAccess,
                            index: 0,
                            indicator: GapIndicator::Section,
                        });
                    }
                    let edge_band = if allow_edge_band {
                        QUICK_ACCESS_GAP_EDGE_BAND
                    } else {
                        0.0
                    };
                    return resolve_list_gap(
                        SidebarGapSection::QuickAccess,
                        scroll,
                        &rows,
                        pos,
                        edge_band,
                        0,
                    );
                }
                Some(SidebarGapTarget {
                    section: SidebarGapSection::QuickAccess,
                    index: qa_paths.len(),
                    indicator: GapIndicator::Section,
                })
            }
        }
    }

    fn register_target(&self, key: String, node: NodeRef, kind: TargetKind) -> u64 {
        let token = self.alloc_token();
        let mut targets = self.targets.borrow_mut();
        targets.push(RegisteredTarget {
            token,
            key,
            node,
            kind,
        });
        token
    }

    fn unregister_target(&self, token: u64) {
        self.targets.borrow_mut().retain(|item| item.token != token);
    }

    fn register_tab(&self, id: u64, pinned: bool, node: NodeRef) -> u64 {
        let token = self.alloc_token();
        let mut tabs = self.tabs.borrow_mut();
        tabs.push(RegisteredTab {
            token,
            id,
            pinned,
            node,
        });
        token
    }

    fn unregister_tab(&self, token: u64) {
        self.tabs.borrow_mut().retain(|item| item.token != token);
    }

    fn register_quick_access_zone(&self, node: NodeRef) -> u64 {
        let token = self.alloc_token();
        self.quick_access_zones.borrow_mut().push((token, node));
        token
    }

    fn unregister_quick_access_zone(&self, token: u64) {
        self.quick_access_zones
            .borrow_mut()
            .retain(|(item_token, _)| *item_token != token);
    }

    fn hit_quick_access_zone(&self, pos: (f32, f32)) -> bool {
        self.quick_access_zones
            .borrow()
            .iter()
            .rev()
            .any(|(_, node)| drop_hit_test(node, pos))
    }

    fn register_quick_access_row(&self, path: PathBuf, node: NodeRef) -> u64 {
        let token = self.alloc_token();
        let mut rows = self.quick_access_rows.borrow_mut();
        rows.push(RegisteredQuickAccess { token, path, node });
        token
    }

    fn unregister_quick_access_row(&self, token: u64) {
        self.quick_access_rows
            .borrow_mut()
            .retain(|item| item.token != token);
    }

    fn hit_quick_access_row(&self, pos: (f32, f32)) -> Option<RegisteredQuickAccess> {
        self.quick_access_rows
            .borrow()
            .iter()
            .rev()
            .find(|item| drop_hit_test(&item.node, pos))
            .cloned()
    }

    fn hit_hover_target(
        &self,
        pos: (f32, f32),
        excluded_sources: &HashSet<PathBuf>,
        copy_mode: bool,
    ) -> Option<RegisteredTarget> {
        let suppress_same_parent = !copy_mode && !excluded_sources.is_empty();
        self.targets
            .borrow()
            .iter()
            .rev()
            .find(|item| {
                match &item.kind {
                    TargetKind::Unsupported
                    | TargetKind::QuickAccessGap(_)
                    | TargetKind::TabGap(_) => return false,
                    TargetKind::TerminalPane { is_visible, .. } if !is_visible() => return false,
                    TargetKind::Folder(dest)
                        if excluded_sources
                            .iter()
                            .any(|src| dest == src || dest.starts_with(src))
                            || (suppress_same_parent
                                && excluded_sources
                                    .iter()
                                    .all(|src| src.parent() == Some(dest.as_path()))) =>
                    {
                        return false;
                    }
                    _ => {}
                }
                drop_hit_test(&item.node, pos)
            })
            .cloned()
    }

    fn hit_drop_target(&self, pos: (f32, f32)) -> Option<RegisteredTarget> {
        self.targets
            .borrow()
            .iter()
            .rev()
            .find(|item| {
                if let TargetKind::TerminalPane { is_visible, .. } = &item.kind
                    && !is_visible()
                {
                    return false;
                }
                drop_hit_test(&item.node, pos)
            })
            .cloned()
    }

    fn hit_tab(&self, pos: (f32, f32)) -> Option<RegisteredTab> {
        self.tabs
            .borrow()
            .iter()
            .rev()
            .find(|item| drop_hit_test(&item.node, pos))
            .cloned()
    }

    #[cfg(test)]
    fn folder_target_node(&self, folder: &Path) -> Option<NodeRef> {
        self.targets
            .borrow()
            .iter()
            .find_map(|target| match &target.kind {
                TargetKind::Folder(path) if path == folder => Some(target.node),
                _ => None,
            })
    }

    #[cfg(test)]
    fn tab_node(&self, id: u64) -> Option<NodeRef> {
        self.tabs
            .borrow()
            .iter()
            .find_map(|tab| (tab.id == id).then_some(tab.node))
    }

    #[cfg(test)]
    fn quick_access_row_node(&self, path: &Path) -> Option<NodeRef> {
        self.quick_access_rows
            .borrow()
            .iter()
            .find_map(|row| (row.path == path).then_some(row.node))
    }

    #[cfg(test)]
    fn quick_access_zone_node(&self) -> Option<NodeRef> {
        self.quick_access_zones
            .borrow()
            .last()
            .map(|(_, node)| *node)
    }

    fn clear_spring(&self) {
        *self.spring.borrow_mut() = None;
    }

    fn clear_external_spring(&self) {
        *self.external_spring_key.borrow_mut() = None;
        self.clear_spring();
    }

    fn enter_external_key(&self, key: String) -> bool {
        if self.external_spring_key.borrow().as_deref() == Some(key.as_str()) {
            return false;
        }
        *self.external_spring_key.borrow_mut() = Some(key);
        self.clear_spring();
        true
    }

    fn leave_external_key(&self, key: &str) {
        let should_clear = self
            .external_spring_key
            .borrow()
            .as_deref()
            .is_some_and(|active| active == key);
        if should_clear {
            *self.external_spring_key.borrow_mut() = None;
            self.clear_spring();
        }
    }

    fn is_external_spring_hovered(&self, expected_key: &str) -> bool {
        self.external_spring_key.borrow().as_deref() == Some(expected_key)
    }

    fn arm_spring_timer(&self, handle: TimeoutHandle) {
        *self.spring.borrow_mut() = Some(SpringLoad { _timer: handle });
    }
}

impl DragCoordinator {
    pub(in super::super) fn sidebar_gap_signal(
        &self,
    ) -> Signal<Option<SidebarGapTarget>, LocalStorage> {
        self.registry.sidebar_gap_signal()
    }

    pub(in super::super) fn set_sidebar_gap(&self, target: Option<SidebarGapTarget>) {
        self.registry.set_sidebar_gap(target);
    }

    pub(in super::super) fn clear_sidebar_gap(&self) {
        self.registry.clear_sidebar_gap();
    }

    pub(in super::super) fn is_sidebar_gap_active(&self, section: SidebarGapSection) -> bool {
        self.registry.is_sidebar_gap_active(section)
    }

    pub(in super::super) fn resolve_sidebar_gap(
        &self,
        ctx: &Context,
        section: SidebarGapSection,
        pos: (f32, f32),
        allow_edge_band: bool,
    ) -> Option<SidebarGapTarget> {
        self.registry
            .resolve_sidebar_gap(ctx, section, pos, allow_edge_band)
    }

    pub(in super::super) fn alloc_token(&self) -> u64 {
        self.registry.alloc_token()
    }

    pub(in super::super) fn register_target(
        &self,
        key: String,
        node: NodeRef,
        kind: TargetKind,
    ) -> u64 {
        self.registry.register_target(key, node, kind)
    }

    pub(in super::super) fn unregister_target(&self, token: u64) {
        self.registry.unregister_target(token);
    }

    pub(in super::super) fn register_tab(&self, id: u64, pinned: bool, node: NodeRef) -> u64 {
        self.registry.register_tab(id, pinned, node)
    }

    pub(in super::super) fn unregister_tab(&self, token: u64) {
        self.registry.unregister_tab(token);
    }

    pub(in super::super) fn register_quick_access_zone(&self, node: NodeRef) -> u64 {
        self.registry.register_quick_access_zone(node)
    }

    pub(in super::super) fn unregister_quick_access_zone(&self, token: u64) {
        self.registry.unregister_quick_access_zone(token);
    }

    pub(super) fn hit_quick_access_zone(&self, pos: (f32, f32)) -> bool {
        self.registry.hit_quick_access_zone(pos)
    }

    pub(in super::super) fn register_quick_access_row(&self, path: PathBuf, node: NodeRef) -> u64 {
        self.registry.register_quick_access_row(path, node)
    }

    pub(in super::super) fn unregister_quick_access_row(&self, token: u64) {
        self.registry.unregister_quick_access_row(token);
    }

    pub(super) fn hit_quick_access_row(&self, pos: (f32, f32)) -> Option<RegisteredQuickAccess> {
        self.registry.hit_quick_access_row(pos)
    }

    pub(super) fn hit_drop_target(&self, pos: (f32, f32)) -> Option<RegisteredTarget> {
        self.registry.hit_drop_target(pos)
    }

    pub(super) fn hit_tab(&self, pos: (f32, f32)) -> Option<RegisteredTab> {
        self.registry.hit_tab(pos)
    }

    #[cfg(test)]
    pub(in super::super) fn folder_target_node(&self, folder: &Path) -> Option<NodeRef> {
        self.registry.folder_target_node(folder)
    }

    #[cfg(test)]
    pub(in super::super) fn tab_node(&self, id: u64) -> Option<NodeRef> {
        self.registry.tab_node(id)
    }

    #[cfg(test)]
    pub(in super::super) fn quick_access_row_node(&self, path: &Path) -> Option<NodeRef> {
        self.registry.quick_access_row_node(path)
    }

    #[cfg(test)]
    pub(in super::super) fn quick_access_zone_node(&self) -> Option<NodeRef> {
        self.registry.quick_access_zone_node()
    }

    pub(super) fn clear_spring(&self) {
        self.registry.clear_spring();
    }

    pub(in super::super) fn clear_external_spring(&self) {
        self.registry.clear_external_spring();
    }

    pub(in super::super) fn enter_external_spring_target(
        self: &Rc<Self>,
        ctx: &Context,
        key: String,
        kind: TargetKind,
    ) {
        if !self.registry.enter_external_key(key.clone()) {
            return;
        }
        self.schedule_spring_load(ctx, key, kind, SpringSource::External);
    }

    pub(in super::super) fn leave_external_spring_target(&self, key: &str) {
        self.registry.leave_external_key(key);
    }

    pub(super) fn update_file_drag_hover(self: &Rc<Self>, ctx: &Context, pos: (f32, f32)) {
        let all_dirs = ctx.drag().sources.all_sources_are_directories();
        if let Some(gap) = self
            .resolve_sidebar_gap(ctx, SidebarGapSection::Tabs, pos, all_dirs)
            .or_else(|| {
                self.resolve_sidebar_gap(ctx, SidebarGapSection::QuickAccess, pos, all_dirs)
            })
        {
            self.overlay.set_hovered_target(None);
            self.clear_spring();
            if all_dirs {
                self.set_sidebar_gap(Some(gap));
            } else {
                self.clear_sidebar_gap();
            }
            return;
        }
        self.clear_sidebar_gap();
        let excluded = ctx.drag().sources.local_paths().unwrap_or_default();
        let target =
            self.registry
                .hit_hover_target(pos, &excluded, self.copy_modifier.get_untracked());
        let next_key = target.as_ref().map(|t| t.key.clone());
        let prev_key = self.overlay.hovered_target().get_untracked();
        if next_key == prev_key {
            return;
        }
        self.overlay.set_hovered_target(next_key);
        self.clear_spring();
        let Some(target) = target else {
            return;
        };
        self.schedule_spring_load(ctx, target.key, target.kind, SpringSource::Overlay);
    }

    fn is_spring_still_hovered(&self, source: SpringSource, expected_key: &str) -> bool {
        match source {
            SpringSource::External => self.registry.is_external_spring_hovered(expected_key),
            SpringSource::Overlay => {
                self.overlay.hovered_target().get_untracked().as_deref() == Some(expected_key)
            }
        }
    }

    fn schedule_spring_load(
        self: &Rc<Self>,
        ctx: &Context,
        expected_key: String,
        kind: TargetKind,
        source: SpringSource,
    ) {
        let already_open = match &kind {
            TargetKind::Folder(dest) => {
                ctx.read_untracked(|state| state.tab().navigation.path() == Some(dest.as_path()))
            }
            TargetKind::Tab(tab_id) => ctx.read_untracked(|state| state.tab().id == *tab_id),
            TargetKind::QuickAccessGap(_)
            | TargetKind::TabGap(_)
            | TargetKind::TerminalPane { .. }
            | TargetKind::Unsupported => {
                return;
            }
        };
        if already_open {
            return;
        }
        let Some(timers) = Timers::current() else {
            return;
        };
        let weak = ctx.downgrade();
        let spring_coord = Rc::downgrade(self);
        let handle = timers.set_timeout(SPRING_LOAD_DELAY, move || {
            let Some(ctx) = weak.upgrade() else {
                return;
            };
            let Some(coord) = spring_coord.upgrade() else {
                return;
            };
            if !coord.is_spring_still_hovered(source, &expected_key) {
                return;
            }
            let nav = Navigator(&ctx);
            match kind {
                TargetKind::Folder(dest) => {
                    let location = Rows(&ctx).local_location(&dest);
                    nav.open(location);
                }
                TargetKind::Tab(tab_id) => {
                    if let Some(index) = nav.tab_index(tab_id) {
                        nav.select_tab(index);
                    }
                }
                TargetKind::QuickAccessGap(_)
                | TargetKind::TabGap(_)
                | TargetKind::TerminalPane { .. }
                | TargetKind::Unsupported => {}
            }
        });
        self.registry.arm_spring_timer(handle);
    }
}
