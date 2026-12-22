//! Standalone [`MiniCalendar`], [`MonthPicker`], [`YearPicker`], and combined [`DateTimePickerField`].

use std::collections::HashSet;

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, UnsyncCallback};
use zgui::vocab::{Key, NamedKey, Role};
use zgui::{component, view};
use zgui_ui_primitives::{Binding, Controllable};

use super::date_picker::DatePickerFieldProps;
use super::datetime_model::{
    WeekStartDay, build_month_cells, format_date_display, format_month_year, format_year_label,
    is_zh, month_full_label, month_short_label, shift_month, weekday_short_initials,
};
use super::install_field_stylesheets;
use super::time_field::{HourCycle, TimeFieldProps, TimePrecision};
use crate::ui::button::{ButtonSize, IconButtonProps};
use crate::ui::icon::IconName;
use crate::ui::support::i18n_text_or;

/// Returns the 12 `(year, month)` cells displayed in [`MonthPicker`].
#[must_use]
pub fn month_grid_cells(year: i32) -> Vec<(i32, u32)> {
    (1..=12).map(|month| (year, month)).collect()
}

/// Returns the 12 consecutive years starting at `decade_start` displayed in [`YearPicker`].
#[must_use]
pub fn decade_grid_years(decade_start: i32) -> Vec<i32> {
    (0..12).map(|offset| decade_start + offset).collect()
}

