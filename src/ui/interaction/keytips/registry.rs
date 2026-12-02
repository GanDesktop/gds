use std::cell::Cell;

use zgui::geom::{Css, CssPx, Device, DevicePx, Rect, Size};
use zgui::prelude::*;
use zgui::reactive::{
    LocalStorage, RwSignal, Signal, on_cleanup_local, provide_local_context, use_local_context,
};
use zgui::view::current_host;
use zgui::vocab::{Key, Modifiers, NamedKey};

use crate::ui::interaction::shortcut::{HeldModifier, Shortcut};
use crate::ui::support::node_css_bounds;

/// Window-local modal dialog identifier inherited by controls mounted inside a modal dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DialogScopeId(pub u64);

impl DialogScopeId {
    /// Returns the enclosing modal dialog scope, if the caller is mounted inside one.
    #[must_use]
    pub fn current() -> Option<Self> {
        let id = zgui::reactive::is_ui_thread()
            .then(use_local_context::<Self>)
            .flatten()?;
        if let Some(origin) = use_local_context::<ModalRegistration>() {
            let current_window = KeytipWindow::try_current()?;
            if origin.window.hosts != current_window.hosts {
                return None;
            }
        }
        Some(id)
    }
}

#[derive(Clone, Copy)]
struct OcclusionEntry {
    id: u64,
    owner_node: NodeRef,
    surface_node: NodeRef,
    visible: Signal<bool, LocalStorage>,
    observed_bounds: Signal<Option<Rect<DevicePx, Device>>, LocalStorage>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct KeytipWindow {
    sequence: StoredValue<u64, LocalStorage>,
    hosts: StoredValue<Vec<KeytipRegistry>, LocalStorage>,
    occlusions: RwSignal<Vec<OcclusionEntry>, LocalStorage>,
    fallback_modals: RwSignal<Vec<u64>, LocalStorage>,
}

impl KeytipWindow {
    fn try_current() -> Option<Self> {
        crate::app::ui::host::state()
    }

    fn current() -> Self {
        Self::try_current().expect("register keytips under a mounted owner")
    }

    fn try_next_id(self) -> Option<u64> {
        self.sequence.try_update_value(|id| {
            *id += 1;
            *id
        })
    }

