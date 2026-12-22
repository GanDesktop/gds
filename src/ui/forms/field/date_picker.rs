use std::cell::Cell;

use chrono::{Datelike, Duration, NaiveDate};
use zgui::geom::{DevicePx, Point};
use zgui::prelude::*;
use zgui::reactive::{
    LocalStorage, Memo, RenderEffect, RwSignal, UnsyncCallback, on_cleanup_local,
};
use zgui::view::{AttrName, ClassName, ScrollBehavior, ScrollTarget, ShowProps};
use zgui::vocab::{HasPopup, Key, NamedKey, PointerButton, Role, UiState};
use zgui::{component, view};
use zgui_ui::{
    AnchoredSurfaceProps, ButtonSize, ButtonVariant, InputGroupAddonAlign, InputGroupAddonProps,
    InputGroupProps, InputProps, OverlayState,
};
use zgui_ui_primitives::{Align, Binding, Controllable, Placement, Side};

use super::datetime_model::{
    WeekStartDay, build_month_cells, days_in_month, format_date_display, format_year_label, is_zh,
    month_full_label, month_short_label, parse_flexible_date, shift_month, weekday_short_initials,
};
use super::install_field_stylesheets;
use crate::ui::button::IconButtonProps;
use crate::ui::icon::{IconName, IconProps};
use crate::ui::support::{i18n_text_or, node_scale};

