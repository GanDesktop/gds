//! Shared [`ColorSwatchGroup`] and popover [`ColorPicker`] modeled after GPUI Kit `ColorPicker`.

mod model;
#[cfg(test)]
mod tests;
mod wheel;

pub use model::{ColorSwatchOption, DEFAULT_SWATCHES, Hsv, RgbColor};

use zgui::elements::kurbo::Vec2;
use zgui::geom::{Css, CssPx, Point};
use zgui::prelude::*;
use zgui::reactive::{
    LocalStorage, RenderEffect, RwSignal, Signal, UnsyncCallback, on_cleanup_local,
};
use zgui::view::{AttrName, current_host, events};
use zgui::vocab::{Key, NamedKey, PointerButton, Role};
use zgui::{component, include_css, view};
use zgui_ui_primitives::{Align, Binding, Controllable, Placement, Side};

use crate::ui::field::InputFieldProps;
use crate::ui::icon::{IconName, IconProps};
use crate::ui::popover::AnchoredPopoverProps;
use crate::ui::support::i18n_text_or;

use model::WheelPart;

#[derive(Clone)]
struct DragSession {
    part: WheelPart,
    original_hsv: Hsv,
    original_field: String,
}

const COLOR_PICKER_SHEET: &str = "gds-ui-color-picker";
const COLOR_PICKER_CSS: &str = include_css!("color_picker.css");
const WHEEL_RADIUS_RATIO: f32 = 0.47;
const HUE_KEY_STEP: f64 = 1.0 / 360.0;
const SV_KEY_STEP: f64 = 0.02;

fn install_color_picker_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(COLOR_PICKER_SHEET, COLOR_PICKER_CSS);
    }
}

fn local_wheel_point(node: NodeRef, at: Point<CssPx, Css>) -> Option<Vec2> {
    let bounds = node.window_bounds()?;
    let radius = WHEEL_RADIUS_RATIO * bounds.size.width.0.min(bounds.size.height.0);
    if radius <= 0.0 {
        return None;
    }
    let scale = node.scale().max(0.01);
    let cx = bounds.origin.x.0 + bounds.size.width.0 * 0.5;
    let cy = bounds.origin.y.0 + bounds.size.height.0 * 0.5;
    Some(Vec2::new(
        f64::from((at.x.0 * scale - cx) / radius),
        f64::from((at.y.0 * scale - cy) / radius),
    ))
}

/// Returns the default curated swatch list.
#[must_use]
pub fn default_swatches() -> Vec<ColorSwatchOption> {
    DEFAULT_SWATCHES
        .iter()
        .map(|&(name, color)| ColorSwatchOption::new(color, name))
        .collect()
}