    fn next_id(self) -> u64 {
        self.try_next_id().expect("keytip window is mounted")
    }
}

// Ownerless API callers can identify a single host without retaining any window or signal.
thread_local! {
    static HOST_COUNTS: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

struct CountedHost {
    modal: Cell<bool>,
}

impl CountedHost {
    fn new() -> Self {
        HOST_COUNTS.update(|(hosts, active)| (hosts + 1, active));
        Self {
            modal: Cell::new(false),
        }
    }

    fn set_modal(&self, open: bool) {
        let previous = self.modal.replace(open);
        if previous != open {
            HOST_COUNTS.update(|(hosts, active)| {
                (hosts, active + usize::from(open) - usize::from(previous))
            });
        }
    }
}

impl Drop for CountedHost {
    fn drop(&mut self) {
        HOST_COUNTS.update(|(hosts, active)| (hosts - 1, active - usize::from(self.modal.get())));
    }
}

/// Registers a floating overlay surface (such as the notification toast stack) whose bounds
/// occlude underlying keytips while `visible` is `true`. Cleaned up automatically on unmount.
pub(crate) fn register_occlusion_surface(
    owner_node: NodeRef,
    surface_node: NodeRef,
    visible: Signal<bool, LocalStorage>,
) {
    let Some(window) = KeytipWindow::try_current() else {
        return;
    };
    let Some(id) = window.try_next_id() else {
        return;
    };
    let observed_bounds = if current_host().is_some() {
        surface_node.observe_border_box_while(move || visible.try_get() == Some(true))
    } else {
        Signal::stored_local(None)
    };
    let _ = window.occlusions.try_update(|entries| {
        entries.push(OcclusionEntry {
            id,
            owner_node,
            surface_node,
            visible,
            observed_bounds,
        });
    });
    on_cleanup_local(move || {
        let _ = window
            .occlusions
            .try_update(|entries| entries.retain(|entry| entry.id != id));
    });
}

pub(super) fn active_occlusion_surface(
    window: KeytipWindow,
    window_root_id: Option<NodeId>,
    tracked: bool,
) -> Option<(NodeRef, Rect<CssPx, Css>)> {
    let root_id = window_root_id?;
    let find_entry = |list: &Vec<OcclusionEntry>| {
        list.iter().rev().copied().find(|entry| {
            let entry_root = entry
                .surface_node
                .window_root()
                .or_else(|| entry.owner_node.window_root())
                .and_then(|r| r.get_untracked());
            entry_root == Some(root_id)
        })
    };
    let entry = if tracked {
        window.occlusions.try_with(find_entry)
    } else {
        window.occlusions.try_with_untracked(find_entry)
    }
    .flatten()?;
    let is_visible = if tracked {
        entry.visible.try_get()
    } else {
        entry.visible.try_get_untracked()
    };
    if is_visible != Some(true) {
        return None;
    }
    if tracked {
        let _ = entry.observed_bounds.try_get();
    }
    let rect = node_css_bounds(&entry.surface_node)?;
    (rect.size.width.0 > 0.0 && rect.size.height.0 > 0.0).then_some((entry.surface_node, rect))
}

#[derive(Clone, Copy)]
pub(crate) struct ModalRegistration {
    pub id: DialogScopeId,
    window: KeytipWindow,
    stack: RwSignal<Vec<u64>, LocalStorage>,
    counted: Option<StoredValue<CountedHost, LocalStorage>>,
}

impl ModalRegistration {
    pub fn new() -> Self {
        let window = KeytipWindow::current();
        let registry = KeytipRegistry::current();
        Self {
            id: DialogScopeId(window.next_id()),
            window,
            stack: registry.map_or(window.fallback_modals, |reg| reg.modal_scopes),
            counted: registry.map(|reg| reg.counted),
        }
    }

    pub fn provide(self) {
        provide_local_context(self.id);
        provide_local_context(self);
    }

    pub fn set_open(self, open: bool) {
        let active = self.stack.try_maybe_update(|stack| {
            if stack.contains(&self.id.0) == open {
                return (false, !stack.is_empty());
            }
            if open {
                stack.push(self.id.0);
            } else {
                stack.retain(|id| *id != self.id.0);
            }
            (true, !stack.is_empty())
        });
        if let (Some(counted), Some(active)) = (self.counted, active) {
            counted.try_with_value(|host| host.set_modal(active));
        }
    }
}

/// Returns whether this window has an active modal. Outside a window only an unambiguous host answers.
#[must_use]
pub fn has_active_modal_scope() -> bool {
    if !zgui::reactive::is_ui_thread() {
        return false;
    }
    if let Some(registry) = KeytipRegistry::current() {
        return registry
            .modal_scopes
            .try_with_untracked(|s| !s.is_empty())
            .unwrap_or(false);
    }
    if let Some(window) = crate::app::ui::host::state::<KeytipWindow>() {
        if current_host().is_some() {
            let registry = window.hosts.with_value(|hosts| hosts.last().copied());
            if let Some(registry) = registry {
                return registry
                    .modal_scopes
                    .try_with_untracked(|s| !s.is_empty())
                    .unwrap_or(false);
            }
            return window.fallback_modals.with_untracked(|s| !s.is_empty());
        }
        if window.fallback_modals.with_untracked(|s| !s.is_empty()) {
            return true;
        }
    }
    HOST_COUNTS.get() == (1, 1)
}

pub(super) fn scope_allows(active_modals: &[u64], hint_scope: Option<u64>) -> bool {
    match active_modals.last().copied() {
        None => hint_scope.is_none(),
        Some(top_modal) => hint_scope == Some(top_modal),
    }
}

/// Preferred anchor placement for a floating keytip badge relative to its control.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HintPlacement {
    /// Inside an icon button or collapsed row's top-trailing corner (`EDGE_INSET = 1px`).
    Corner,
    /// Vertically centered in a wide row's trailing space (`TRAILING_INSET = 4px`).
    Trailing,
    /// Vertically centered before a trailing action occupying `f32` px from the row's right edge.
    TrailingBefore(f32),
    /// Inside a compact row's bottom-leading corner when its top-trailing corner holds an action.
    BottomLeadingCorner,
}

/// Registered floating keytip entry within the current window.
#[derive(Clone)]
pub struct StagedHint {
    pub id: u64,
    pub target: NodeRef,
    pub shortcut: Shortcut,
    pub placement: Signal<HintPlacement, LocalStorage>,
    pub enabled: Signal<bool, LocalStorage>,
    pub dialog_scope: Option<u64>,
    pub badge_ref: NodeRef,
    pub(super) observed_target: Signal<Option<Rect<DevicePx, Device>>, LocalStorage>,
    pub(super) observed_badge: Signal<Option<Size<DevicePx, Device>>, LocalStorage>,
}

/// Window-local passive modifier-hold state and staged keytip registry.
#[derive(Clone, Copy)]
pub struct KeytipRegistry {
    pub(super) window: KeytipWindow,
    counted: StoredValue<CountedHost, LocalStorage>,
    pub(super) held: RwSignal<Option<HeldModifier>, LocalStorage>,
    pub(super) effective_held: Signal<Option<HeldModifier>, LocalStorage>,
    pub(super) active: RwSignal<bool, LocalStorage>,
    pub(super) suppressed_until_release: RwSignal<bool, LocalStorage>,
    pub(super) hints: RwSignal<Vec<StagedHint>, LocalStorage>,
    pub(super) modal_scopes: RwSignal<Vec<u64>, LocalStorage>,
    next_hint_id: RwSignal<u64, LocalStorage>,
}

impl KeytipRegistry {
    pub(super) fn mount_host(active: Option<RwSignal<bool, LocalStorage>>) -> Self {
        let held = RwSignal::new_local(None);
        let active = active.unwrap_or_else(|| RwSignal::new_local(false));
        let suppressed_until_release = RwSignal::new_local(false);
        let effective_held = Signal::derive_local(move || {
            if suppressed_until_release.get() {
                None
            } else {
                held.get()
            }
        });
        let hints = RwSignal::new_local(Vec::new());
        let modal_scopes = RwSignal::new_local(Vec::new());
        let next_hint_id = RwSignal::new_local(1);

        let window = KeytipWindow::current();
        let registry = Self {
            window,
            counted: StoredValue::new_local(CountedHost::new()),
            held,
            effective_held,
            active,
            suppressed_until_release,
            hints,
            modal_scopes,
            next_hint_id,
        };
        provide_local_context(registry);

        window.hosts.update_value(|hosts| hosts.push(registry));
        on_cleanup_local(move || {
            window
                .hosts
                .try_update_value(|hosts| hosts.retain(|reg| reg.counted != registry.counted));
        });
        registry
    }

