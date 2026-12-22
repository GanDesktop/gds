//! Numeric spinbutton field with stepper buttons and keyboard stepping, modeled after GPUI Kit `NumberInput`.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RwSignal, Signal, UnsyncCallback};
use zgui::view::{AttrName, CustomPropertyName};
use zgui::vocab::{Key, NamedKey, PointerButton, Role};
use zgui::{component, view};
use zgui_ui::InputProps;
use zgui_ui_primitives::{Binding, Controllable};

use super::{install_field_stylesheets, quote_css_string};
use crate::ui::icon::{IconName, IconProps};
use crate::ui::support::i18n_text_or;

/// Direction of a [`NumberInputField`] step action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepAction {
    Decrement,
    Increment,
}

/// Clamps and rounds `value` to `precision` decimal places within optional `min`/`max` bounds.
#[must_use]
pub fn clamp_and_round(value: f64, min: Option<f64>, max: Option<f64>, precision: usize) -> f64 {
    let clamped = match (min, max) {
        (Some(lo), Some(hi)) => value.clamp(lo.min(hi), lo.max(hi)),
        (Some(lo), None) => value.max(lo),
        (None, Some(hi)) => value.min(hi),
        (None, None) => value,
    };
    if precision == 0 {
        clamped.round()
    } else {
        let scale = 10_f64.powi(i32::try_from(precision.min(8)).unwrap_or(8));
        (clamped * scale).round() / scale
    }
}

/// Formats a numeric value using `precision` decimal places while avoiding `-0`.
#[must_use]
pub fn format_numeric(value: f64, precision: usize) -> String {
    let clean = if value.abs() < 1e-12 { 0.0 } else { value };
    if precision == 0 {
        format!("{clean:.0}")
    } else {
        format!("{clean:.prec$}", prec = precision.min(8))
    }
}

/// Computes the next stepped numeric value from `current`.
#[must_use]
pub fn step_numeric_value(
    current: f64,
    action: StepAction,
    step: f64,
    min: Option<f64>,
    max: Option<f64>,
    precision: usize,
) -> f64 {
    let delta = if step.is_finite() && step > 0.0 {
        step
    } else {
        1.0
    };
    let raw = match action {
        StepAction::Increment => current + delta,
        StepAction::Decrement => current - delta,
    };
    clamp_and_round(raw, min, max, precision)
}

/// Parses a user-entered numeric draft string and clamps it within optional bounds.
#[must_use]
pub fn parse_numeric_draft(
    raw: &str,
    min: Option<f64>,
    max: Option<f64>,
    precision: usize,
) -> Option<f64> {
    let parsed = raw.trim().parse::<f64>().ok()?;
    parsed
        .is_finite()
        .then(|| clamp_and_round(parsed, min, max, precision))
}