#[component]
fn ColorWheelEditor(
    value: Signal<RgbColor, LocalStorage>,
    swatches: Signal<Vec<ColorSwatchOption>, LocalStorage>,
    on_pick: UnsyncCallback<RgbColor>,
    #[prop(into, default = Signal::stored_local(false))] mixed: Signal<bool, LocalStorage>,
    #[prop(default = false)] commit_on_release: bool,
) -> impl IntoView {
    let initial_mixed = mixed.get_untracked();
    let initial_rgb = value.get_untracked();
    let hsv = RwSignal::new_local(Hsv::from_rgb(initial_rgb, 0.0));
    let dragging = RwSignal::new_local(None::<DragSession>);
    let hex_text = RwSignal::new_local(if initial_mixed {
        String::new()
    } else {
        initial_rgb.to_hex()
    });
    let wheel_ref = NodeRef::new();

    let (wheel_view, wheel_handle) =
        zgui::custom::custom(wheel::HsvWheel::new(hsv.get_untracked()));

    let sync_external = RenderEffect::new(move |_| {
        let is_mixed = mixed.get();
        let rgb = value.get();
        if is_mixed {
            if !hex_text.with_untracked(String::is_empty) {
                hex_text.set(String::new());
            }
            return;
        }
        let next_hsv = Hsv::from_rgb(rgb, hsv.get_untracked().hue);
        if hsv.get_untracked().rgb() != rgb {
            hsv.set(next_hsv);
        }
        // Keep user input untouched when it already parses to `rgb` so editing
        // preserves cursor position and lowercase hex casing.
        if RgbColor::parse_hex(&hex_text.get_untracked()) != Some(rgb) {
            hex_text.set(rgb.to_hex());
        }
    });
    let sync_paint = RenderEffect::new(move |_| {
        let current = hsv.get();
        wheel_handle.update(|w| w.hsv = current);
        wheel_handle.repaint();
    });
    on_cleanup_local(move || {
        drop(sync_external);
        drop(sync_paint);
    });

    let preview_hsv = move |next: Hsv| {
        hsv.set(next);
        let rgb = next.rgb();
        hex_text.set(rgb.to_hex());
        rgb
    };
    let apply_hsv = move |next: Hsv| {
        let rgb = preview_hsv(next);
        on_pick.run(rgb);
    };
    let active_part = move || dragging.with_untracked(|s| s.as_ref().map(|d| d.part));

    let invalid = Signal::derive_local(move || {
        let raw = hex_text.get();
        !raw.trim().is_empty() && RgbColor::parse_hex(&raw).is_none()
    });

    let hex_bind = Binding::controlled(
        Signal::derive_local(move || hex_text.get()),
        move |raw: String| {
            hex_text.set(raw.clone());
            if let Some(parsed) = RgbColor::parse_hex(&raw) {
                hsv.set(Hsv::from_rgb(parsed, hsv.get_untracked().hue));
                on_pick.run(parsed);
            }
        },
    );

    view! {
        column(class = "gds-color-picker-popover") {
            row(class = "gds-color-picker__wheel-wrap") {
                control(
                    node_ref = wheel_ref,
                    class = "gds-color-picker__wheel",
                    tabindex = Focus::Sequential,
                    a11y:role = Role::Slider,
                    a11y:label = move || i18n_text_or("color-wheel", "Color wheel"),
                    on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                        if !ev.primary || ev.button != Some(PointerButton::Primary) {
                            return;
                        }
                        if let Some(pt) = local_wheel_point(wheel_ref, ev.position)
                            && let Some(part) = hsv.get_untracked().hit(pt)
                        {
                            wheel_ref.focus();
                            ev.prevent_default();
                            ev.capture_pointer();
                            dragging.set(Some(DragSession {
                                part,
                                original_hsv: hsv.get_untracked(),
                                original_field: hex_text.get_untracked(),
                            }));
                            let next = hsv.get_untracked().pick(part, pt);
                            if commit_on_release {
                                preview_hsv(next);
                            } else {
                                apply_hsv(next);
                            }
                        }
                    },
                    on:pointer_move = move |ev: &mut EventCx<'_, events::PointerMove>| {
                        if !ev.primary {
                            return;
                        }
                        let Some(part) = active_part() else {
                            return;
                        };
                        if let Some(pt) = local_wheel_point(wheel_ref, ev.position) {
                            let next = hsv.get_untracked().pick(part, pt);
                            if commit_on_release {
                                preview_hsv(next);
                            } else {
                                apply_hsv(next);
                            }
                        }
                    },
                    on:pointer_up = move |ev: &mut EventCx<'_, events::PointerUp>| {
                        if !ev.primary || ev.button != Some(PointerButton::Primary) {
                            return;
                        }
                        let Some(part) = active_part() else {
                            return;
                        };
                        if let Some(pt) = local_wheel_point(wheel_ref, ev.position) {
                            preview_hsv(hsv.get_untracked().pick(part, pt));
                        }
                        dragging.set(None);
                        ev.release_pointer();
                        if commit_on_release {
                            on_pick.run(hsv.get_untracked().rgb());
                        }
                    },
                    on:pointer_cancel = move |_: &mut EventCx<'_, events::PointerCancel>| {
                        if let Some(session) = dragging.try_update(Option::take).flatten() {
                            hsv.set(session.original_hsv);
                            hex_text.set(session.original_field);
                            if !commit_on_release {
                                on_pick.run(session.original_hsv.rgb());
                            }
                        }
                    },
                    on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                        let mut cur = hsv.get_untracked();
                        let step_mul = if ev.modifiers.shift() { 5.0 } else { 1.0 };
                        match ev.key {
                            Key::Named(NamedKey::ArrowLeft) => {
                                cur.saturation = (cur.saturation - SV_KEY_STEP * step_mul).clamp(0.0, 1.0);
                            }
                            Key::Named(NamedKey::ArrowRight) => {
                                cur.saturation = (cur.saturation + SV_KEY_STEP * step_mul).clamp(0.0, 1.0);
                            }
                            Key::Named(NamedKey::ArrowUp) => {
                                cur.value = (cur.value + SV_KEY_STEP * step_mul).clamp(0.0, 1.0);
                            }
                            Key::Named(NamedKey::ArrowDown) => {
                                cur.value = (cur.value - SV_KEY_STEP * step_mul).clamp(0.0, 1.0);
                            }
                            Key::Named(NamedKey::PageUp) => {
                                cur.hue = (cur.hue + HUE_KEY_STEP * 10.0).rem_euclid(1.0);
                            }
                            Key::Named(NamedKey::PageDown) => {
                                cur.hue = (cur.hue - HUE_KEY_STEP * 10.0).rem_euclid(1.0);
                            }
                            _ => return,
                        }
                        ev.prevent_default();
                        ev.stop_propagation();
                        apply_hsv(cur);
                    },
                ) {
                    {wheel_view.class("gds-color-picker__wheel-paint")}
                }
            }
            row(class = "gds-color-picker__hex-row") {
                box(
                    class = "gds-color-picker__preview",
                    style:background-color = move || {
                        Some(
                            RgbColor::parse_hex(&hex_text.get())
                                .map_or_else(|| "transparent".to_owned(), RgbColor::to_hex),
                        )
                    },
                    a11y:hidden = true,
                ) {}
                InputField(
                    class = "gds-color-picker__hex-input",
                    value = hex_bind,
                    compact = true,
                    invalid = invalid,
                    placeholder = Signal::stored_local("#3B82F6".to_owned()),
                    label = Signal::derive_local(|| i18n_text_or("color-hex", "Hex color")),
                )
            }
            {move || {
                let list = swatches.get();
                if list.is_empty() {
                    return AnyView::new(());
                }
                let active = value.get();
                let items: Vec<AnyView> = list
                    .into_iter()
                    .map(|opt| {
                        let selected = opt.color == active;
                        let hex = opt.color.to_hex();
                        let ink = opt.color.contrasting_ink_hex();
                        let pick_color = opt.color;
                        AnyView::new(view! {
                            control(
                                class = "gds-color-swatch",
                                tabindex = Focus::Sequential,
                                style:background-color = hex,
                                attr:data-selected = selected.then(|| "true".to_owned()),
                                a11y:role = Role::Button,
                                a11y:label = opt.label,
                                a11y:toggled_on = selected,
                                on:click = move |_| on_pick.run(pick_color),
                            ) {
                                {selected.then(|| AnyView::new(view! {
                                    Icon(
                                        name = IconName::Check,
                                        size = 12.0,
                                        class = "gds-color-swatch__check",
                                        style:color = ink,
                                    )
                                }))}
                            }
                        })
                    })
                    .collect();
                AnyView::new(view! { row(class = "gds-color-swatches") { {items} } })
            }}
        }
    }
}

