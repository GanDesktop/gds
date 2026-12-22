//! General-purpose element-anchored and virtual-rect-anchored popovers modeled after GPUI Kit `Popover`.

#[cfg(test)]
mod tests;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RenderEffect, RwSignal, Signal, StoredValue, on_cleanup_local};
use zgui::view::{FocusTrapOptions, current_host};
use zgui::vocab::Role;
use zgui::{component, include_css, view};
use zgui_ui::OverlayStyle;
use zgui_ui::overlay::{AnchoredSurfaceProps, OverlayState};
use zgui_ui_primitives::{Align, Binding, Placement, Side};

use crate::app::ui::register_transient_overlay;

const ZUI_OVERLAY_SHEET: &str = "zui-overlay";
const POPOVER_SHEET: &str = "gds-ui-popover";
const POPOVER_CSS: &str = include_css!("popover.css");

fn install_popover_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(ZUI_OVERLAY_SHEET, OverlayStyle::CSS);
        zgui::view::install_stylesheet(POPOVER_SHEET, POPOVER_CSS);
    }
}

/// Window-space CSS rectangle used as a virtual anchor for [`RectPopover`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopoverRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl PopoverRect {
    /// Creates an anchor rectangle in logical CSS pixels.
    #[must_use]
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Creates a `1x1` point anchor at `(x, y)` in logical CSS pixels.
    #[must_use]
    pub const fn point(x: f32, y: f32) -> Self {
        Self::new(x, y, 1.0, 1.0)
    }

    /// Returns clamped dimensions suitable for CSS layout (`>= 1px`).
    #[must_use]
    pub fn layout_size(self) -> (f32, f32) {
        (self.width.max(1.0), self.height.max(1.0))
    }
}

#[allow(clippy::too_many_arguments)]
#[component]
fn PopoverSurface(
    anchor: NodeRef,
    open: Binding<bool>,
    placement: Signal<Placement, LocalStorage>,
    offset: f32,
    focus_trap: bool,
    dismiss_on_outside_press: Signal<bool, LocalStorage>,
    dismiss_on_escape: Signal<bool, LocalStorage>,
    role: Role,
    label: Option<Signal<String, LocalStorage>>,
    class: Classes,
    children: ChildrenFn,
) -> impl IntoView {
    let overlay = OverlayState::new(open, false, None)
        .anchored_to(anchor)
        .provide();
    register_transient_overlay(overlay);

    let mut attrs = Attrs::new();
    if let Some(label_sig) = label {
        attrs = attrs.a11y_from(A11yBinding::unspecified().label(move || label_sig.get()));
    }
    let trap = focus_trap.then(FocusTrapOptions::default);

    view! {
        AnchoredSurface(
            state = overlay,
            placement = placement,
            offset = offset,
            role = role,
            trap = trap,
            dismiss_on_outside_press = dismiss_on_outside_press,
            dismiss_on_escape = dismiss_on_escape,
            class = "gds-popover-surface",
            class = class,
            {..attrs}
        ) {
            {children.view()}
        }
    }
}

/// Floating GDS popover surface anchored to an existing trigger `NodeRef`.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn AnchoredPopover(
    anchor: NodeRef,
    #[prop(into)] open: Binding<bool>,
    #[prop(into, default = Signal::stored_local(Placement::new(Side::Bottom, Align::Start)))]
    placement: Signal<Placement, LocalStorage>,
    #[prop(default = 6.0)] offset: f32,
    #[prop(default = true)] focus_trap: bool,
    #[prop(into, default = Signal::stored_local(true))] dismiss_on_outside_press: Signal<
        bool,
        LocalStorage,
    >,
    #[prop(into, default = Signal::stored_local(true))] dismiss_on_escape: Signal<
        bool,
        LocalStorage,
    >,
    #[prop(default = Role::Dialog)] role: Role,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] class: Classes,
    children: ChildrenFn,
) -> impl IntoView {
    install_popover_stylesheet();
    view! {
        PopoverSurface(
            anchor = anchor,
            open = open,
            placement = placement,
            offset = offset,
            focus_trap = focus_trap,
            dismiss_on_outside_press = dismiss_on_outside_press,
            dismiss_on_escape = dismiss_on_escape,
            role = role,
            label = label,
            class = class,
        ) {
            {children.view()}
        }
    }
}

/// Floating GDS popover anchored to a virtual window-space CSS [`PopoverRect`] or point.
///
/// Pass `Some(rect)` to open the popover beside `rect` and `None` to close it. Retains the last
/// open anchor rectangle while the exit animation runs so leaving surfaces never jump to `(0, 0)`.
/// Incrementing `generation` while open replaces the active popover surface cleanly.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn RectPopover(
    #[prop(into)] anchor: Binding<Option<PopoverRect>>,
    #[prop(into, default = Signal::stored_local(Placement::new(Side::Right, Align::Start)))]
    placement: Signal<Placement, LocalStorage>,
    #[prop(default = 8.0)] offset: f32,
    #[prop(into, default = Signal::stored_local(0_u64))] generation: Signal<u64, LocalStorage>,
    #[prop(default = false)] focus_trap: bool,
    #[prop(into, default = Signal::stored_local(true))] dismiss_on_outside_press: Signal<
        bool,
        LocalStorage,
    >,
    #[prop(into, default = Signal::stored_local(true))] dismiss_on_escape: Signal<
        bool,
        LocalStorage,
    >,
    #[prop(default = Role::Dialog)] role: Role,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] class: Classes,
    children: ChildrenFn,
) -> impl IntoView {
    install_popover_stylesheet();
    let anchor_node = NodeRef::new();
    let retained_rect = RwSignal::new_local(anchor.get_untracked().flatten());
    let sync_rect = RenderEffect::new(move |_| {
        if let Some(next) = anchor.get().flatten()
            && retained_rect.get_untracked() != Some(next)
        {
            retained_rect.set(Some(next));
        }
    });
    on_cleanup_local(move || drop(sync_rect));

    let open = Binding::controlled(
        Signal::derive_local(move || anchor.get().flatten().is_some()),
        move |next: bool| {
            if !next {
                anchor.write(None);
            }
        },
    );

    let class = StoredValue::new_local(class);
    let children = StoredValue::new_local(children);

    view! {
        box(class = "gds-rect-popover-host") {
            box(
                node_ref = anchor_node,
                class = "gds-rect-popover-anchor",
                style:left = move || retained_rect.get().map(|r| format!("{:.1}px", r.x)),
                style:top = move || retained_rect.get().map(|r| format!("{:.1}px", r.y)),
                style:width = move || retained_rect.get().map(|r| format!("{:.1}px", r.layout_size().0)),
                style:height = move || retained_rect.get().map(|r| format!("{:.1}px", r.layout_size().1)),
                a11y:hidden = true,
            )
            for _gen in move || [generation.get()], key = |g: &u64| *g {
                PopoverSurface(
                    anchor = anchor_node,
                    open = open,
                    placement = placement,
                    offset = offset,
                    focus_trap = focus_trap,
                    dismiss_on_outside_press = dismiss_on_outside_press,
                    dismiss_on_escape = dismiss_on_escape,
                    role = role,
                    label = label,
                    class = class.get_value(),
                ) {
                    {children.with_value(|c| c.view())}
                }
            }
        }
    }
}