/// Spinbutton numeric field with `−`/`+` step buttons, arrow-key stepping, clamping, and unit affixes.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn NumberInputField(
    #[prop(into, optional)] value: Binding<f64>,
    #[prop(default = 0.0)] default_value: f64,
    #[prop(optional)] on_change: Option<UnsyncCallback<f64>>,
    #[prop(optional)] min: Option<f64>,
    #[prop(optional)] max: Option<f64>,
    #[prop(default = 1.0)] step: f64,
    #[prop(default = 0usize)] precision: usize,
    #[prop(into, optional)] prefix: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] suffix: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] placeholder: Option<Signal<String, LocalStorage>>,
    #[prop(default = false)] compact: bool,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] invalid: Signal<bool, LocalStorage>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] labelled_by: Option<NodeRef>,
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_field_stylesheets();
    let input_ref = node_ref.unwrap_or_default();
    let held = Controllable::new(
        value,
        clamp_and_round(default_value, min, max, precision),
        on_change,
    );
    let editing = RwSignal::new_local(false);
    let draft = RwSignal::new_local(String::new());

    let commit_draft = move || {
        if !editing.get_untracked() {
            return;
        }
        let raw = draft.get_untracked();
        editing.set(false);
        draft.set(String::new());
        if let Some(next) = parse_numeric_draft(&raw, min, max, precision) {
            held.set(next);
        }
    };

    let apply_step = move |action: StepAction, mult: f64| {
        if disabled.get_untracked() {
            return;
        }
        let base = if editing.get_untracked() {
            parse_numeric_draft(&draft.get_untracked(), min, max, precision)
                .unwrap_or_else(|| held.get_untracked())
        } else {
            held.get_untracked()
        };
        let next = step_numeric_value(base, action, step * mult, min, max, precision);
        editing.set(false);
        draft.set(String::new());
        held.set(next);
    };

    let text_binding = Binding::controlled(
        Signal::derive_local(move || {
            if editing.get() {
                draft.get()
            } else {
                format_numeric(held.get(), precision)
            }
        }),
        move |next_text: String| {
            editing.set(true);
            draft.set(next_text.clone());
            if let Some(parsed) = parse_numeric_draft(&next_text, min, max, precision) {
                held.set(parsed);
            }
        },
    );

    let at_min = Signal::derive_local(move || {
        disabled.get() || min.is_some_and(|lo| held.get() <= lo + 1e-9)
    });
    let at_max = Signal::derive_local(move || {
        disabled.get() || max.is_some_and(|hi| held.get() >= hi - 1e-9)
    });

    let own = Attrs::new()
        .attribute(
            AttrName::new("data-compact"),
            compact.then(|| "true".to_owned()),
        )
        .attribute(AttrName::new("data-disabled"), move || {
            disabled.get().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-invalid"), move || {
            invalid.get().then(|| "true".to_owned())
        });

    let mut input_attrs = Attrs::new().a11y_from({
        let mut a11y = A11yBinding::new(Role::SpinButton).numeric_value(move || held.get());
        if let Some(lo) = min
            && let Some(hi) = max
        {
            a11y = a11y.step(move |b| b.numeric_range(lo, hi).numeric_step(step));
        }
        if let Some(label_sig) = label {
            a11y = a11y.label(move || label_sig.get());
        }
        a11y
    });
    if let Some(ph) = placeholder {
        input_attrs = input_attrs
            .custom_property(
                CustomPropertyName::new("zui-field-placeholder"),
                move || Some(quote_css_string(&ph.get())),
            )
            .a11y_from(A11yBinding::unspecified().placeholder(move || ph.get()));
    }

    view! {
        row(class = "gds-number-field", {..own}, class = class, {..attrs}) {
            control(
                class = "gds-number-field__step",
                tabindex = Focus::Programmatic,
                attr:data-disabled = move || at_min.get().then(|| "true".to_owned()),
                a11y:role = Role::Button,
                a11y:label = move || i18n_text_or("number-decrement", "Decrease"),
                a11y:disabled = move || at_min.get(),
                on:pointer_down = |ev: &mut EventCx<'_, events::PointerDown>| {
                    if ev.button == Some(PointerButton::Primary) {
                        ev.prevent_default();
                        ev.activate_now();
                    }
                },
                on:click = move |_| apply_step(StepAction::Decrement, 1.0),
            ) {
                Icon(name = IconName::Minus, size = 12.0)
            }
            {prefix.map(|sig| {
                AnyView::new(view! {
                    text(class = "gds-number-field__affix") {{move || sig.get()}}
                })
            })}
            Input(
                value = text_binding,
                disabled = disabled,
                invalid = invalid,
                labelled_by = labelled_by,
                node_ref = input_ref,
                class = "gds-number-field__input",
                {..input_attrs},
                on:focus_out = move |_| commit_draft(),
                on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| match ev.key {
                    Key::Named(NamedKey::ArrowUp) => {
                        ev.prevent_default();
                        ev.stop_propagation();
                        apply_step(StepAction::Increment, 1.0);
                    }
                    Key::Named(NamedKey::ArrowDown) => {
                        ev.prevent_default();
                        ev.stop_propagation();
                        apply_step(StepAction::Decrement, 1.0);
                    }
                    Key::Named(NamedKey::PageUp) => {
                        ev.prevent_default();
                        ev.stop_propagation();
                        apply_step(StepAction::Increment, 10.0);
                    }
                    Key::Named(NamedKey::PageDown) => {
                        ev.prevent_default();
                        ev.stop_propagation();
                        apply_step(StepAction::Decrement, 10.0);
                    }
                    Key::Named(NamedKey::Home) if min.is_some() => {
                        ev.prevent_default();
                        ev.stop_propagation();
                        if let Some(lo) = min {
                            editing.set(false);
                            draft.set(String::new());
                            held.set(clamp_and_round(lo, min, max, precision));
                        }
                    }
                    Key::Named(NamedKey::End) if max.is_some() => {
                        ev.prevent_default();
                        ev.stop_propagation();
                        if let Some(hi) = max {
                            editing.set(false);
                            draft.set(String::new());
                            held.set(clamp_and_round(hi, min, max, precision));
                        }
                    }
                    Key::Named(NamedKey::Enter) => {
                        commit_draft();
                    }
                    _ => {}
                },
            ) {}
            {suffix.map(|sig| {
                AnyView::new(view! {
                    text(class = "gds-number-field__affix") {{move || sig.get()}}
                })
            })}
            control(
                class = "gds-number-field__step",
                tabindex = Focus::Programmatic,
                attr:data-disabled = move || at_max.get().then(|| "true".to_owned()),
                a11y:role = Role::Button,
                a11y:label = move || i18n_text_or("number-increment", "Increase"),
                a11y:disabled = move || at_max.get(),
                on:pointer_down = |ev: &mut EventCx<'_, events::PointerDown>| {
                    if ev.button == Some(PointerButton::Primary) {
                        ev.prevent_default();
                        ev.activate_now();
                    }
                },
                on:click = move |_| apply_step(StepAction::Increment, 1.0),
            ) {
                Icon(name = IconName::Plus, size = 12.0)
            }
        }
    }
}
