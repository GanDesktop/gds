//! Proportional GDS toggle switch with frame-driven `140ms` off-to-on motion.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, UnsyncCallback};
use zgui::view::AttrName;
use zgui::vocab::{Key, NamedKey, Role, UiState};
use zgui::{component, css, view};
use zgui_ui_primitives::{Binding, Controllable};

use crate::appearance::motion::{INLINE_DURATION_MS, use_transition};

const SWITCH_SHEET: &str = "gds-ui-switch";
const ENDPOINT_EPSILON: f32 = 1e-4;

const SWITCH_CSS: &str = css!(
    ".gds-toggle-switch.gds-toggle-switch {
        display: inline-flex;
        flex-direction: row;
        align-items: center;
        justify-content: flex-start;
        box-sizing: border-box;
        flex-shrink: 0;
        width: 44px;
        height: 24px;
        padding: 2px;
        border-width: 1px;
        border-style: solid;
        border-color: var(--gds-toggle-track-border, var(--gds-outline));
        border-radius: 9999px;
        background-color: var(--gds-toggle-track-bg, var(--gds-switch-off));
        cursor: pointer;
        user-select: none;
        outline: none;
        box-shadow: none;
        transition: none;
    }
    .gds-toggle-switch.gds-toggle-switch[data-size=\"sm\"] {
        width: 36px;
        height: 20px;
    }
    .gds-toggle-switch.gds-toggle-switch:hover:not([data-disabled=\"true\"]) {
        background-color: color-mix(
            in srgb,
            var(--gds-foreground) 8%,
            var(--gds-toggle-track-bg, var(--gds-switch-off))
        );
        border-color: color-mix(
            in srgb,
            var(--gds-foreground) 16%,
            var(--gds-toggle-track-border, var(--gds-outline))
        );
    }
    .gds-toggle-switch.gds-toggle-switch:active:not([data-disabled=\"true\"]) {
        background-color: color-mix(
            in srgb,
            var(--gds-foreground) 14%,
            var(--gds-toggle-track-bg, var(--gds-switch-off))
        );
        border-color: color-mix(
            in srgb,
            var(--gds-foreground) 22%,
            var(--gds-toggle-track-border, var(--gds-outline))
        );
    }
    .gds-toggle-switch.gds-toggle-switch:focus:not(:focus-visible) {
        outline: none;
        box-shadow: none;
    }
    .gds-toggle-switch.gds-toggle-switch:focus-visible {
        outline: 1px solid var(--gds-primary);
        outline-offset: 2px;
        box-shadow: none;
    }
    .gds-toggle-switch.gds-toggle-switch[data-disabled=\"true\"],
    .gds-toggle-switch.gds-toggle-switch:disabled {
        cursor: not-allowed;
        opacity: 0.5;
    }
    .gds-toggle-switch.gds-toggle-switch > .gds-toggle-switch__thumb {
        width: 18px;
        height: 18px;
        flex: none;
        box-sizing: border-box;
        border-radius: 9999px;
        background-color: var(--gds-toggle-thumb-bg, var(--gds-switch-thumb-off));
        pointer-events: none;
        transform: translateX(0px);
        transition: none;
    }
    .gds-toggle-switch.gds-toggle-switch[data-size=\"sm\"] > .gds-toggle-switch__thumb {
        width: 14px;
        height: 14px;
    }
    .gds-toggle-switch.gds-toggle-switch:active:not([data-disabled=\"true\"]) > .gds-toggle-switch__thumb {
        background-color: color-mix(
            in srgb,
            var(--gds-foreground) 10%,
            var(--gds-toggle-thumb-bg, var(--gds-switch-thumb-off))
        );
    }"
);

pub(crate) fn install_switch_stylesheets() {
    crate::ui::styles::install_ui_stylesheets();
    zgui::view::install_stylesheet(SWITCH_SHEET, SWITCH_CSS);
}

/// Geometry presets for [`ToggleSwitch`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToggleSwitchSize {
    /// Compact `36px × 20px` pill (`14px` circular thumb, `3px` inset, `16px` travel).
    Sm,
    /// Standard `44px × 24px` pill (`18px` circular thumb, `3px` inset, `20px` travel) paired with
    /// `36px` single-line controls and `32px` icon buttons in Settings rows.
    #[default]
    Md,
}

impl ToggleSwitchSize {
    #[must_use]
    pub const fn track_width(self) -> f32 {
        match self {
            Self::Sm => 36.0,
            Self::Md => 44.0,
        }
    }

    #[must_use]
    pub const fn track_height(self) -> f32 {
        match self {
            Self::Sm => 20.0,
            Self::Md => 24.0,
        }
    }

    #[must_use]
    pub const fn thumb_size(self) -> f32 {
        match self {
            Self::Sm => 14.0,
            Self::Md => 18.0,
        }
    }

    #[must_use]
    pub const fn travel(self) -> f32 {
        match self {
            Self::Sm => 16.0,
            Self::Md => 20.0,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sm => "sm",
            Self::Md => "md",
        }
    }
}

fn mix_css_tokens(off_token: &'static str, on_token: &'static str, progress: f32) -> String {
    let p = if progress.is_finite() {
        progress.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if p <= ENDPOINT_EPSILON {
        format!("var({off_token})")
    } else if p >= 1.0 - ENDPOINT_EPSILON {
        format!("var({on_token})")
    } else {
        let pct = (p * 100.0).clamp(0.01, 99.99);
        format!("color-mix(in srgb, var({on_token}) {pct:.2}%, var({off_token}))")
    }
}

struct SwitchConfig {
    checked: Binding<bool>,
    default_checked: bool,
    on_change: Option<UnsyncCallback<bool>>,
    disabled: Signal<bool, LocalStorage>,
    size: ToggleSwitchSize,
    label: Option<String>,
    labelled_by: Option<NodeRef>,
    node_ref: Option<NodeRef>,
    thumb_ref: Option<NodeRef>,
    class: Classes,
    attrs: Attrs,
}

fn render_toggle_switch(config: SwitchConfig) -> impl IntoView {
    install_switch_stylesheets();

    let SwitchConfig {
        checked,
        default_checked,
        on_change,
        disabled,
        size,
        label,
        labelled_by,
        node_ref,
        thumb_ref,
        class,
        attrs,
    } = config;

    let element = node_ref.unwrap_or_default();
    let thumb = thumb_ref.unwrap_or_default();
    let value = Controllable::new(checked, default_checked, on_change);
    let travel = size.travel();

    let target = Signal::derive_local(move || if value.get() { 1.0_f32 } else { 0.0_f32 });
    let progress = use_transition(target, INLINE_DURATION_MS);

    let mut semantics = A11yBinding::new(Role::Switch)
        .toggled_on(move || value.get())
        .disabled(move || disabled.get());
    if let Some(label_text) = label {
        semantics = semantics.label(label_text);
    }
    if let Some(label_node) = labelled_by {
        semantics = semantics.labelled_by(label_node);
    }

    let own = Attrs::new()
        .attribute(AttrName::new("data-size"), Some(size.as_str().to_owned()))
        .attribute(AttrName::new("data-state"), move || {
            Some(if value.get() { "checked" } else { "unchecked" }.to_owned())
        })
        .attribute(AttrName::new("data-disabled"), move || {
            disabled.get().then(|| "true".to_owned())
        })
        .state(UiState::CHECKED, move || value.get())
        .state(UiState::DISABLED, move || disabled.get())
        .a11y_from(semantics);

    view! {
        control(
            node_ref = element,
            class = "gds-toggle-switch",
            tabindex = move || {
                if disabled.get() {
                    Focus::Programmatic
                } else {
                    Focus::Sequential
                }
            },
            var:--gds-toggle-track-bg = move || {
                Some(mix_css_tokens("--gds-switch-off", "--gds-primary", progress.get()))
            },
            var:--gds-toggle-track-border = move || {
                Some(mix_css_tokens("--gds-outline", "--gds-primary", progress.get()))
            },
            var:--gds-toggle-thumb-bg = move || {
                Some(mix_css_tokens(
                    "--gds-switch-thumb-off",
                    "--gds-primary-foreground",
                    progress.get(),
                ))
            },
            on:click = move |ev: &mut EventCx<'_, events::Click>| {
                ev.stop_propagation();
                if !disabled.get_untracked() {
                    value.toggle();
                }
            },
            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                if ev.repeat || !ev.modifiers.is_empty() {
                    return;
                }
                if matches!(ev.key, Key::Named(NamedKey::Space | NamedKey::Enter)) {
                    ev.prevent_default();
                    ev.stop_propagation();
                    if !disabled.get_untracked() {
                        value.toggle();
                    }
                }
            },
            {..own},
            {..attrs},
            class = class,
        ) {
            box(
                node_ref = thumb,
                class = "gds-toggle-switch__thumb",
                style:transform = move || Some(format!("translateX({:.2}px)", travel * progress.get())),
                a11y:hidden = true,
            )
        }
    }
}

/// Immediate boolean switch with proportional `44px × 24px` desktop sizing and `140ms` frame-driven
/// thumb & color transitions.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn ToggleSwitch(
    #[prop(into, optional)] checked: Binding<bool>,
    #[prop(default = false)] default_checked: bool,
    #[prop(optional)] on_change: Option<UnsyncCallback<bool>>,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(default = ToggleSwitchSize::Md)] size: ToggleSwitchSize,
    #[prop(into, optional)] label: Option<String>,
    #[prop(optional)] labelled_by: Option<NodeRef>,
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    render_toggle_switch(SwitchConfig {
        checked,
        default_checked,
        on_change,
        disabled,
        size,
        label,
        labelled_by,
        node_ref,
        thumb_ref: None,
        class,
        attrs,
    })
}

#[cfg(test)]
mod tests;