/// Inline preset swatch strip with optional chromatic wheel popover trigger for custom colors.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn ColorSwatchGroup(
    #[prop(into, optional)] value: Binding<RgbColor>,
    #[prop(default = RgbColor::from_u32(0x3B82F6))] default_value: RgbColor,
    #[prop(optional)] on_change: Option<UnsyncCallback<RgbColor>>,
    #[prop(into, default = Signal::derive_local(default_swatches))] swatches: Signal<
        Vec<ColorSwatchOption>,
        LocalStorage,
    >,
    #[prop(default = false)] allow_custom: bool,
    #[prop(into, optional)] open: Binding<bool>,
    #[prop(into, default = Signal::stored_local(Placement::new(Side::Bottom, Align::Start)))]
    placement: Signal<Placement, LocalStorage>,
    #[prop(default = false)] compact: bool,
    #[prop(into, default = Signal::stored_local(false))] mixed: Signal<bool, LocalStorage>,
    #[prop(default = false)] commit_on_release: bool,
    #[prop(into, optional)] custom_label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] mixed_label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_color_picker_stylesheet();
    let chosen = Controllable::new(value, default_value, on_change);
    let custom_open = Controllable::new(open, false, None);
    let last_custom = RwSignal::new_local(None::<RgbColor>);
    let custom_anchor = NodeRef::new();

    let is_custom = Signal::derive_local(move || {
        if mixed.get() {
            return custom_open.get();
        }
        let cur = chosen.get();
        custom_open.get()
            || last_custom.get() == Some(cur)
            || !swatches.with(|list| list.iter().any(|opt| opt.color == cur))
    });

    let custom_trigger = allow_custom.then(|| {
        let initial_custom = (!mixed.get_untracked() && is_custom.get_untracked())
            .then(|| chosen.get_untracked());
        let (orb_view, orb_handle) = zgui::custom::custom(wheel::SwatchWheel::new(initial_custom));
        let sync_orb = RenderEffect::new(move |_| {
            let custom_rgb = (!mixed.get() && is_custom.get()).then(|| chosen.get());
            orb_handle.update(|w| w.custom = custom_rgb);
            orb_handle.repaint();
        });
        on_cleanup_local(move || drop(sync_orb));

        let open_bind = Binding::controlled(
            Signal::derive_local(move || custom_open.get()),
            move |next: bool| custom_open.set(next),
        );
        let value_sig = Signal::derive_local(move || chosen.get());
        let pick_cb = UnsyncCallback::new(move |rgb: RgbColor| {
            last_custom.set(Some(rgb));
            chosen.set(rgb);
        });
        let wheel_label = custom_label.unwrap_or_else(|| {
            Signal::derive_local(|| i18n_text_or("color-custom", "Custom color"))
        });
        let mixed_text = mixed_label
            .unwrap_or_else(|| Signal::derive_local(|| i18n_text_or("color-mixed", "Mixed")));
        let description = move || {
            if mixed.get() {
                mixed_text.get()
            } else {
                chosen.get().to_hex()
            }
        };

        AnyView::new(view! {
            box(class = "gds-color-swatch__host") {
                control(
                    node_ref = custom_anchor,
                    class = "gds-color-swatch gds-color-swatch--wheel",
                    tabindex = Focus::Sequential,
                    attr:data-selected = move || is_custom.get().then(|| "true".to_owned()),
                    attr:data-open = move || custom_open.get().then(|| "true".to_owned()),
                    a11y:role = Role::Button,
                    a11y:label = move || wheel_label.get(),
                    a11y:description = description,
                    a11y:toggled_on = move || is_custom.get(),
                    a11y:expanded = move || custom_open.get(),
                    on:click = move |_| custom_open.set(!custom_open.get_untracked()),
                ) {
                    {if compact {
                        AnyView::new(view! {
                            box(class = "gds-color-swatch__dot gds-color-swatch__dot--wheel", a11y:hidden = true) {
                                {orb_view.class("gds-color-swatch__wheel-paint")}
                            }
                        })
                    } else {
                        AnyView::new(orb_view.class("gds-color-swatch__wheel-paint"))
                    }}
                }
                AnchoredPopover(
                    anchor = custom_anchor,
                    open = open_bind,
                    placement = placement,
                    label = wheel_label,
                ) {
                    ColorWheelEditor(
                        value = value_sig,
                        swatches = Signal::stored_local(Vec::new()),
                        on_pick = pick_cb,
                        mixed = mixed,
                        commit_on_release = commit_on_release,
                    )
                }
            }
        })
    });

    let own = Attrs::new().attribute(
        AttrName::new("data-compact"),
        compact.then(|| "true".to_owned()),
    );

    view! {
        row(class = "gds-color-swatches", {..own}, class = class, {..attrs}) {
            {move || {
                let is_mixed = mixed.get();
                let custom_active = is_custom.get();
                let active = chosen.get();
                swatches
                    .get()
                    .into_iter()
                    .map(|opt| {
                        let selected = !is_mixed && !custom_active && opt.color == active;
                        let hex = opt.color.to_hex();
                        let ink = opt.color.contrasting_ink_hex();
                        let pick_color = opt.color;
                        if compact {
                            AnyView::new(view! {
                                control(
                                    class = "gds-color-swatch",
                                    tabindex = Focus::Sequential,
                                    attr:data-selected = selected.then(|| "true".to_owned()),
                                    a11y:role = Role::Button,
                                    a11y:label = opt.label,
                                    a11y:toggled_on = selected,
                                    on:click = move |_| {
                                        custom_open.set(false);
                                        last_custom.set(None);
                                        chosen.set(pick_color);
                                    },
                                ) {
                                    box(
                                        class = "gds-color-swatch__dot",
                                        style:background-color = hex,
                                        a11y:hidden = true,
                                    ) {}
                                }
                            })
                        } else {
                            AnyView::new(view! {
                                control(
                                    class = "gds-color-swatch",
                                    tabindex = Focus::Sequential,
                                    style:background-color = hex,
                                    attr:data-selected = selected.then(|| "true".to_owned()),
                                    a11y:role = Role::Button,
                                    a11y:label = opt.label,
                                    a11y:toggled_on = selected,
                                    on:click = move |_| {
                                        custom_open.set(false);
                                        last_custom.set(None);
                                        chosen.set(pick_color);
                                    },
                                ) {
                                    {selected.then(|| AnyView::new(view! {
                                        Icon(
                                            name = IconName::Check,
                                            size = 12.0,
                                            class = "gds-color-swatch__check",
                                            style:color = ink,
                                        )
                                    }))}
                                }
                            })
                        }
                    })
                    .collect::<Vec<_>>()
            }}
            {custom_trigger}
        }
    }
}

