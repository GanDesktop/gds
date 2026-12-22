//! Unified form field wrapper (`FormField`) combining label, required mark, description, control, and validation error.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal};
use zgui::view::{AttrName, current_host};
use zgui::vocab::Role;
use zgui::{component, include_css, view};

const FORM_FIELD_SHEET: &str = "gds-ui-form-field";
const FORM_FIELD_CSS: &str = include_css!("form_field.css");

fn install_form_field_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(FORM_FIELD_SHEET, FORM_FIELD_CSS);
    }
}

/// Layout direction of a [`FormField`] label relative to its control.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FormFieldOrientation {
    #[default]
    Vertical,
    Horizontal,
}

impl FormFieldOrientation {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Vertical => "vertical",
            Self::Horizontal => "horizontal",
        }
    }
}

/// Structured form field wrapper modeled after GPUI Kit `Field` and Mantine `Input.Wrapper`.
///
/// Renders a consistent label row (with optional `*` required mark and trailing hint/action slot),
/// optional description text, the control slot, and a live `Role::Alert` error message when invalid.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn FormField(
    #[prop(into)] label: Signal<String, LocalStorage>,
    #[prop(into, optional)] description: Option<Signal<String, LocalStorage>>,
    #[prop(into, default = Signal::stored_local(None))] error: Signal<Option<String>, LocalStorage>,
    #[prop(default = FormFieldOrientation::Vertical)] orientation: FormFieldOrientation,
    #[prop(default = false)] required: bool,
    #[prop(optional)] label_ref: Option<NodeRef>,
    #[prop(optional)] for_control: Option<NodeRef>,
    #[prop(optional)] trailing: Option<AnyView>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_form_field_stylesheet();
    let heading_ref = label_ref.unwrap_or_default();
    let own = Attrs::new()
        .attribute(
            AttrName::new("data-orientation"),
            Some(orientation.as_str().to_owned()),
        )
        .attribute(AttrName::new("data-invalid"), move || {
            error
                .with(|err| err.as_deref().is_some_and(|s| !s.is_empty()))
                .then(|| "true".to_owned())
        });

    let label_block = AnyView::new(view! {
        row(class = "gds-form-field__head") {
            row(class = "gds-form-field__label-row") {
                text(
                    node_ref = heading_ref,
                    class = "gds-form-field__label",
                    on:click = move |_| {
                        if let Some(target) = for_control {
                            target.focus();
                        }
                    },
                ) {
                    {move || label.get()}
                }
                {required.then(|| AnyView::new(view! {
                    text(class = "gds-form-field__required", a11y:hidden = true) { {"*"} }
                }))}
            }
            {trailing.map(|trail| AnyView::new(view! {
                box(class = "gds-form-field__trailing") { {trail} }
            }))}
        }
    });

    let error_block = move || {
        error.get().filter(|msg| !msg.is_empty()).map(|msg| {
            AnyView::new(view! {
                text(class = "gds-form-field__error", a11y:role = Role::Alert) { {msg} }
            })
        })
    };

    if orientation == FormFieldOrientation::Horizontal {
        return AnyView::new(view! {
            row(class = "gds-form-field", {..own}, class = class, {..attrs}) {
                {label_block}
                column(class = "gds-form-field__main") {
                    box(class = "gds-form-field__control") {
                        {children.into_view_once()}
                    }
                    {description.map(|sig| AnyView::new(view! {
                        text(class = "gds-form-field__desc") { {move || sig.get()} }
                    }))}
                    {error_block}
                }
            }
        });
    }

    AnyView::new(view! {
        column(class = "gds-form-field", {..own}, class = class, {..attrs}) {
            {label_block}
            {description.map(|sig| AnyView::new(view! {
                text(class = "gds-form-field__desc") { {move || sig.get()} }
            }))}
            box(class = "gds-form-field__control") {
                {children.into_view_once()}
            }
            {error_block}
        }
    })
}
