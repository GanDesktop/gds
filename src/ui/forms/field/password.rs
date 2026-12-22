//! Password input field wrapping [`super::InputField`] with an inline visibility toggle button.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RwSignal, Signal, UnsyncCallback};
use zgui::vocab::{PointerButton, Role};
use zgui::{component, view};
use zgui_ui_primitives::Binding;

use super::input::InputFieldProps;
use crate::ui::icon::{IconName, IconProps};
use crate::ui::support::i18n_text_or;

/// Single-line GDS password field with built-in reveal/hide toggle preserving caret and undo state.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn PasswordField(
    #[prop(into, optional)] value: Binding<String>,
    #[prop(into, optional)] default_value: Option<String>,
    #[prop(into, optional)] placeholder: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] on_change: Option<UnsyncCallback<String>>,
    #[prop(default = Some(IconName::Lock))] leading_icon: Option<IconName>,
    #[prop(default = false)] compact: bool,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] invalid: Signal<bool, LocalStorage>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] labelled_by: Option<NodeRef>,
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(optional)] input_attrs: Attrs,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    let revealed = RwSignal::new_local(false);
    let secure = Signal::derive_local(move || !revealed.get());

    let toggle_label = Signal::derive_local(move || {
        if revealed.get() {
            i18n_text_or("password-hide", "Hide password")
        } else {
            i18n_text_or("password-show", "Show password")
        }
    });

    let reveal_btn = AnyView::new(view! {
        control(
            class = "gds-input-field__clear",
            tabindex = Focus::Sequential,
            a11y:role = Role::Button,
            a11y:label = move || toggle_label.get(),
            a11y:toggled_on = move || revealed.get(),
            a11y:disabled = move || disabled.get(),
            on:pointer_down = |ev: &mut EventCx<'_, events::PointerDown>| {
                if ev.button == Some(PointerButton::Primary) {
                    ev.prevent_default();
                    ev.activate_now();
                }
            },
            on:click = move |_| {
                if !disabled.get_untracked() {
                    revealed.update(|r| *r = !*r);
                }
            },
        ) {
            Icon(
                name = Signal::derive_local(move || {
                    if revealed.get() {
                        IconName::Lock
                    } else {
                        IconName::Eye
                    }
                }),
                size = 14.0,
            )
        }
    });

    view! {
        InputField(
            value = value,
            default_value = default_value,
            placeholder = placeholder,
            on_change = on_change,
            leading_icon = leading_icon,
            trailing = Some(reveal_btn),
            compact = compact,
            disabled = disabled,
            invalid = invalid,
            secure = Some(secure),
            label = label,
            labelled_by = labelled_by,
            node_ref = node_ref,
            input_attrs = input_attrs,
            class = class,
            {..attrs}
        )
    }
}