/// Standalone interactive 6×7 calendar month grid supporting week numbers, busy dots, and week selection.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn MiniCalendar(
    #[prop(into, optional)] selected: Option<Signal<Option<NaiveDate>, LocalStorage>>,
    #[prop(into, optional)] view_month: Binding<NaiveDate>,
    #[prop(into, optional)] today: Option<Signal<NaiveDate, LocalStorage>>,
    #[prop(into, default = Signal::stored_local(WeekStartDay::Monday))] week_start: Signal<
        WeekStartDay,
        LocalStorage,
    >,
    #[prop(default = false)] show_week_numbers: bool,
    #[prop(default = false)] week_mode: bool,
    #[prop(into, default = Signal::stored_local(HashSet::new()))] marked_dates: Signal<
        HashSet<NaiveDate>,
        LocalStorage,
    >,
    #[prop(optional)] on_select: Option<UnsyncCallback<NaiveDate>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_field_stylesheets();
    let today_sig =
        today.unwrap_or_else(|| Signal::stored_local(chrono::Local::now().date_naive()));
    let initial_month = today_sig
        .get_untracked()
        .with_day(1)
        .unwrap_or_else(|| today_sig.get_untracked());
    let month_ctrl = Controllable::new(view_month, initial_month, None);

    let step_month = move |delta: i32| {
        let cur = month_ctrl.get_untracked();
        let (ny, nm) = shift_month(cur.year(), cur.month(), delta);
        if let Some(next) = NaiveDate::from_ymd_opt(ny, nm, 1) {
            month_ctrl.set(next);
        }
    };

    let prev_lbl = Signal::derive_local(|| i18n_text_or("calendar-prev-month", "Previous month"));
    let next_lbl = Signal::derive_local(|| i18n_text_or("calendar-next-month", "Next month"));

    view! {
        column(class = "gds-mini-cal", class = class, {..attrs}) {
            row(class = "gds-period-picker__head") {
                text(class = "gds-period-picker__title") {
                    {move || {
                        let cur = month_ctrl.get();
                        format_month_year(cur.year(), cur.month(), is_zh())
                    }}
                }
                row(class = "gds-period-picker__nav") {
                    IconButton(
                        icon = IconName::ArrowLeft,
                        size = ButtonSize::IconXs,
                        label = prev_lbl,
                        on:click = move |_| step_month(-1),
                    )
                    IconButton(
                        icon = IconName::ArrowRight,
                        size = ButtonSize::IconXs,
                        label = next_lbl,
                        on:click = move |_| step_month(1),
                    )
                }
            }
            row(class = "gds-mini-cal__dows") {
                {show_week_numbers.then(|| AnyView::new(view! {
                    box(class = "gds-mini-cal__wk-col", a11y:hidden = true) {}
                }))}
                {move || {
                    weekday_short_initials(week_start.get(), is_zh())
                        .into_iter()
                        .map(|lbl| AnyView::new(view! {
                            text(class = "gds-mini-cal__dow") { {lbl} }
                        }))
                        .collect::<Vec<_>>()
                }}
            }
            column(class = "gds-mini-cal__grid") {
                {move || {
                    let cur = month_ctrl.get();
                    let ws = week_start.get();
                    let cells = build_month_cells(cur.year(), cur.month(), ws);
                    let today_val = today_sig.get();
                    let sel_val = selected.and_then(|s| s.get());
                    let marked = marked_dates.get();
                    let zh = is_zh();

                    cells
                        .chunks(7)
                        .map(|week| {
                            let wk_num = week.first().map_or(1, |c| c.date.iso_week().week());
                            let week_selected = week_mode
                                && sel_val.is_some_and(|s| week.iter().any(|c| c.date == s));
                            let day_views: Vec<AnyView> = week
                                .iter()
                                .map(|cell| {
                                    let d = cell.date;
                                    let is_today = d == today_val;
                                    let is_sel = sel_val == Some(d);
                                    let has_dot = marked.contains(&d);
                                    let a11y_lbl = format_date_display(d, zh);
                                    AnyView::new(view! {
                                        control(
                                            class = "gds-mini-cal__day",
                                            tabindex = Focus::Sequential,
                                            attr:data-outside = (!cell.in_month).then(|| "true".to_owned()),
                                            attr:data-today = is_today.then(|| "true".to_owned()),
                                            attr:data-selected = is_sel.then(|| "true".to_owned()),
                                            a11y:role = Role::Button,
                                            a11y:label = a11y_lbl,
                                            on:click = move |_| {
                                                if let Some(cb) = on_select {
                                                    cb.run(d);
                                                }
                                            },
                                            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                                                if matches!(ev.key, Key::Named(NamedKey::Enter | NamedKey::Space)) {
                                                    ev.prevent_default();
                                                    ev.stop_propagation();
                                                    if let Some(cb) = on_select {
                                                        cb.run(d);
                                                    }
                                                }
                                            },
                                        ) {
                                            text(class = "gds-mini-cal__day-num") { {d.day().to_string()} }
                                            {has_dot.then(|| AnyView::new(view! {
                                                box(class = "gds-mini-cal__dot", a11y:hidden = true) {}
                                            }))}
                                        }
                                    })
                                })
                                .collect();
                            AnyView::new(view! {
                                row(
                                    class = "gds-mini-cal__week",
                                    attr:data-week-selected = week_selected.then(|| "true".to_owned()),
                                ) {
                                    {show_week_numbers.then(|| AnyView::new(view! {
                                        text(class = "gds-mini-cal__wk-num") { {format!("{wk_num:02}")} }
                                    }))}
                                    {day_views}
                                }
                            })
                        })
                        .collect::<Vec<_>>()
                }}
            }
        }
    }
}