    /// Returns the enclosing window's [`KeytipRegistry`], if running inside a [`super::KeytipHost`].
    #[must_use]
    pub fn current() -> Option<Self> {
        let registry = zgui::reactive::is_ui_thread()
            .then(use_local_context::<Self>)
            .flatten()?;
        let current_window = KeytipWindow::try_current()?;
        (registry.window.hosts == current_window.hosts).then_some(registry)
    }

    /// Signal carrying the currently held modifier group (`Ctrl` or `Alt`), if any.
    #[must_use]
    pub fn held(self) -> Signal<Option<HeldModifier>, LocalStorage> {
        self.effective_held
    }

    /// Signal indicating whether any modifier group is currently active.
    #[must_use]
    pub fn active(self) -> Signal<bool, LocalStorage> {
        self.active.into()
    }

    /// Returns `true` (reactively) when `dialog_scope` is allowed to display hints right now.
    #[must_use]
    pub fn is_scope_active(self, dialog_scope: Option<u64>) -> bool {
        let modals = self.modal_scopes.get();
        scope_allows(&modals, dialog_scope)
    }

    /// Sets keytip visibility or clears the held modifier state.
    pub fn set_active(self, next_active: bool) {
        if next_active {
            self.suppressed_until_release.set(false);
            if self.held.get_untracked().is_none() {
                self.held.set(Some(HeldModifier::Alt));
            }
            self.active.set(true);
        } else {
            self.held.set(None);
            self.active.set(false);
        }
    }

    /// Updates the held modifier group immediately on key press/release.
    pub fn set_held(self, next: Option<HeldModifier>) {
        self.suppressed_until_release.set(false);
        if self.held.get_untracked() != next {
            self.held.set(next);
        }
        let is_active = next.is_some();
        if self.active.get_untracked() != is_active {
            self.active.set(is_active);
        }
    }

    /// Clears any active modifier-hold state immediately (e.g. on window focus loss).
    pub fn release(self) {
        self.set_held(None);
    }

    /// Stages a [`Shortcut`] on `target` using `placement` until the calling reactive scope cleans up.
    pub fn stage(
        self,
        target: NodeRef,
        shortcut: Shortcut,
        placement: HintPlacement,
        enabled: Signal<bool, LocalStorage>,
    ) {
        self.stage_dynamic(target, shortcut, Signal::stored_local(placement), enabled);
    }

