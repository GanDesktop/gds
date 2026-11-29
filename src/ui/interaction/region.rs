//! Keyboard focus regions and shared `1px` inset focus-contour helpers (`focus.md`).

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RenderEffect, RwSignal, Signal, on_cleanup_local};
use zgui::view::{AttrName, ListenerGuard, current_host, events};
use zgui::vocab::{FocusCause, Role};
use zgui::{component, css, view};

use super::actions::Command;
use super::keytips;
use super::shortcut::Shortcut;

#[derive(Clone, Copy, Default)]
struct WindowFocus {
    keyboard: RwSignal<bool, LocalStorage>,
    listeners: StoredValue<Vec<ListenerGuard>, LocalStorage>,
    contours: StoredValue<HashMap<NodeId, RwSignal<bool, LocalStorage>>, LocalStorage>,
}

impl WindowFocus {
    fn current() -> Option<Self> {
        crate::app::ui::host::state()
    }

    fn track_modality(self, node: NodeRef) -> Signal<bool, LocalStorage> {
        let effect = RenderEffect::new(move |_| {
            if self.listeners.with_value(|guards| !guards.is_empty()) || node.get().is_none() {
                return;
            }
            let Some(root) = node.window_root() else {
                return;
            };
            let keyboard = self.keyboard;
            let key = root.listen(events::KEY_DOWN, ListenerOptions::CAPTURE, move |_| {
                if !keyboard.get_untracked() {
                    keyboard.set(true);
                }
            });
            let pointer = root.listen(events::POINTER_DOWN, ListenerOptions::CAPTURE, move |_| {
                if keyboard.get_untracked() {
                    keyboard.set(false);
                }
            });
            self.listeners.update_value(|guards| {
                guards.extend(key);
                guards.extend(pointer);
            });
        });
        on_cleanup_local(move || drop(effect));
        self.keyboard.into()
    }

    fn unregister(self, id: NodeId, contour: RwSignal<bool, LocalStorage>) {
        self.contours.try_update_value(|entries| {
            if entries.get(&id) == Some(&contour) {
                entries.remove(&id);
            }
        });
    }

    fn visible(self, node: NodeRef, focused: Signal<Option<NodeId>, LocalStorage>) -> bool {
        let Some(id) = node.get() else { return false };
        if let Some(contour) = self
            .contours
            .try_with_value(|entries| entries.get(&id).copied())
            .flatten()
        {
            return contour.try_get().unwrap_or(false);
        }
        focused.try_get().flatten() == Some(id)
            && (self.listeners.try_with_value(Vec::is_empty).unwrap_or(true)
                || self.keyboard.try_get().unwrap_or(false))
    }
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

#[derive(Clone, Copy)]
struct RegionFocusState {
    focused: RwSignal<bool, LocalStorage>,
    focus_visible: RwSignal<bool, LocalStorage>,
    keyboard_modality: Signal<bool, LocalStorage>,
}

fn attach_region_tracking(node_ref: NodeRef) -> RegionFocusState {
    let focused = RwSignal::new_local(false);
    let focus_visible = RwSignal::new_local(false);
    let window = WindowFocus::current().expect("mount focus regions under a window owner");
    let keyboard_modality = window.track_modality(node_ref);

    let registered = Rc::new(Cell::new(None));
    let registration = Rc::clone(&registered);
    let effect = RenderEffect::new(move |_| {
        let next = node_ref.get();
        let previous = registration.replace(next);
        if previous != next {
            if let Some(old) = previous {
                window.unregister(old, focus_visible);
            }
            if let Some(id) = next {
                window.contours.update_value(|entries| {
                    entries.insert(id, focus_visible);
                });
            }
        }
    });
    on_cleanup_local(move || {
        drop(effect);
        if let Some(id) = registered.take() {
            window.unregister(id, focus_visible);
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
    WindowFocus::current()
        .expect("track keyboard focus under a window owner")
        .track_modality(node_ref)
}

/// Read direct keyboard focus in the current window.
#[must_use]
pub fn is_focus_visible(node_ref: NodeRef) -> bool {
    let (Some(host), Some(window)) = (current_host(), WindowFocus::current()) else {
        return false;
    };
    window.visible(node_ref, host.focused())
}

/// Observe a region from another scope while retaining its window's focus semantics.
#[must_use]
pub fn use_focus_visible(node_ref: NodeRef) -> Signal<bool, LocalStorage> {
    let (Some(host), Some(window)) = (current_host(), WindowFocus::current()) else {
        return Signal::stored_local(false);
    };
    let focused = host.focused();
    Signal::derive_local(move || window.visible(node_ref, focused))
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