/// Interactive 3×4 twelve-month selector with year navigation (Mantine `MonthPicker` / GPUI Kit).
#[allow(clippy::too_many_arguments)]
#[component]
pub fn MonthPicker(
    #[prop(into, optional)] year: Binding<i32>,
    #[prop(into, optional)] selected: Option<Signal<Option<(i32, u32)>, LocalStorage>>,
    #[prop(into, optional)] today: Option<Signal<NaiveDate, LocalStorage>>,
    #[prop(optional)] on_select: Option<UnsyncCallback<(i32, u32)>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_field_stylesheets();
    let today_sig =
        today.unwrap_or_else(|| Signal::stored_local(chrono::Local::now().date_naive()));
    let year_ctrl = Controllable::new(year, today_sig.get_untracked().year(), None);

    let prev_lbl = Signal::derive_local(|| i18n_text_or("calendar-prev-year", "Previous year"));
    let next_lbl = Signal::derive_local(|| i18n_text_or("calendar-next-year", "Next year"));

    view! {
        column(class = "gds-period-picker", class = class, {..attrs}) {
            row(class = "gds-period-picker__head") {
                text(class = "gds-period-picker__title") {
                    {move || format_year_label(year_ctrl.get(), is_zh())}
                }
                row(class = "gds-period-picker__nav") {
                    IconButton(
                        icon = IconName::ArrowLeft,
                        size = ButtonSize::IconXs,
                        label = prev_lbl,
                        on:click = move |_| year_ctrl.set(year_ctrl.get_untracked() - 1),
                    )
                    IconButton(
                        icon = IconName::ArrowRight,
                        size = ButtonSize::IconXs,
                        label = next_lbl,
                        on:click = move |_| year_ctrl.set(year_ctrl.get_untracked() + 1),
                    )
                }
            }
            column(class = "gds-period-picker__grid") {
                {move || {
                    let yr = year_ctrl.get();
                    let today_d = today_sig.get();
                    let sel = selected.and_then(|s| s.get());
                    let zh = is_zh();
                    month_grid_cells(yr)
                        .chunks(4)
                        .map(|row_cells| {
                            let views: Vec<AnyView> = row_cells
                                .iter()
                                .map(|&(y, m)| {
                                    let is_today = y == today_d.year() && m == today_d.month();
                                    let is_sel = sel == Some((y, m));
                                    let short_lbl = month_short_label(m, zh).to_owned();
                                    let a11y_lbl = format!(
                                        "{} {}",
                                        month_full_label(m, zh),
                                        format_year_label(y, zh)
                                    );
                                    AnyView::new(view! {
                                        control(
                                            class = "gds-period-picker__cell",
                                            tabindex = Focus::Sequential,
                                            attr:data-today = is_today.then(|| "true".to_owned()),
                                            attr:data-selected = is_sel.then(|| "true".to_owned()),
                                            a11y:role = Role::Button,
                                            a11y:label = a11y_lbl,
                                            on:click = move |_| {
                                                if let Some(cb) = on_select {
                                                    cb.run((y, m));
                                                }
                                            },
                                            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                                                if matches!(ev.key, Key::Named(NamedKey::Enter | NamedKey::Space)) {
                                                    ev.prevent_default();
                                                    ev.stop_propagation();
                                                    if let Some(cb) = on_select {
                                                        cb.run((y, m));
                                                    }
                                                }
                                            },
                                        ) {
                                            text(class = "gds-period-picker__cell-text") { {short_lbl} }
                                        }
                                    })
                                })
                                .collect();
                            AnyView::new(view! { row(class = "gds-period-picker__row") { {views} } })
                        })
                        .collect::<Vec<_>>()
                }}
            }
        }
    }
}

