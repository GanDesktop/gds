//! Keyboard focus regions and shared `1px` inset focus-contour helpers (`focus.md`).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RenderEffect, RwSignal, Signal, on_cleanup_local};
use zgui::view::{AttrName, ListenerGuard, current_host, events};
use zgui::vocab::{FocusCause, Role};
use zgui::{component, css, view};

use super::actions::Command;
use super::keytips;
use super::shortcut::Shortcut;

struct WindowModality {
    root_id: NodeId,
    is_keyboard: Cell<bool>,
    next_sub_id: Cell<u64>,
    subscribers: RefCell<Vec<(u64, RwSignal<bool, LocalStorage>)>>,
    guards: RefCell<Vec<ListenerGuard>>,
}

impl WindowModality {
    fn set_keyboard(&self, next: bool) {
        if self.is_keyboard.replace(next) == next {
            return;
        }
        let signals: Vec<_> = self
            .subscribers
            .borrow()
            .iter()
            .map(|&(_, sig)| sig)
            .collect();
        for sig in signals {
            let _ = sig.try_set(next);
        }
    }

    fn subscribe(&self, signal: RwSignal<bool, LocalStorage>) -> u64 {
        let id = self.next_sub_id.get().wrapping_add(1);
        self.next_sub_id.set(id);
        let _ = signal.try_set(self.is_keyboard.get());
        self.subscribers.borrow_mut().push((id, signal));
        id
    }

    fn unsubscribe(&self, sub_id: u64) {
        self.subscribers
            .borrow_mut()
            .retain(|&(id, _)| id != sub_id);
    }
}

impl Drop for WindowModality {
    fn drop(&mut self) {
        self.guards.borrow_mut().clear();
        WINDOW_MODALITIES.with(|map| {
            map.borrow_mut().remove(&self.root_id);
        });
    }
}

thread_local! {
    static REGION_FOCUS_VISIBLE: RefCell<HashMap<NodeId, RwSignal<bool, LocalStorage>>> =
        RefCell::new(HashMap::new());
    static WINDOW_MODALITIES: RefCell<HashMap<NodeId, Weak<WindowModality>>> =
        RefCell::new(HashMap::new());
}

const SHEET: &str = css!(
    r#"
    .gds-region-surface,
    .gds-region-surface:focus,
    .gds-region-surface:focus-visible {
        outline: 1px solid transparent;
        outline-offset: -1px;
    }

    .gds-region-surface[data-focus-visible="true"],
    .gds-region-surface[data-focus-visible="true"]:focus,
    .gds-region-surface[data-focus-visible="true"]:focus-visible {
        outline: 1px solid var(--gds-primary);
        outline-offset: -1px;
    }

    .gds-focus-ring {
        position: absolute;
        inset: 0;
        border: 1px solid var(--gds-primary);
        border-radius: 4px;
        pointer-events: none;
    }
    "#
);

fn acquire_window_modality(root: NodeRef, root_id: NodeId) -> Rc<WindowModality> {
    if let Some(existing) =
        WINDOW_MODALITIES.with(|map| map.borrow().get(&root_id).and_then(Weak::upgrade))
    {
        return existing;
    }

    let modality = Rc::new(WindowModality {
        root_id,
        is_keyboard: Cell::new(false),
        next_sub_id: Cell::new(0),
        subscribers: RefCell::new(Vec::new()),
        guards: RefCell::new(Vec::new()),
    });

    let mut installed = Vec::new();
    let weak_key = Rc::downgrade(&modality);
    if let Some(g) = root.listen(events::KEY_DOWN, ListenerOptions::CAPTURE, move |_| {
        if let Some(m) = weak_key.upgrade() {
            m.set_keyboard(true);
        }
    }) {
        installed.push(g);
    }
    let weak_ptr = Rc::downgrade(&modality);
    if let Some(g) = root.listen(events::POINTER_DOWN, ListenerOptions::CAPTURE, move |_| {
        if let Some(m) = weak_ptr.upgrade() {
            m.set_keyboard(false);
        }
    }) {
        installed.push(g);
    }
    *modality.guards.borrow_mut() = installed;

    WINDOW_MODALITIES.with(|map| {
        map.borrow_mut().insert(root_id, Rc::downgrade(&modality));
    });

    modality
}

