use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RwSignal, UnsyncCallback};
use zgui::view::{AttrName, CustomPropertyName, ShowProps};
use zgui::vocab::{PointerButton, Role};
use zgui::{component, view};
use zgui_ui::InputProps;
use zgui_ui_primitives::Binding;

use super::{install_field_stylesheets, quote_css_string};
use crate::ui::icon::{IconName, IconProps};
use crate::ui::support::i18n_text_or;

fn clear_button_label() -> String {
    i18n_text_or("form-clear", "Clear")
}

/// Unified `6px`-radius GDS single-line input pill with optional leading icon/view,
/// trailing view, `32px` compact mode, and inline clear button.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn InputField(
    #[prop(into, optional)] value: Binding<String>,
    #[prop(into, optional)] default_value: Option<String>,
    #[prop(into, optional)] placeholder: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] on_change: Option<UnsyncCallback<String>>,
    #[prop(optional)] on_clear: Option<UnsyncCallback<()>>,
    #[prop(optional)] leading_icon: Option<IconName>,
    #[prop(optional)] leading: Option<AnyView>,
    #[prop(optional)] trailing: Option<AnyView>,
    #[prop(default = false)] clearable: bool,
    #[prop(default = false)] compact: bool,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] read_only: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] required: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] invalid: Signal<bool, LocalStorage>,
    #[prop(into, optional)] secure: Option<Signal<bool, LocalStorage>>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] labelled_by: Option<NodeRef>,
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(optional)] input_attrs: Attrs,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_field_stylesheets();
    let field_ref = node_ref.unwrap_or_default();
    let unbound_non_empty =
        RwSignal::new_local(default_value.as_ref().is_some_and(|s| !s.is_empty()));

    let combined_on_change = UnsyncCallback::new(move |next: String| {
        if !value.is_bound() {
            unbound_non_empty.set(!next.is_empty());
        }
        if let Some(cb) = on_change {
            cb.run(next);
        }
    });

    let show_clear = Signal::derive_local(move || {
        if !clearable || disabled.get() || read_only.get() {
            return false;
        }
        value
            .get()
            .map_or_else(|| unbound_non_empty.get(), |text| !text.is_empty())
    });

    let has_leading = leading_icon.is_some() || leading.is_some();
    let has_static_trailing = trailing.is_some();
    let has_trailing = move || has_static_trailing || show_clear.get();

    let leading_slot = has_leading.then(|| {
        AnyView::new(view! {
            row(
                class = "gds-input-field__leading",
                a11y:hidden = true,
                on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                    if ev.button == Some(PointerButton::Primary) && !disabled.get_untracked() {
                        ev.prevent_default();
                        field_ref.focus();
                    }
                },
            ) {
                {leading_icon.map(|icon| view! { Icon(name = icon, size = 16.0) }.into_view())}
                {leading}
            }
        })
    });

    let clear_view = clearable.then(|| {
        let on_clear_click = move |_: &mut EventCx<'_, events::Click>| {
            if disabled.get_untracked() || read_only.get_untracked() {
                return;
            }
            if value.is_bound() {
                value.write(String::new());
            } else {
                field_ref.set_value("");
                unbound_non_empty.set(false);
            }
            if let Some(cb) = on_change {
                cb.run(String::new());
            }
            if let Some(cb) = on_clear {
                cb.run(());
            }
            field_ref.focus();
        };
        AnyView::new(view! {
            Show(when = move || show_clear.get(), fallback = || ()) {
                control(
                    class = "gds-input-field__clear",
                    a11y:role = Role::Button,
                    a11y:label = clear_button_label,
                    on:pointer_down = |ev: &mut EventCx<'_, events::PointerDown>| {
                        if ev.button == Some(PointerButton::Primary) {
                            ev.prevent_default();
                            ev.activate_now();
                        }
                    },
                    on:click = on_clear_click,
                ) {
                    Icon(name = IconName::X, size = 14.0)
                }
            }
        })
    });

    let trailing_slot = (clearable || has_static_trailing).then(|| {
        AnyView::new(view! {
            row(class = "gds-input-field__trailing") {
                {clear_view}
                {trailing}
            }
        })
    });

    let own = Attrs::new()
        .attribute(
            AttrName::new("data-compact"),
            compact.then(|| "true".to_owned()),
        )
        .attribute(
            AttrName::new("data-has-leading"),
            has_leading.then(|| "true".to_owned()),
        )
        .attribute(AttrName::new("data-has-trailing"), move || {
            has_trailing().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-disabled"), move || {
            disabled.get().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-invalid"), move || {
            invalid.get().then(|| "true".to_owned())
        });

    let mut resolved_input_attrs = input_attrs;
    if let Some(placeholder) = placeholder {
        resolved_input_attrs = resolved_input_attrs
            .custom_property(
                CustomPropertyName::new("zui-field-placeholder"),
                move || Some(quote_css_string(&placeholder.get())),
            )
            .a11y_from(A11yBinding::unspecified().placeholder(move || placeholder.get()));
    }
    if let Some(label) = label {
        resolved_input_attrs =
            resolved_input_attrs.a11y_from(A11yBinding::unspecified().label(move || label.get()));
    }

    view! {
        row(
            class = "gds-input-field",
            {..own},
            {..attrs},
            class = class,
        ) {
            {leading_slot}
            Input(
                value = value,
                default_value = default_value,
                on_change = combined_on_change,
                disabled = disabled,
                read_only = read_only,
                required = required,
                invalid = invalid,
                secure = secure,
                labelled_by = labelled_by,
                node_ref = field_ref,
                class = "gds-input-field__input",
                {..resolved_input_attrs}
            ) {}
            {trailing_slot}
        }
    }
}