/// Interactive 3×4 twelve-year decade selector with decade navigation (Mantine `YearPicker`).
#[allow(clippy::too_many_arguments)]
#[component]
pub fn YearPicker(
    #[prop(into, optional)] decade_start: Binding<i32>,
    #[prop(into, optional)] selected: Option<Signal<Option<i32>, LocalStorage>>,
    #[prop(into, optional)] today_year: Option<Signal<i32, LocalStorage>>,
    #[prop(optional)] on_select: Option<UnsyncCallback<i32>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_field_stylesheets();
    let current_year = today_year
        .unwrap_or_else(|| Signal::stored_local(chrono::Local::now().date_naive().year()));
    let base_ctrl = Controllable::new(decade_start, current_year.get_untracked() - 5, None);

    let prev_lbl = Signal::derive_local(|| i18n_text_or("calendar-prev-decade", "Previous decade"));
    let next_lbl = Signal::derive_local(|| i18n_text_or("calendar-next-decade", "Next decade"));

    view! {
        column(class = "gds-period-picker", class = class, {..attrs}) {
            row(class = "gds-period-picker__head") {
                text(class = "gds-period-picker__title") {
                    {move || {
                        let start = base_ctrl.get();
                        format!("{start} – {}", start + 11)
                    }}
                }
                row(class = "gds-period-picker__nav") {
                    IconButton(
                        icon = IconName::ArrowLeft,
                        size = ButtonSize::IconXs,
                        label = prev_lbl,
                        on:click = move |_| base_ctrl.set(base_ctrl.get_untracked() - 12),
                    )
                    IconButton(
                        icon = IconName::ArrowRight,
                        size = ButtonSize::IconXs,
                        label = next_lbl,
                        on:click = move |_| base_ctrl.set(base_ctrl.get_untracked() + 12),
                    )
                }
            }
            column(class = "gds-period-picker__grid") {
                {move || {
                    let start = base_ctrl.get();
                    let today_yr = current_year.get();
                    let sel = selected.and_then(|s| s.get());
                    let zh = is_zh();
                    decade_grid_years(start)
                        .chunks(4)
                        .map(|row_years| {
                            let views: Vec<AnyView> = row_years
                                .iter()
                                .map(|&yr| {
                                    let is_today = yr == today_yr;
                                    let is_sel = sel == Some(yr);
                                    let a11y_lbl = format_year_label(yr, zh);
                                    AnyView::new(view! {
                                        control(
                                            class = "gds-period-picker__cell",
                                            tabindex = Focus::Sequential,
                                            attr:data-today = is_today.then(|| "true".to_owned()),
                                            attr:data-selected = is_sel.then(|| "true".to_owned()),
                                            a11y:role = Role::Button,
                                            a11y:label = a11y_lbl,
                                            on:click = move |_| {
                                                if let Some(cb) = on_select {
                                                    cb.run(yr);
                                                }
                                            },
                                            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                                                if matches!(ev.key, Key::Named(NamedKey::Enter | NamedKey::Space)) {
                                                    ev.prevent_default();
                                                    ev.stop_propagation();
                                                    if let Some(cb) = on_select {
                                                        cb.run(yr);
                                                    }
                                                }
                                            },
                                        ) {
                                            text(class = "gds-period-picker__cell-text") { {yr.to_string()} }
                                        }
                                    })
                                })
                                .collect();
                            AnyView::new(view! { row(class = "gds-period-picker__row") { {views} } })
                        })
                        .collect::<Vec<_>>()
                }}
            }
        }
    }
}

/// Unified Date + Time input pairing [`DatePickerField`] with a segmented [`TimeField`] over one `NaiveDateTime`.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn DateTimePickerField(
    #[prop(into)] value: Binding<NaiveDateTime>,
    #[prop(optional)] on_change: Option<UnsyncCallback<NaiveDateTime>>,
    #[prop(default = HourCycle::H23)] hour_cycle: HourCycle,
    #[prop(default = TimePrecision::Minute)] precision: TimePrecision,
    #[prop(into, default = Signal::stored_local(WeekStartDay::Monday))] week_start: Signal<
        WeekStartDay,
        LocalStorage,
    >,
    #[prop(default = false)] compact: bool,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_field_stylesheets();
    let fallback = chrono::Local::now().naive_local();
    let held = Controllable::new(value, fallback, on_change);

    let date_bind = Binding::controlled(
        Signal::derive_local(move || held.get().date()),
        move |next_date: NaiveDate| {
            let cur_time = held.get_untracked().time();
            held.set(NaiveDateTime::new(next_date, cur_time));
        },
    );
    let time_bind = Binding::controlled(
        Signal::derive_local(move || held.get().time()),
        move |next_time: NaiveTime| {
            let cur_date = held.get_untracked().date();
            held.set(NaiveDateTime::new(cur_date, next_time));
        },
    );

    view! {
        row(class = "gds-datetime-picker", class = class, {..attrs}) {
            box(class = "gds-datetime-picker__date") {
                DatePickerField(
                    value = date_bind,
                    week_start = week_start,
                    compact = compact,
                    disabled = disabled,
                    label = label,
                )
            }
            box(class = "gds-datetime-picker__time") {
                TimeField(
                    value = time_bind,
                    hour_cycle = hour_cycle,
                    precision = precision,
                    compact = compact,
                    disabled = disabled,
                    label = label,
                )
            }
        }
    }
}