fn ensure_modality_tracker(node_ref: NodeRef) -> Signal<bool, LocalStorage> {
    let keyboard = RwSignal::new_local(false);
    let subscription: Rc<RefCell<Option<(Rc<WindowModality>, u64)>>> = Rc::new(RefCell::new(None));
    let sub_watch = Rc::clone(&subscription);
    let effect = RenderEffect::new(move |_| {
        if node_ref.get().is_none() || sub_watch.borrow().is_some() {
            return;
        }
        let Some(root) = node_ref.window_root() else {
            return;
        };
        let Some(root_id) = root.get_untracked() else {
            return;
        };
        let modality = acquire_window_modality(root, root_id);
        let sub_id = modality.subscribe(keyboard);
        *sub_watch.borrow_mut() = Some((modality, sub_id));
    });

    on_cleanup_local(move || {
        drop(effect);
        if let Some((modality, sub_id)) = subscription.borrow_mut().take() {
            modality.unsubscribe(sub_id);
        }
    });

    keyboard.into()
}

#[derive(Clone, Copy)]
struct RegionFocusState {
    focused: RwSignal<bool, LocalStorage>,
    focus_visible: RwSignal<bool, LocalStorage>,
    keyboard_modality: Signal<bool, LocalStorage>,
}

fn attach_region_tracking(node_ref: NodeRef) -> RegionFocusState {
    let focused = RwSignal::new_local(false);
    let focus_visible = RwSignal::new_local(false);
    let keyboard_modality = ensure_modality_tracker(node_ref);

    let registered_id: Rc<RefCell<Option<NodeId>>> = Rc::new(RefCell::new(None));
    let reg_watch = Rc::clone(&registered_id);
    let reg_fx = RenderEffect::new(move |_| {
        let next_id = node_ref.get();
        let prev_id = *reg_watch.borrow();
        if prev_id != next_id {
            REGION_FOCUS_VISIBLE.with(|map| {
                let mut map = map.borrow_mut();
                if let Some(old) = prev_id {
                    map.remove(&old);
                }
                if let Some(id) = next_id {
                    map.insert(id, focus_visible);
                }
            });
            *reg_watch.borrow_mut() = next_id;
        }
    });
    let reg_cleanup = Rc::clone(&registered_id);
    on_cleanup_local(move || {
        drop(reg_fx);
        if let Some(old) = reg_cleanup.borrow_mut().take() {
            REGION_FOCUS_VISIBLE.with(|map| {
                map.borrow_mut().remove(&old);
            });
        }
    });

    if let Some(host) = current_host() {
        let host_focus = host.focused();
        let effect = RenderEffect::new(move |_| {
            let active = host_focus.get();
            let is_keyboard = keyboard_modality.get();
            let self_id = node_ref.get();

            let inside = active.is_some_and(|id| self_id == Some(id) || node_ref.contains(id));
            if focused.get_untracked() != inside {
                focused.set(inside);
            }

            let direct = self_id.is_some() && active == self_id;
            let show = direct && is_keyboard;
            if !show && focus_visible.get_untracked() {
                focus_visible.set(false);
            }
        });
        on_cleanup_local(move || drop(effect));
    }

    RegionFocusState {
        focused,
        focus_visible,
        keyboard_modality,
    }
}

/// Returns a reactive signal tracking whether the window containing `node_ref` is currently in
/// keyboard modality (`true` after `KEY_DOWN`, `false` after `POINTER_DOWN`).
#[must_use]
pub fn use_keyboard_modality(node_ref: NodeRef) -> Signal<bool, LocalStorage> {
    ensure_modality_tracker(node_ref)
}

