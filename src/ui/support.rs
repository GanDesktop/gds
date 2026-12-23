//! Shared UI helpers for CSS bounds scaling, window-root listeners, and guarded i18n.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use zgui::geom::{Css, CssPx, Device, DevicePx, Point, Rect, Size};
use zgui::prelude::*;
use zgui::reactive::{
    LocalStorage, Owner, RenderEffect, RwSignal, Signal, StoredValue, on_cleanup_local,
};
use zgui::view::ListenerGuard;

use crate::app::Gds;

/// Normalizes a device-to-CSS scale factor, falling back to `1.0` when non-finite or non-positive.
#[must_use]
pub fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

/// Returns `node`'s finite positive device-to-CSS scale factor, falling back to `1.0`.
#[must_use]
pub fn node_scale(node: &NodeRef) -> f32 {
    sanitize_scale(node.scale())
}

/// Converts a device-pixel rectangle into CSS pixels using `scale` (falling back to `1.0`).
#[must_use]
pub fn device_rect_to_css(bounds: Rect<DevicePx, Device>, scale: f32) -> Rect<CssPx, Css> {
    let scale = sanitize_scale(scale);
    Rect::new(
        Point::new(
            CssPx(bounds.origin.x.0 / scale),
            CssPx(bounds.origin.y.0 / scale),
        ),
        Size::new(
            CssPx(bounds.size.width.0 / scale),
            CssPx(bounds.size.height.0 / scale),
        ),
    )
}

/// Returns `node`'s window-space border box converted from device pixels into CSS pixels.
#[must_use]
pub fn node_css_bounds(node: &NodeRef) -> Option<Rect<CssPx, Css>> {
    let bounds = node.window_bounds()?;
    Some(device_rect_to_css(bounds, node_scale(node)))
}

fn attach_listeners_resolved(
    node: NodeRef,
    resolve: impl Fn(NodeRef) -> Option<NodeRef> + 'static,
    attach: impl Fn(NodeRef) -> Vec<ListenerGuard> + 'static,
) -> Rc<dyn Fn()> {
    let guards: Rc<RefCell<Vec<ListenerGuard>>> = Rc::new(RefCell::new(Vec::new()));
    let ensure: Rc<dyn Fn()> = Rc::new({
        let guards = Rc::clone(&guards);
        move || {
            if !guards.borrow().is_empty() || node.get_untracked().is_none() {
                return;
            }
            let Some(target) = resolve(node) else {
                return;
            };
            let installed = attach(target);
            if !installed.is_empty() {
                *guards.borrow_mut() = installed;
            }
        }
    });

    let ensure_for_fx = Rc::clone(&ensure);
    let fx = RenderEffect::new(move |_| {
        if node.get().is_none() {
            return;
        }
        ensure_for_fx();
    });
    on_cleanup_local(move || {
        drop(fx);
        guards.borrow_mut().clear();
    });

    ensure
}

/// Attaches listeners to `node`'s enclosing window root once `node` mounts, cleaning them up
/// automatically when the current reactive owner unmounts.
///
/// Returns an `ensure` callback for callers that may need to attach synchronously before the
/// initial `RenderEffect` pass runs (for example, on an immediate pointer press).
pub fn attach_window_root_listeners(
    node: NodeRef,
    attach: impl Fn(NodeRef) -> Vec<ListenerGuard> + 'static,
) -> Rc<dyn Fn()> {
    attach_listeners_resolved(node, |mounted| mounted.window_root(), attach)
}

/// Attaches listeners directly to `node` once `node` mounts, cleaning them up when the current
/// reactive owner unmounts.
pub fn attach_node_listeners(
    node: NodeRef,
    attach: impl Fn(NodeRef) -> Vec<ListenerGuard> + 'static,
) {
    let _ = attach_listeners_resolved(node, Some, attach);
}