    /// Stages a [`Shortcut`] on `target` using reactive `placement` until the calling reactive scope cleans up.
    pub fn stage_dynamic(
        self,
        target: NodeRef,
        shortcut: Shortcut,
        placement: Signal<HintPlacement, LocalStorage>,
        enabled: Signal<bool, LocalStorage>,
    ) {
        let id = self.next_hint_id.get_untracked();
        self.next_hint_id.set(id.saturating_add(1));
        let dialog_scope = DialogScopeId::current().map(|s| s.0);
        let badge_ref = NodeRef::new();
        let is_held = self.held();
        let observed_target = if current_host().is_some() {
            target.observe_border_box_while(move || is_held.try_get().flatten().is_some())
        } else {
            Signal::stored_local(None)
        };
        let observed_badge = if current_host().is_some() {
            badge_ref.observe_border_size_while(move || is_held.try_get().flatten().is_some())
        } else {
            Signal::stored_local(None)
        };

        self.hints.update(|list| {
            list.retain(|entry| entry.target != target || entry.shortcut != shortcut);
            list.push(StagedHint {
                id,
                target,
                shortcut,
                placement,
                enabled,
                dialog_scope,
                badge_ref,
                observed_target,
                observed_badge,
            });
        });

        let hints = self.hints;
        on_cleanup_local(move || {
            let _ = hints.try_update(|list| list.retain(|entry| entry.id != id));
        });
    }
}

/// Stages a [`Shortcut`] on `target` with explicit [`HintPlacement`] and reactive `enabled` guard.
pub fn stage_shortcut(
    target: NodeRef,
    shortcut: impl Into<Shortcut>,
    placement: HintPlacement,
    enabled: Signal<bool, LocalStorage>,
) {
    if let Some(registry) = KeytipRegistry::current() {
        registry.stage(target, shortcut.into(), placement, enabled);
    }
}

/// Stages a [`Shortcut`] on `target` with reactive [`HintPlacement`] and `enabled` guard.
pub fn stage_shortcut_dynamic(
    target: NodeRef,
    shortcut: impl Into<Shortcut>,
    placement: Signal<HintPlacement, LocalStorage>,
    enabled: Signal<bool, LocalStorage>,
) {
    if let Some(registry) = KeytipRegistry::current() {
        registry.stage_dynamic(target, shortcut.into(), placement, enabled);
    }
}

/// Stages a top-trailing corner keytip badge (`HintPlacement::Corner`) on `target`.
pub fn anchor(target: NodeRef, shortcut: impl Into<Shortcut>) {
    stage_shortcut(
        target,
        shortcut,
        HintPlacement::Corner,
        Signal::stored_local(true),
    );
}

/// Stages a top-trailing corner keytip badge gated by `enabled`.
pub fn anchor_when(
    target: NodeRef,
    shortcut: impl Into<Shortcut>,
    enabled: Signal<bool, LocalStorage>,
) {
    stage_shortcut(target, shortcut, HintPlacement::Corner, enabled);
}

/// Stages a row-trailing keytip badge (`HintPlacement::Trailing`) on `target`.
pub fn row_anchor(target: NodeRef, shortcut: impl Into<Shortcut>) {
    stage_shortcut(
        target,
        shortcut,
        HintPlacement::Trailing,
        Signal::stored_local(true),
    );
}

/// Stages a row-trailing keytip badge before a trailing control of width `reserved` px.
pub fn trailing_before_anchor(target: NodeRef, shortcut: impl Into<Shortcut>, reserved: f32) {
    stage_shortcut(
        target,
        shortcut,
        HintPlacement::TrailingBefore(reserved),
        Signal::stored_local(true),
    );
}

/// Stages a compact row's bottom-leading corner keytip badge (`HintPlacement::BottomLeadingCorner`).
pub fn bottom_corner_anchor(target: NodeRef, shortcut: impl Into<Shortcut>) {
    stage_shortcut(
        target,
        shortcut,
        HintPlacement::BottomLeadingCorner,
        Signal::stored_local(true),
    );
}

/// Computes the modifier bit contributed by pressing/releasing `key` itself so Wayland, winit,
/// and headless backends agree regardless of whether `ModifiersChanged` arrives before or after `Key`.
#[must_use]
fn modifier_bit_for_key(key: &Key) -> Modifiers {
    match key {
        Key::Named(NamedKey::Control) => Modifiers::CONTROL,
        Key::Named(NamedKey::Alt) => Modifiers::ALT,
        Key::Named(NamedKey::AltGraph) => Modifiers::CONTROL | Modifiers::ALT,
        Key::Named(NamedKey::Shift) => Modifiers::SHIFT,
        Key::Named(NamedKey::Meta | NamedKey::Super) => Modifiers::META,
        _ => Modifiers::NONE,
    }
}

#[must_use]
pub(super) fn held_after_key_down(key: &Key, modifiers: Modifiers) -> Option<HeldModifier> {
    if matches!(key, Key::Named(NamedKey::AltGraph)) {
        return None;
    }
    let effective = modifiers.held() | modifier_bit_for_key(key);
    HeldModifier::from_modifiers(effective)
}

#[must_use]
pub(super) fn held_after_key_up(key: &Key, modifiers: Modifiers) -> Option<HeldModifier> {
    let effective = modifiers.held() & !modifier_bit_for_key(key);
    HeldModifier::from_modifiers(effective)
}