/// Returns `true` when `node_ref` itself (never a descendant!) owns keyboard focus.
#[must_use]
pub fn is_focus_visible(node_ref: NodeRef) -> bool {
    let Some(self_id) = node_ref.get() else {
        return false;
    };
    if let Some(tracked) = zgui::reactive::is_ui_thread()
        .then(|| REGION_FOCUS_VISIBLE.with(|map| map.borrow().get(&self_id).copied()))
        .flatten()
    {
        return tracked.try_get().unwrap_or(false);
    }
    let Some(host) = current_host() else {
        return false;
    };
    let active = host.focused().get();
    let modality = zgui::reactive::is_ui_thread()
        .then(|| {
            node_ref
                .window_root()
                .and_then(|root| root.get_untracked())
                .and_then(|root_id| {
                    WINDOW_MODALITIES.with(|map| map.borrow().get(&root_id).and_then(Weak::upgrade))
                })
                .map(|wm| wm.is_keyboard.get())
        })
        .flatten()
        .unwrap_or(true);
    active == Some(self_id) && modality
}

/// Marks a region container with GDS `1px` inset keyboard focus contour (`data-focus-visible` ONLY
/// when `node_ref` itself owns keyboard focus, never when a child control bubbles `FOCUS_IN`) and
/// optional keytip staging.
#[must_use]
pub fn surface_with_shortcut(node_ref: NodeRef, shortcut: Option<Shortcut>) -> Attrs {
    if current_host().is_some() {
        crate::ui::styles::install_ui_stylesheets();
        zgui::view::install_stylesheet("gds-ui-region", SHEET);
    }

    if let Some(shortcut) = shortcut {
        keytips::anchor(node_ref, shortcut);
    }

    let state = attach_region_tracking(node_ref);
    let host_opt = current_host();

    Attrs::new()
        .class_toggle(zgui::view::ClassName::new("gds-region-surface"), true)
        .attribute(AttrName::new("data-region-focused"), move || {
            state.focused.get().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-focus-visible"), move || {
            state.focus_visible.get().then(|| "true".to_owned())
        })
        .listener(events::FOCUS_IN, ListenerOptions::DEFAULT, move |cx| {
            state.focused.set(true);
            let direct = cx.target == cx.current;
            let show = direct
                && cx.cause != FocusCause::Pointer
                && cx.cause.shows_ring()
                && state.keyboard_modality.get_untracked();
            state.focus_visible.set(show);
        })
        .listener(events::FOCUS_OUT, ListenerOptions::DEFAULT, move |cx| {
            if cx.related.is_none() {
                state.focused.set(false);
                state.focus_visible.set(false);
            } else if let Some(ref host) = host_opt {
                let active = host.focused().get_untracked();
                let self_id = node_ref.get_untracked();
                let inside = active.is_some_and(|id| self_id == Some(id) || node_ref.contains(id));
                if !inside {
                    state.focused.set(false);
                }
                if !(self_id.is_some() && active == self_id) {
                    state.focus_visible.set(false);
                }
            } else {
                state.focus_visible.set(false);
            }
        })
}

/// Marks a region container with GDS direct-focus contour and `data-region-focused` tracking.
#[must_use]
pub fn surface(node_ref: NodeRef) -> Attrs {
    surface_with_shortcut(node_ref, None)
}

/// Inset `1px` `--gds-primary` focus overlay shared by keyboard cursor rows and notification cards.
#[component]
pub fn FocusRing(#[prop(into, optional)] class: Classes) -> impl IntoView {
    if current_host().is_some() {
        zgui::view::install_stylesheet("gds-ui-region", SHEET);
    }
    view! {
        box(class = "gds-focus-ring", class = class, a11y:hidden = true)
    }
}

/// Focusable landmark region applying `.gds-region-surface` styling, direct-focus `1px` contour,
/// and optional `Alt` shortcut keytip staging.
#[component]
pub fn Region(
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(optional)] shortcut: Option<Shortcut>,
    #[prop(optional)] command: Option<Command>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    let node_ref = node_ref.unwrap_or_default();
    let effective_shortcut = shortcut.or_else(|| command.map(Shortcut::command));
    let region_attrs = surface_with_shortcut(node_ref, effective_shortcut).merged(attrs);

    view! {
        box(
            node_ref = node_ref,
            class = class,
            tabindex = Focus::Sequential,
            a11y:role = Role::Group,
            {..region_attrs}
        ) {
            {children.into_view_once()}
        }
    }
}

#[cfg(test)]
mod tests;
