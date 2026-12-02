//! Unified GDS input pills, field labels, and searchable choice controls.

mod input;
pub mod placeholder;
mod search_choice;
#[cfg(test)]
mod tests;
mod textarea;

pub use input::{InputField, InputFieldProps};
pub use placeholder::Placeholder;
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
use zgui::{component, css, view};
use zgui_ui::{ComboboxStyle, InputGroupPartStyle, SelectStyle};

const FIELD_SHEET: &str = "gds-ui-field";
const COMBOBOX_SHEET: &str = "zui-combobox";
const SELECT_SHEET: &str = "zui-select";
const INPUT_GROUP_PARTS_SHEET: &str = "zui-input-group-parts";

const FIELD_CSS: &str = css!(
    ".gds-input-field.gds-input-field {
        position: relative;
        display: flex;
        flex-direction: row;
        align-items: center;
        width: 100%;
        min-width: 0px;
        height: var(--gds-control-height, 36px);
        min-height: var(--gds-control-height, 36px);
        padding: 0px 10px;
        box-sizing: border-box;
        background: var(--gds-content);
        color: var(--gds-foreground);
        border: 1px solid var(--gds-outline);
        border-radius: var(--gds-radius-control, 6px);
        box-shadow: none;
        outline: none;
        transition: border-color var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, cubic-bezier(0, 0, 0.2, 1));
    }
    .gds-input-field.gds-input-field[data-has-leading=\"true\"] {
        padding-left: 0px;
    }
    .gds-input-field.gds-input-field[data-has-trailing=\"true\"] {
        padding-right: 0px;
    }
    .gds-input-field:not([data-has-trailing=\"true\"]) > .gds-input-field__trailing {
        display: none;
    }
    .gds-input-field.gds-input-field[data-compact=\"true\"] {
        height: var(--gds-icon-button-size, 32px);
        min-height: var(--gds-icon-button-size, 32px);
    }
    .gds-input-field.gds-input-field:focus-within {
        border-color: var(--gds-primary);
        box-shadow: none;
        outline: none;
    }
    .gds-input-field.gds-input-field[data-invalid=\"true\"],
    .gds-input-field.gds-input-field[data-invalid=\"true\"]:focus-within {
        border-color: var(--gds-error);
        box-shadow: none;
        outline: none;
    }
    .gds-input-field.gds-input-field[data-disabled=\"true\"] {
        opacity: 0.5;
        pointer-events: none;
    }
    .gds-input-field__leading {
        display: flex;
        flex-direction: row;
        align-items: center;
        justify-content: center;
        flex-shrink: 0;
        gap: 4px;
        padding-left: 10px;
        color: var(--gds-muted-foreground);
        cursor: text;
        user-select: none;
    }
    .gds-input-field__trailing {
        display: flex;
        flex-direction: row;
        align-items: center;
        justify-content: center;
        flex-shrink: 0;
        gap: 4px;
        padding-right: 4px;
        color: var(--gds-muted-foreground);
    }
    .gds-input-field__clear {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 24px;
        height: 24px;
        flex-shrink: 0;
        padding: 0px;
        border: none;
        border-radius: 4px;
        background: transparent;
        color: var(--gds-muted-foreground);
        cursor: pointer;
        outline: none;
        box-shadow: none;
    }
    .gds-input-field__clear:hover {
        background: var(--gds-hover);
        color: var(--gds-foreground);
    }
    .gds-input-field__clear:active {
        background: var(--gds-pressed);
    }
    .gds-input-field__clear:focus-visible {
        outline: 1px solid var(--gds-primary);
        outline-offset: -1px;
    }
    .gds-input-field .zui-field.gds-input-field__input {
        flex: 1 1 0%;
        width: auto;
        height: 100%;
        min-width: 0px;
        padding: 0px;
        border: 0px solid transparent;
        border-radius: 0px;
        background: transparent;
        color: var(--gds-foreground);
        font-family: var(--gds-font-sans);
        font-size: var(--gds-text-sm, 14px);
        box-shadow: none;
        outline: none;
    }
    .gds-input-field[data-has-leading=\"true\"] .zui-field.gds-input-field__input {
        padding-left: 6px;
    }
    .gds-input-field[data-has-trailing=\"true\"] .zui-field.gds-input-field__input {
        padding-right: 4px;
    }
    .gds-input-field .zui-field.gds-input-field__input:focus,
    .gds-input-field .zui-field.gds-input-field__input:focus-visible,
    .gds-input-field .zui-field.gds-input-field__input:invalid,
    .gds-input-field .zui-field.gds-input-field__input:invalid:focus,
    .gds-input-field .zui-field.gds-input-field__input:invalid:focus-visible {
        border-color: transparent;
        box-shadow: none;
        outline: none;
    }
    .gds-input-field .zui-field.gds-input-field__input:empty::before {
        color: var(--gds-muted-foreground);
    }
    .zui-field.gds-textarea-field {
        background: var(--gds-content);
        color: var(--gds-foreground);
        border: 1px solid var(--gds-outline);
        border-radius: var(--gds-radius-control, 6px);
        font-family: var(--gds-font-sans);
        font-size: var(--gds-text-sm, 14px);
        box-shadow: none;
        outline: none;
    }
    .zui-field.gds-textarea-field:focus,
    .zui-field.gds-textarea-field:focus-visible {
        border-color: var(--gds-primary);
        box-shadow: none;
        outline: none;
    }
    .zui-field.gds-textarea-field:invalid,
    .zui-field.gds-textarea-field:invalid:focus,
    .zui-field.gds-textarea-field:invalid:focus-visible {
        border-color: var(--gds-error);
        box-shadow: none;
        outline: none;
    }
    .zui-input-group.gds-search-choice-field {
        position: relative;
        min-height: var(--gds-control-height, 36px);
        background: var(--gds-content);
        color: var(--gds-foreground);
        border: 1px solid var(--gds-outline);
        border-radius: var(--gds-radius-control, 6px);
        box-shadow: none;
        outline: none;
    }
    .zui-input-group.gds-search-choice-field:focus-within {
        border-color: var(--gds-primary);
        box-shadow: none;
        outline: none;
    }
    .gds-search-choice-field .zui-field.gds-search-choice-field__input {
        padding-right: 32px;
        color: var(--gds-foreground);
        font-family: var(--gds-font-sans);
        font-size: var(--gds-text-sm, 14px);
    }
    .gds-search-choice-field > .zui-input-group__addon.gds-search-choice-field__addon {
        position: absolute;
        top: 0px;
        right: 0px;
        bottom: 0px;
        padding-right: 10px;
        pointer-events: none;
    }
    .gds-field-label.gds-field-label {
        font-size: var(--gds-text-sm, 14px);
        font-weight: 400;
        color: var(--gds-foreground);
    }
    .gds-search-choice-button {
        display:flex; align-items:center; gap:4px; min-width:0px; padding:0px 4px; border-radius:4px;
        color:var(--gds-foreground); cursor:pointer; font-size:var(--gds-text-xs);
    }
    .gds-search-choice-button:hover, .gds-search-choice-button:focus-visible { background-color:var(--gds-hover); }
    .gds-search-choice-button[data-disabled=\"true\"] { opacity: 0.5; pointer-events: none; }
    .gds-search-choice-button__value { min-width:0px; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
    .gds-search-choice-button .gds-icon { flex:none; color:var(--gds-muted-foreground); }
    .gds-search-choice-button__options { min-height:0px; flex:1 1 auto; }
    .gds-search-choice-popup__search { padding:2px 6px 6px; flex:none; }
    .zui-combobox__list.gds-search-choice-popup {
        padding: 4px 0px;
        min-width: max(220px, var(--zui-popper-anchor-width, 220px));
        max-width: min(420px, var(--zui-popper-available-width, 420px));
        max-height: min(384px, var(--zui-popper-available-height, 384px));
        overflow: hidden;
    }
    .gds-search-choice-popup > .zui-combobox__empty {
        padding: var(--zui-space-sm, 8px) 12px;
    }
    .gds-search-choice-list {
        display: block;
        flex: 1 1 auto;
        width: 100%;
        min-width: 0px;
        min-height: 0px;
        max-height: min(376px, max(0px, calc(var(--zui-popper-available-height, 384px) - 8px)));
        padding: 0px 4px;
        box-sizing: border-box;
        overflow-y: auto;
        overflow-x: hidden;
    }
    .gds-search-choice-list__items {
        display: flex;
        flex-direction: column;
        width: 100%;
        min-width: 0px;
    }
    .zui-select__item.gds-search-choice-item {
        height: var(--gds-choice-row-height, 32px);
        min-height: var(--gds-choice-row-height, 32px);
        flex: none;
        box-sizing: border-box;
        overflow: hidden;
        white-space: nowrap;
    }
    .gds-search-choice-item__label {
        flex: 1 1 0%;
        min-width: 0px;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }"
);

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