const YEAR_MENU_ROW_HEIGHT: f32 = 28.0;
const HEADER_MENU_MAX_HEIGHT: f32 = 224.0;
const HEADER_MENU_PAD_Y: f32 = 4.0;
const YEAR_RANGE_RADIUS: i32 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeaderMenu {
    Month,
    Year,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuAlign {
    Start,
    End,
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

fn attr_flag(on: bool) -> Option<String> {
    on.then(|| "true".to_owned())
}

fn menu_class(kind: HeaderMenu, align: MenuAlign) -> String {
    let k = match kind {
        HeaderMenu::Month => "month",
        HeaderMenu::Year => "year",
    };
    let a = match align {
        MenuAlign::Start => "start",
        MenuAlign::End => "end",
    };
    format!("gds-date-picker__menu gds-date-picker__menu--{k} gds-date-picker__menu--{a}")
}

#[derive(Clone, Copy)]
struct DatePickerState {
    surface: OverlayState,
    chosen: Controllable<NaiveDate>,
    today: Signal<NaiveDate, LocalStorage>,
    week_start: Signal<WeekStartDay, LocalStorage>,
    range_start: Option<Signal<Option<NaiveDate>, LocalStorage>>,
    range_end: Option<Signal<Option<NaiveDate>, LocalStorage>>,
    disabled: Signal<bool, LocalStorage>,
    open_menu: RwSignal<Option<HeaderMenu>, LocalStorage>,
    view_year: RwSignal<i32, LocalStorage>,
    view_month: RwSignal<u32, LocalStorage>,
    focused_date: RwSignal<NaiveDate, LocalStorage>,
    editing: RwSignal<bool, LocalStorage>,
    draft: RwSignal<String, LocalStorage>,
}

impl DatePickerState {
    fn new(
        value: Binding<NaiveDate>,
        on_change: Option<UnsyncCallback<NaiveDate>>,
        today: Signal<NaiveDate, LocalStorage>,
        week_start: Signal<WeekStartDay, LocalStorage>,
        range_start: Option<Signal<Option<NaiveDate>, LocalStorage>>,
        range_end: Option<Signal<Option<NaiveDate>, LocalStorage>>,
        disabled: Signal<bool, LocalStorage>,
    ) -> Self {
        let editing = RwSignal::new_local(false);
        let draft = RwSignal::new_local(String::new());
        let open_menu: RwSignal<Option<HeaderMenu>, LocalStorage> = RwSignal::new_local(None);
        let surface = OverlayState::uncontrolled(
            false,
            Some(UnsyncCallback::new(move |open: bool| {
                if !open {
                    clear_draft_signals(editing, draft);
                    if matches!(open_menu.try_get_untracked(), Some(Some(_))) {
                        open_menu.try_set(None);
                    }
                }
            })),
        );

        let chosen = Controllable::new(value, today.get_untracked(), on_change);
        let initial = chosen.get_untracked();
        let (view_year, view_month, focused_date) = (
            RwSignal::new_local(initial.year()),
            RwSignal::new_local(initial.month()),
            RwSignal::new_local(initial),
        );

        let disable_watch = RenderEffect::new(move |_| {
            if disabled.get() && surface.is_open_untracked() {
                surface.close();
            }
        });
        on_cleanup_local(move || drop(disable_watch));

        Self {
            surface,
            chosen,
            today,
            week_start,
            range_start,
            range_end,
            disabled,
            open_menu,
            view_year,
            view_month,
            focused_date,
            editing,
            draft,
        }
    }

    fn display_text(self) -> String {
        if self.editing.get() {
            self.draft.get()
        } else {
            format_date_display(self.chosen.get(), is_zh())
        }
    }

    fn clear_draft(self) {
        clear_draft_signals(self.editing, self.draft);
    }

    fn sync_view_to(self, date: NaiveDate) {
        self.view_year.set(date.year());
        self.view_month.set(date.month());
        self.focused_date.set(date);
    }

    fn open_calendar(self) {
        if self.disabled.get_untracked() {
            return;
        }
        let current = self.chosen.get_untracked();
        self.sync_view_to(current);
        self.open_menu.set(None);
        self.surface.open();
    }

    fn commit_date(self, date: NaiveDate) {
        if self.disabled.get_untracked() {
            return;
        }
        self.chosen.set(date);
        self.sync_view_to(date);
        self.clear_draft();
        self.surface.close();
    }

    fn commit_draft(self) -> bool {
        let raw = self.draft.get_untracked();
        let reference = self.chosen.get_untracked();
        if let Some(parsed) = parse_flexible_date(&raw, reference) {
            self.chosen.set(parsed);
            self.sync_view_to(parsed);
            self.clear_draft();
            true
        } else {
            self.clear_draft();
            false
        }
    }

    fn set_typed(self, text: String) {
        if self.disabled.get_untracked() {
            return;
        }
        self.draft.set(text);
        if !self.editing.get_untracked() {
            self.editing.set(true);
        }
    }

    fn move_focused_date(self, next: NaiveDate) {
        self.focused_date.set(next);
        self.view_year.set(next.year());
        self.view_month.set(next.month());
    }

    fn shift_focused_month(self, delta: i32) {
        let current = self.focused_date.get_untracked();
        let (year, month) = shift_month(current.year(), current.month(), delta);
        let day = current.day().min(days_in_month(year, month));
        if let Some(next) = NaiveDate::from_ymd_opt(year, month, day) {
            self.move_focused_date(next);
        }
    }

    fn step_month(self, delta: i32) {
        self.open_menu.set(None);
        let (year, month) = shift_month(
            self.view_year.get_untracked(),
            self.view_month.get_untracked(),
            delta,
        );
        self.view_year.set(year);
        self.view_month.set(month);
    }

    fn toggle_menu(self, menu: HeaderMenu) {
        self.open_menu
            .set((self.open_menu.get_untracked() != Some(menu)).then_some(menu));
    }

    fn set_view_ym(self, year: i32, month: u32) {
        let day = self
            .focused_date
            .get_untracked()
            .day()
            .min(days_in_month(year, month));
        self.view_year.set(year);
        self.view_month.set(month);
        if let Some(next) = NaiveDate::from_ymd_opt(year, month, day) {
            self.focused_date.set(next);
        }
        self.open_menu.set(None);
    }

    fn select_month(self, month: u32) {
        self.set_view_ym(self.view_year.get_untracked(), month);
    }

    fn select_year(self, year: i32) {
        self.set_view_ym(year, self.view_month.get_untracked());
    }

    fn range_bounds(self) -> Option<(NaiveDate, NaiveDate)> {
        let a = self.range_start?.get()?;
        let b = self.range_end?.get()?;
        Some(if a <= b { (a, b) } else { (b, a) })
    }

    fn handle_key_down(self, ev: &mut EventCx<'_, events::KeyDown>) {
        if self.disabled.get_untracked() || !ev.modifiers.is_empty() {
            return;
        }
        let open = self.surface.is_open_untracked();
        let editing = self.editing.get_untracked();
        let menu_open = self.open_menu.get_untracked().is_some();
        let Key::Named(named) = &ev.key else {
            return;
        };
        let nav_ready = open && !editing && !menu_open;
        let consumed = match named {
            NamedKey::Enter if editing => {
                self.commit_draft();
                self.surface.close();
                true
            }
            NamedKey::Enter if nav_ready => {
                self.commit_date(self.focused_date.get_untracked());
                true
            }
            NamedKey::Escape if menu_open => {
                self.open_menu.set(None);
                true
            }
            NamedKey::Escape if open || editing => {
                self.clear_draft();
                self.surface.close();
                true
            }
            NamedKey::Tab if open => {
                if editing {
                    self.commit_draft();
                }
                self.surface.close();
                false
            }
            NamedKey::ArrowDown if !open => {
                self.open_calendar();
                true
            }
            NamedKey::ArrowLeft
            | NamedKey::ArrowRight
            | NamedKey::ArrowUp
            | NamedKey::ArrowDown
                if nav_ready =>
            {
                let delta = match named {
                    NamedKey::ArrowLeft => -1,
                    NamedKey::ArrowRight => 1,
                    NamedKey::ArrowUp => -7,
                    _ => 7,
                };
                self.move_focused_date(self.focused_date.get_untracked() + Duration::days(delta));
                true
            }
            NamedKey::PageUp | NamedKey::PageDown if nav_ready => {
                self.shift_focused_month(if matches!(named, NamedKey::PageUp) {
                    -1
                } else {
                    1
                });
                true
            }
            _ => false,
        };
        if consumed {
            ev.prevent_default();
            ev.stop_propagation();
        }
    }
}

#[component]
fn DatePickerDayCell(
    state: DatePickerState,
    cells: Memo<Vec<super::datetime_model::CalendarDayCell>>,
    index: usize,
) -> impl IntoView {
    let cell = Memo::new(move |_| cells.with(|list| list.get(index).copied()));
    let attrs = Attrs::new()
        .attribute(AttrName::new("data-outside"), move || {
            attr_flag(cell.get().is_some_and(|c| !c.in_month))
        })
        .attribute(AttrName::new("data-today"), move || {
            attr_flag(cell.get().is_some_and(|c| c.date == state.today.get()))
        })
        .attribute(AttrName::new("data-selected"), move || {
            attr_flag(cell.get().is_some_and(|c| c.date == state.chosen.get()))
        })
        .attribute(AttrName::new("data-focused"), move || {
            let (focused, selected) = (state.focused_date.get(), state.chosen.get());
            attr_flag(
                cell.get()
                    .is_some_and(|c| c.date == focused && c.date != selected),
            )
        })
        .attribute(AttrName::new("data-in-range"), move || {
            let (start, end) = state.range_bounds()?;
            attr_flag(cell.get().is_some_and(|c| c.date >= start && c.date <= end))
        })
        .attribute(AttrName::new("data-range-edge"), move || {
            let (start, end) = state.range_bounds()?;
            attr_flag(cell.get().is_some_and(|c| c.date == start || c.date == end))
        })
        .state(UiState::CHECKED, move || {
            let selected = state.chosen.get();
            cell.get().is_some_and(|c| c.date == selected)
        })
        .a11y_from(
            A11yBinding::new(Role::Button)
                .label(move || {
                    cell.get()
                        .map_or_else(String::new, |c| format_date_display(c.date, is_zh()))
                })
                .selected(move || {
                    let selected = state.chosen.get();
                    cell.get().is_some_and(|c| c.date == selected)
                }),
        );
    view! {
        control(
            class = "gds-date-picker__day",
            on:pointer_down = prevent_trigger_blur,
            on:click = move |_| {
                if let Some(c) = cell.get_untracked() {
                    state.commit_date(c.date);
                }
            },
            {..attrs}
        ) {
            {move || cell.get().map_or_else(String::new, |c| c.date.day().to_string())}
        }
    }
}

#[component]
fn DatePickerDayGrid(state: DatePickerState) -> impl IntoView {
    let cells = Memo::new(move |_| {
        build_month_cells(
            state.view_year.get(),
            state.view_month.get(),
            state.week_start.get(),
        )
    });
    let headers =
        Signal::derive_local(move || weekday_short_initials(state.week_start.get(), is_zh()));

    view! {
        box(class = "gds-date-picker__weekdays", a11y:hidden = true) {
            for idx in move || 0..7_usize, key = |i: &usize| *i {
                text(class = "gds-date-picker__weekday") {
                    {move || headers.get()[idx]}
                }
            }
        }
        box(class = "gds-date-picker__days") {
            for index in move || 0..42_usize, key = |i: &usize| *i {
                DatePickerDayCell(state = state, cells = cells, index = index)
            }
        }
    }
}

#[component]
fn DropdownMenuItem(
    selected: Signal<bool, LocalStorage>,
    label: Signal<String, LocalStorage>,
    on_pick: UnsyncCallback<()>,
) -> impl IntoView {
    let attrs = Attrs::new()
        .class_toggle(ClassName::new("zui-select__item"), true)
        .class_toggle(ClassName::new("gds-date-picker__menu-item"), true)
        .attribute(AttrName::new("data-state"), move || {
            let name = if selected.get() {
                "checked"
            } else {
                "unchecked"
            };
            Some(name.to_owned())
        })
        .state(UiState::CHECKED, move || selected.get())
        .a11y_from(
            A11yBinding::new(Role::ListBoxOption)
                .label(move || label.get())
                .selected(move || selected.get()),
        );
    view! {
        box(
            on:pointer_down = prevent_trigger_blur,
            on:click = move |_| on_pick.run(()),
            {..attrs}
        ) {
            box(class = "gds-date-picker__menu-check") {
                Show(when = move || selected.get(), fallback = || ()) {
                    Icon(name = IconName::Check, size = 12.0)
                }
            }
            text(class = "gds-date-picker__menu-label") { {move || label.get()} }
        }
    }
}

#[component]
fn YearMenuList(state: DatePickerState, align: MenuAlign) -> impl IntoView {
    let year_scroll = NodeRef::new();
    let scroll_pos = year_scroll.observe_scroll();
    let anchor_year = state.view_year.get_untracked();
    let today_year = state.today.get_untracked().year();
    let start_year = today_year.min(anchor_year) - YEAR_RANGE_RADIUS;
    let end_year = today_year.max(anchor_year) + YEAR_RANGE_RADIUS;
    let did_scroll = Cell::new(false);

    let scroll_effect = RenderEffect::new(move |_| {
        if did_scroll.get() || year_scroll.get().is_none() {
            return;
        }
        let pos = scroll_pos.get();
        let scale = node_scale(&year_scroll);
        let measured_port = pos.scrollport.height.0 / scale;
        let port_h = if measured_port > 0.0 {
            measured_port
        } else {
            HEADER_MENU_MAX_HEIGHT
        };
        let idx = (anchor_year - start_year).max(0) as f32;
        let row_top = HEADER_MENU_PAD_Y + idx * YEAR_MENU_ROW_HEIGHT;
        let target_y = (row_top - (port_h - YEAR_MENU_ROW_HEIGHT) * 0.5).max(0.0);
        year_scroll.scroll_to(
            ScrollTarget::Offset(Point::new(DevicePx(0.0), DevicePx(target_y * scale))),
            ScrollBehavior::Instant,
        );
        if measured_port > 0.0 {
            did_scroll.set(true);
        }
    });
    on_cleanup_local(move || drop(scroll_effect));

    view! {
        scroll(
            node_ref = year_scroll,
            class = menu_class(HeaderMenu::Year, align),
            a11y:role = Role::ListBox,
        ) {
            column(class = "gds-date-picker__menu-items") {
                for year in move || start_year..=end_year, key = |y: &i32| *y {
                    DropdownMenuItem(
                        selected = Signal::derive_local(move || state.view_year.get() == year),
                        label = Signal::derive_local(move || format_year_label(year, is_zh())),
                        on_pick = UnsyncCallback::new(move |()| state.select_year(year)),
                    )
                }
            }
        }
    }
}

#[component]
fn HeaderDropdown(state: DatePickerState, kind: HeaderMenu, align: MenuAlign) -> impl IntoView {
    let is_open = move || state.open_menu.get() == Some(kind);
    let trigger_attrs =
        Attrs::new()
            .attribute(AttrName::new("data-open"), move || attr_flag(is_open()))
            .a11y_from(A11yBinding::new(Role::Button).expanded(is_open).label(
                move || match kind {
                    HeaderMenu::Month => format!(
                        "{} ({})",
                        i18n_text_or("form-date-pick-month", "Choose month"),
                        month_full_label(state.view_month.get(), is_zh())
                    ),
                    HeaderMenu::Year => format!(
                        "{} ({})",
                        i18n_text_or("form-date-pick-year", "Choose year"),
                        format_year_label(state.view_year.get(), is_zh())
                    ),
                },
            ));
    view! {
        box(class = "gds-date-picker__select-wrap") {
            control(
                class = "gds-date-picker__select-trigger",
                on:pointer_down = prevent_trigger_blur,
                on:click = move |_| state.toggle_menu(kind),
                {..trigger_attrs}
            ) {
                text(class = "gds-date-picker__select-label") {
                    {move || match kind {
                        HeaderMenu::Month => month_short_label(state.view_month.get(), is_zh()).to_owned(),
                        HeaderMenu::Year => format_year_label(state.view_year.get(), is_zh()),
                    }}
                }
                Icon(name = IconName::ChevronDown, size = 12.0)
            }
            Show(when = is_open, fallback = || ()) {
                {match kind {
                    HeaderMenu::Month => AnyView::new(view! {
                        scroll(class = menu_class(HeaderMenu::Month, align), a11y:role = Role::ListBox) {
                            column(class = "gds-date-picker__menu-items") {
                                for month in move || 1..=12_u32, key = |m: &u32| *m {
                                    DropdownMenuItem(
                                        selected = Signal::derive_local(move || state.view_month.get() == month),
                                        label = Signal::derive_local(move || month_full_label(month, is_zh()).to_owned()),
                                        on_pick = UnsyncCallback::new(move |()| state.select_month(month)),
                                    )
                                }
                            }
                        }
                    }),
                    HeaderMenu::Year => AnyView::new(view! { YearMenuList(state = state, align = align) }),
                }}
            }
        }
    }
}

#[component]
fn DatePickerPopup(state: DatePickerState) -> impl IntoView {
    let prev_label =
        Signal::derive_local(|| i18n_text_or("form-date-prev-month", "Previous month"));
    let next_label = Signal::derive_local(|| i18n_text_or("form-date-next-month", "Next month"));
    let today_label = Signal::derive_local(|| i18n_text_or("form-date-today", "Today"));

    view! {
        row(class = "gds-date-picker__header") {
            IconButton(
                icon = IconName::ArrowLeft,
                label = prev_label,
                variant = ButtonVariant::Ghost,
                size = ButtonSize::IconSm,
                tooltip = false,
                on:pointer_down = prevent_trigger_blur,
                on:click = move |_| state.step_month(-1),
            )
            row(class = "gds-date-picker__dropdowns") {
                {move || {
                    let (first, second) = if is_zh() {
                        (HeaderMenu::Year, HeaderMenu::Month)
                    } else {
                        (HeaderMenu::Month, HeaderMenu::Year)
                    };
                    view! {
                        HeaderDropdown(state = state, kind = first, align = MenuAlign::Start)
                        HeaderDropdown(state = state, kind = second, align = MenuAlign::End)
                    }
                }}
            }
            IconButton(
                icon = IconName::ArrowRight,
                label = next_label,
                variant = ButtonVariant::Ghost,
                size = ButtonSize::IconSm,
                tooltip = false,
                on:pointer_down = prevent_trigger_blur,
                on:click = move |_| state.step_month(1),
            )
        }
        DatePickerDayGrid(state = state)
        row(class = "gds-date-picker__footer") {
            control(
                class = "gds-date-picker__today",
                a11y:role = Role::Button,
                a11y:label = move || today_label.get(),
                on:pointer_down = prevent_trigger_blur,
                on:click = move |_| state.commit_date(state.today.get_untracked()),
            ) {
                {move || today_label.get()}
            }
        }
        Show(when = move || state.open_menu.get().is_some(), fallback = || ()) {
            box(
                class = "gds-date-picker__menu-backdrop",
                a11y:hidden = true,
                on:pointer_down = prevent_trigger_blur,
                on:click = move |_| state.open_menu.set(None),
            ) {}
        }
    }
}

/// Editable date input with a floating calendar popover featuring direct month/year dropdowns,
/// flexible natural parsing, keyboard navigation, and optional range highlighting.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn DatePickerField(
    #[prop(into)] value: Binding<NaiveDate>,
    #[prop(optional)] on_change: Option<UnsyncCallback<NaiveDate>>,
    #[prop(into, optional)] today: Option<Signal<NaiveDate, LocalStorage>>,
    #[prop(into, default = Signal::stored_local(WeekStartDay::Monday))] week_start: Signal<
        WeekStartDay,
        LocalStorage,
    >,
    #[prop(into, optional)] range_start: Option<Signal<Option<NaiveDate>, LocalStorage>>,
    #[prop(into, optional)] range_end: Option<Signal<Option<NaiveDate>, LocalStorage>>,
    #[prop(default = false)] compact: bool,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_field_stylesheets();
    let today = today.unwrap_or_else(|| Signal::stored_local(chrono::Local::now().date_naive()));
    let state = DatePickerState::new(
        value,
        on_change,
        today,
        week_start,
        range_start,
        range_end,
        disabled,
    );
    let surface = state.surface.provide();
    crate::app::ui::register_transient_overlay(surface);
    let trigger = surface.trigger();

    let typed = Binding::controlled(
        Signal::derive_local(move || state.display_text()),
        move |text: String| state.set_typed(text),
    );
    let label_signal =
        label.unwrap_or_else(|| Signal::derive_local(|| i18n_text_or("form-date-label", "Date")));

    let own_group = Attrs::new()
        .attribute(
            AttrName::new("data-compact"),
            compact.then(|| "true".to_owned()),
        )
        .attribute(AttrName::new("data-disabled"), move || {
            disabled.get().then(|| "true".to_owned())
        });
    let own_input = Attrs::new()
        .class_toggle(ClassName::new("zui-input-group__field"), true)
        .class_toggle(ClassName::new("gds-date-picker-field__input"), true)
        .attribute(AttrName::new("data-state"), move || {
            Some(surface.state_name().to_owned())
        })
        .a11y_from(
            A11yBinding::new(Role::ComboBox)
                .has_popup(HasPopup::Dialog)
                .expanded(move || surface.is_open())
                .controls(surface.content())
                .label(move || label_signal.get())
                .value(move || zgui::vocab::SharedString::from(state.display_text())),
        );

    let on_pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
        if ev.button == Some(PointerButton::Primary) && !surface.is_open_untracked() {
            state.open_calendar();
        }
    };
    let on_click = move |_: &mut EventCx<'_, events::Click>| {
        if !surface.is_open_untracked() {
            state.open_calendar();
        }
    };
    let on_key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
        state.handle_key_down(ev);
    };
    let on_focus_out = move |_: &mut EventCx<'_, events::FocusOut>| {
        if state.editing.get_untracked() {
            state.commit_draft();
        }
    };

    let input_group = view! {
        InputGroup(
            disabled = disabled,
            class = "gds-date-picker-field",
            class = class,
            {..own_group},
        ) {
            InputGroupAddon(
                align = InputGroupAddonAlign::InlineStart,
                class = "gds-date-picker-field__lead",
                a11y:hidden = true,
            ) {
                Icon(name = IconName::Calendar, size = 14.0)
            }
            Input(
                node_ref = trigger,
                value = typed,
                disabled = disabled,
                on:pointer_down = on_pointer_down,
                on:click = on_click,
                on:key_down = on_key_down,
                on:focus_out = on_focus_out,
                {..own_input},
                {..attrs},
            ) {}
            InputGroupAddon(
                align = InputGroupAddonAlign::InlineEnd,
                class = "gds-date-picker-field__trail",
                a11y:hidden = true,
                on:pointer_down = prevent_trigger_blur,
                on:click = move |_| {
                    if surface.is_open_untracked() {
                        state.surface.close();
                    } else {
                        state.open_calendar();
                    }
                },
            ) {
                Icon(name = IconName::ChevronDown, size = 14.0)
            }
        }
    };

    let popup = view! {
        AnchoredSurface(
            state = surface,
            placement = {Placement::new(Side::Bottom, Align::Start)},
            offset = 4.0,
            role = {Role::Dialog},
            dismiss_on_outside_press = {true},
            dismiss_on_escape = {Signal::derive_local(move || state.open_menu.get().is_none())},
            class = "gds-date-picker-popup",
        ) {
            DatePickerPopup(state = state)
        }
    };

    (input_group.into_view(), popup.into_view())
}