/// Framed color trigger button opening a floating HSV wheel + Hex + swatch popover (GPUI Kit `ColorPicker`).
#[allow(clippy::too_many_arguments)]
#[component]
pub fn ColorPicker(
    #[prop(into, optional)] value: Binding<RgbColor>,
    #[prop(default = RgbColor::from_u32(0x3B82F6))] default_value: RgbColor,
    #[prop(optional)] on_change: Option<UnsyncCallback<RgbColor>>,
    #[prop(into, default = Signal::derive_local(default_swatches))] swatches: Signal<
        Vec<ColorSwatchOption>,
        LocalStorage,
    >,
    #[prop(default = false)] compact: bool,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_color_picker_stylesheet();
    let chosen = Controllable::new(value, default_value, on_change);
    let open = RwSignal::new_local(false);
    let anchor = NodeRef::new();

    let open_bind = Binding::controlled(
        Signal::derive_local(move || open.get()),
        move |next: bool| open.set(next),
    );
    let value_sig = Signal::derive_local(move || chosen.get());
    let pick_cb = UnsyncCallback::new(move |rgb: RgbColor| chosen.set(rgb));
    let accessible = label
        .unwrap_or_else(|| Signal::derive_local(|| i18n_text_or("color-choose", "Choose color")));

    let own = Attrs::new()
        .attribute(
            AttrName::new("data-compact"),
            compact.then(|| "true".to_owned()),
        )
        .attribute(AttrName::new("data-open"), move || {
            open.get().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-disabled"), move || {
            disabled.get().then(|| "true".to_owned())
        })
        .state(UiState::DISABLED, move || disabled.get());

    view! {
        box(class = "gds-color-picker-host") {
            control(
                node_ref = anchor,
                class = "gds-color-picker-trigger",
                tabindex = move || {
                    if disabled.get() {
                        Focus::Programmatic
                    } else {
                        Focus::Sequential
                    }
                },
                a11y:role = Role::Button,
                a11y:label = move || accessible.get(),
                a11y:expanded = move || open.get(),
                a11y:disabled = move || disabled.get(),
                {..own},
                class = class,
                {..attrs},
                on:click = move |_| {
                    if !disabled.get_untracked() {
                        open.update(|o| *o = !*o);
                    }
                },
            ) {
                row(class = "gds-color-picker-trigger__lead") {
                    box(
                        class = "gds-color-picker-trigger__chip",
                        style:background-color = move || Some(chosen.get().to_hex()),
                        a11y:hidden = true,
                    ) {}
                    text {{move || chosen.get().to_hex()}}
                }
                Icon(name = IconName::ChevronDown, size = 14.0)
            }
            AnchoredPopover(
                anchor = anchor,
                open = open_bind,
                placement = Signal::stored_local(Placement::new(Side::Bottom, Align::Start)),
                label = accessible,
            ) {
                ColorWheelEditor(
                    value = value_sig,
                    swatches = swatches,
                    on_pick = pick_cb,
                )
            }
        }
    }
}
