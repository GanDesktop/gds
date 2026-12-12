//! Unified GDS input pills, field labels, and searchable choice controls.

mod input;
mod search_choice;
#[cfg(test)]
mod tests;
mod textarea;

pub use input::{InputField, InputFieldProps};
#[cfg(test)]
use search_choice::{
    ScrollRequest, SearchCatalogue, default_search_empty_text, target_scroll_offset,
};
pub use search_choice::{
    SearchChoiceButton, SearchChoiceButtonProps, SearchChoiceField, SearchChoiceFieldProps,
    SearchOption,
};
pub use textarea::{TextareaField, TextareaFieldProps};

use zgui::prelude::*;
use zgui::vocab::Role;
use zgui::{component, include_css, view};
use zgui_ui::{ComboboxStyle, InputGroupPartStyle, SelectStyle};

const FIELD_SHEET: &str = "gds-ui-field";
const COMBOBOX_SHEET: &str = "zui-combobox";
const SELECT_SHEET: &str = "zui-select";
const INPUT_GROUP_PARTS_SHEET: &str = "zui-input-group-parts";

const FIELD_CSS: &str = include_css!("field.css");

pub(crate) fn install_field_stylesheets() {
    crate::ui::styles::install_ui_stylesheets();
    zgui::view::install_stylesheet(COMBOBOX_SHEET, ComboboxStyle::CSS);
    zgui::view::install_stylesheet(SELECT_SHEET, SelectStyle::CSS);
    zgui::view::install_stylesheet(INPUT_GROUP_PARTS_SHEET, InputGroupPartStyle::CSS);
    zgui::view::install_stylesheet(FIELD_SHEET, FIELD_CSS);
}

fn quote_css_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            '\n' => out.push_str("\\A "),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// Accessible field title label bound with `Role::Label` and optional `node_ref` for `labelled_by`.
#[component]
pub fn FieldLabel(
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_field_stylesheets();
    view! {
        text(
            class = "gds-field-label",
            a11y:role = Role::Label,
            node_ref = node_ref.unwrap_or_default(),
            class = class,
            {..attrs}
        ) {
            {children.into_view_once()}
        }
    }
}