/// Attaches listeners to `node`'s enclosing window root once into a window-scoped `guards` store,
/// dropping only the mount observer when the current reactive owner unmounts.
pub fn attach_window_root_listeners_into(
    node: NodeRef,
    guards: StoredValue<Vec<ListenerGuard>, LocalStorage>,
    attach: impl Fn(NodeRef) -> Vec<ListenerGuard> + 'static,
) {
    let fx = RenderEffect::new(move |_| {
        if guards
            .try_with_value(|list| !list.is_empty())
            .unwrap_or(true)
            || node.get().is_none()
        {
            return;
        }
        let Some(root) = node.window_root() else {
            return;
        };
        let installed = attach(root);
        if !installed.is_empty() {
            guards.try_update_value(|list| {
                if list.is_empty() {
                    *list = installed;
                }
            });
        }
    });
    on_cleanup_local(move || drop(fx));
}

/// Installs a cleaned-up `RenderEffect` that runs `on_mount` once whenever `node` transitions
/// from unmounted to mounted.
pub fn install_mount_focus(node: NodeRef, on_mount: impl Fn(NodeRef) + 'static) {
    let effect = RenderEffect::new(move |mounted_before: Option<bool>| {
        let mounted = node.get().is_some();
        if mounted && mounted_before != Some(true) {
            on_mount(node);
        }
        mounted
    });
    on_cleanup_local(move || drop(effect));
}

/// Local-storage memo for `!Send` / `Rc`-capturing reactive computations that only notifies
/// downstream subscribers when the computed value changes (`PartialEq`).
#[must_use]
pub fn local_memo<T: PartialEq + Clone + 'static>(
    compute: impl Fn() -> T + 'static,
) -> Signal<T, LocalStorage> {
    let owner = Owner::current();
    let owner_fx = owner.clone();
    let compute = Rc::new(compute);
    let compute_fx = Rc::clone(&compute);
    let slot: Rc<OnceCell<RwSignal<T, LocalStorage>>> = Rc::new(OnceCell::new());
    let slot_fx = Rc::clone(&slot);
    let fx = RenderEffect::new(move |_| {
        let next = compute_fx();
        if let Some(signal) = slot_fx.get() {
            if signal.with_untracked(|current| *current != next) {
                signal.set(next);
            }
        } else {
            let signal = match &owner_fx {
                Some(parent) => parent.with(|| RwSignal::new_local(next)),
                None => RwSignal::new_local(next),
            };
            let _ = slot_fx.set(signal);
        }
    });
    on_cleanup_local(move || drop(fx));
    let signal = *slot.get_or_init(|| match &owner {
        Some(parent) => parent.with(|| RwSignal::new_local(compute())),
        None => RwSignal::new_local(compute()),
    });
    Signal::from(signal.read_only())
}

/// Looks up localized text for `key` reactively under the current [`Gds`] app, falling back to
/// `fallback` when rendered outside a [`Gds`] root.
#[must_use]
pub(crate) fn i18n_text_or(key: &str, fallback: &str) -> String {
    Gds::try_current().map_or_else(|| fallback.to_owned(), |gds| gds.i18n().text(key))
}

/// Reactive signal resolving localized text for `key` under the current [`Gds`] app, falling back
/// to `fallback` when rendered outside a [`Gds`] root.
#[must_use]
pub(crate) fn i18n_signal_or(
    key: &'static str,
    fallback: &'static str,
) -> Signal<String, LocalStorage> {
    Signal::derive_local(move || i18n_text_or(key, fallback))
}

/// Defines a thin structural layout wrapper `#[component]` that installs its stylesheet and
/// forwards `class`, `attrs`, and `children` to a single `zgui` primitive element.
macro_rules! slot_component {
    (
        $(#[$meta:meta])*
        $name:ident, $tag:ident, $class:literal, $install:path
    ) => {
        $(#[$meta])*
        #[zgui::component]
        pub fn $name(
            #[prop(into, optional)] class: zgui::prelude::Classes,
            #[prop(attrs)] attrs: zgui::prelude::Attrs,
            children: zgui::prelude::Children,
        ) -> impl zgui::prelude::IntoView {
            $install();
            zgui::view! {
                $tag(class = $class, class = class, {..attrs}) {
                    {children.into_view_once()}
                }
            }
        }
    };
}
pub(crate) use slot_component;
