//! Unified GDS input pills, field labels, numeric/time/password/tag/multi-select/date pickers, and searchable choice controls.

mod calendar_grid;
mod calendar_pickers;
#[cfg(test)]
mod calendar_pickers_tests;
mod chip_input;
mod date_picker;
mod datetime_model;
#[cfg(test)]
mod datetime_tests;
mod input;
mod multi_select;
#[cfg(test)]
mod multi_select_tests;
mod number_input;
#[cfg(test)]
mod number_input_tests;
mod password;
mod search_choice;
mod tags_input;
#[cfg(test)]
mod tags_input_tests;
#[cfg(test)]
mod tests;
mod textarea;
mod time_field;
#[cfg(test)]
mod time_field_tests;
mod time_picker;
mod virtual_dropdown;

pub use calendar_pickers::{
    DateTimePickerField, DateTimePickerFieldProps, MiniCalendar, MiniCalendarProps, MonthPicker,
    MonthPickerProps, YearPicker, YearPickerProps, decade_grid_years, month_grid_cells,
};
pub use chip_input::{ChipAppearance, ChipInputShell, ChipInputShellProps, ChipItem};
pub use date_picker::{DatePickerField, DatePickerFieldProps};
pub use datetime_model::{
    CalendarDayCell, TimeSlotOption, WeekStartDay, build_month_cells, build_time_slots,
    build_time_slots_in, days_in_month, format_date_display, format_date_display_in,
    format_month_year, format_month_year_in, format_relative_duration, format_relative_duration_in,
    format_time_display, format_year_label, format_year_label_in, month_full_label,
    month_full_label_in, month_short_label, month_short_label_in, parse_flexible_date,
    parse_flexible_time, shift_month, weekday_short_initials, weekday_short_initials_in,
};
pub use input::{InputField, InputFieldProps};
pub use multi_select::{
    MultiSelectField, MultiSelectFieldProps, MultiSelectOption, filter_multi_options,
    toggle_multi_value,
};
pub use number_input::{
    NumberInputField, NumberInputFieldProps, StepAction, clamp_and_round, format_numeric,
    parse_numeric_draft, step_numeric_value,
};
pub use password::{PasswordField, PasswordFieldProps};
#[cfg(test)]
use search_choice::{SearchCatalogue, default_search_empty_text};
pub use search_choice::{
    SearchChoiceButton, SearchChoiceButtonProps, SearchChoiceField, SearchChoiceFieldProps,
    SearchOption,
};
pub use tags_input::{TagsInputField, TagsInputFieldProps, append_tags_from_text};
pub use textarea::{TextareaField, TextareaFieldProps};
pub use time_field::{
    HourCycle, SegmentEditor, TimeField, TimeFieldProps, TimePrecision, TimeSegment,
};
pub use time_picker::{TimePickerField, TimePickerFieldProps};
#[cfg(test)]
use virtual_dropdown::{ScrollRequest, target_scroll_offset};

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RwSignal};
use zgui::vocab::Role;
use zgui::{component, include_css, view};
use zgui_ui::{ComboboxStyle, InputGroupPartStyle, SelectStyle};

const FIELD_SHEET: &str = "gds-ui-field";
const DATE_PICKER_SHEET: &str = "gds-ui-date-picker";
const TIME_PICKER_SHEET: &str = "gds-ui-time-picker";
const NUMBER_INPUT_SHEET: &str = "gds-ui-number-input";
const TIME_FIELD_SHEET: &str = "gds-ui-time-field";
const TAGS_INPUT_SHEET: &str = "gds-ui-tags-input";
const MULTI_SELECT_SHEET: &str = "gds-ui-multi-select";
const CALENDAR_PICKERS_SHEET: &str = "gds-ui-calendar-pickers";
const COMBOBOX_SHEET: &str = "zui-combobox";
const SELECT_SHEET: &str = "zui-select";
const INPUT_GROUP_PARTS_SHEET: &str = "zui-input-group-parts";

const FIELD_CSS: &str = include_css!("field.css");
const DATE_PICKER_CSS: &str = include_css!("field/date_picker.css");
const TIME_PICKER_CSS: &str = include_css!("field/time_picker.css");
const NUMBER_INPUT_CSS: &str = include_css!("field/number_input.css");
const TIME_FIELD_CSS: &str = include_css!("field/time_field.css");
const TAGS_INPUT_CSS: &str = include_css!("field/tags_input.css");
const MULTI_SELECT_CSS: &str = include_css!("field/multi_select.css");
const CALENDAR_PICKERS_CSS: &str = include_css!("field/calendar_pickers.css");

pub(crate) fn install_field_stylesheets() {
    crate::ui::styles::install_ui_stylesheets();
    if zgui::view::current_host().is_none() {
        return;
    }
    zgui::view::install_stylesheet(COMBOBOX_SHEET, ComboboxStyle::CSS);
    zgui::view::install_stylesheet(SELECT_SHEET, SelectStyle::CSS);
    zgui::view::install_stylesheet(INPUT_GROUP_PARTS_SHEET, InputGroupPartStyle::CSS);
    zgui::view::install_stylesheet(FIELD_SHEET, FIELD_CSS);
    zgui::view::install_stylesheet(DATE_PICKER_SHEET, DATE_PICKER_CSS);
    zgui::view::install_stylesheet(TIME_PICKER_SHEET, TIME_PICKER_CSS);
    zgui::view::install_stylesheet(NUMBER_INPUT_SHEET, NUMBER_INPUT_CSS);
    zgui::view::install_stylesheet(TIME_FIELD_SHEET, TIME_FIELD_CSS);
    zgui::view::install_stylesheet(TAGS_INPUT_SHEET, TAGS_INPUT_CSS);
    zgui::view::install_stylesheet(MULTI_SELECT_SHEET, MULTI_SELECT_CSS);
    zgui::view::install_stylesheet(CALENDAR_PICKERS_SHEET, CALENDAR_PICKERS_CSS);
}

fn prevent_trigger_blur(ev: &mut EventCx<'_, events::PointerDown>) {
    if ev.button == Some(PointerButton::Primary) {
        ev.prevent_default();
        ev.activate_now();
    }
}

fn clear_draft_signals(
    editing: RwSignal<bool, LocalStorage>,
    draft: RwSignal<String, LocalStorage>,
) {
    if editing.try_get_untracked() == Some(true) {
        editing.try_set(false);
    }
    if draft.try_with_untracked(|s| !s.is_empty()) == Some(true) {
        draft.try_set(String::new());
    }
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
