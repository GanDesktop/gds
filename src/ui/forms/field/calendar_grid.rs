//! Shared 6×7 calendar month grid used by [`super::DatePickerField`] and [`super::MiniCalendar`].

use std::collections::HashSet;

use chrono::{Datelike, NaiveDate};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Memo, Signal, UnsyncCallback};
use zgui::view::{AttrName, Either, ShowProps};
use zgui::vocab::{Key, Modifiers, NamedKey, Role, UiState};
use zgui::{component, view};

use super::datetime_model::{
    CalendarDayCell, WeekStartDay, build_month_cells, format_date_display, is_zh,
    weekday_short_initials,
};
use super::prevent_trigger_blur;
use crate::ui::shortcut::Shortcut;

pub(super) fn attr_flag(on: bool) -> Option<String> {
    on.then(|| "true".to_owned())
}

pub(super) fn is_activate_key(ev: &EventCx<'_, events::KeyDown>) -> bool {
    Shortcut::new(Key::Named(NamedKey::Enter), Modifiers::NONE).matches_event(ev, ev.modifiers)
        || Shortcut::new(Key::Named(NamedKey::Space), Modifiers::NONE)
            .matches_event(ev, ev.modifiers)
}

/// Visual and interaction presentation of a 6×7 [`CalendarMonthGrid`].
#[derive(Clone, Copy)]
pub(super) enum CalendarGridVariant {
    /// Flat 7-column CSS grid inside [`super::DatePickerField`], keeping focus on the input trigger.
    Popup {
        focused_date: Signal<NaiveDate, LocalStorage>,
        range_bounds: Signal<Option<(NaiveDate, NaiveDate)>, LocalStorage>,
    },
    /// Standalone week-grouped grid inside [`super::MiniCalendar`] with focusable day cells,
    /// optional week numbers, week selection highlight, and busy indicator dots.
    Standalone {
        show_week_numbers: bool,
        week_mode: bool,
        marked_dates: Signal<HashSet<NaiveDate>, LocalStorage>,
    },
}

#[allow(clippy::too_many_arguments)]
#[component]
fn CalendarDayCellView(
    cells: Memo<Vec<CalendarDayCell>>,
    index: usize,
    today: Signal<NaiveDate, LocalStorage>,
    selected: Signal<Option<NaiveDate>, LocalStorage>,
    variant: CalendarGridVariant,
    #[prop(optional)] on_select: Option<UnsyncCallback<NaiveDate>>,
) -> impl IntoView {
    let cell = Memo::new(move |_| cells.with(|list| list.get(index).copied()));
    let is_selected = Memo::new(move |_| {
        let sel = selected.get();
        cell.get().is_some_and(|c| sel == Some(c.date))
    });

    let base_attrs = Attrs::new()
        .attribute(AttrName::new("data-outside"), move || {
            attr_flag(cell.get().is_some_and(|c| !c.in_month))
        })
        .attribute(AttrName::new("data-today"), move || {
            attr_flag(cell.get().is_some_and(|c| c.date == today.get()))
        })
        .attribute(AttrName::new("data-selected"), move || {
            attr_flag(is_selected.get())
        })
        .a11y_from(
            A11yBinding::new(Role::Button)
                .label(move || {
                    cell.get()
                        .map_or_else(String::new, |c| format_date_display(c.date, is_zh()))
                })
                .selected(move || is_selected.get()),
        );

    let pick_day = move || {
        if let Some(c) = cell.get_untracked()
            && let Some(cb) = on_select
        {
            cb.run(c.date);
        }
    };

    match variant {
        CalendarGridVariant::Popup {
            focused_date,
            range_bounds,
        } => {
            let popup_attrs = base_attrs
                .attribute(AttrName::new("data-focused"), move || {
                    let focused = focused_date.get();
                    attr_flag(
                        cell.get()
                            .is_some_and(|c| c.date == focused && !is_selected.get()),
                    )
                })
                .attribute(AttrName::new("data-in-range"), move || {
                    let (start, end) = range_bounds.get()?;
                    attr_flag(cell.get().is_some_and(|c| c.date >= start && c.date <= end))
                })
                .attribute(AttrName::new("data-range-edge"), move || {
                    let (start, end) = range_bounds.get()?;
                    attr_flag(cell.get().is_some_and(|c| c.date == start || c.date == end))
                })
                .state(UiState::CHECKED, move || is_selected.get());
            Either::Left(view! {
                control(
                    class = "gds-date-picker__day",
                    on:pointer_down = prevent_trigger_blur,
                    on:click = move |_| pick_day(),
                    {..popup_attrs}
                ) {
                    {move || cell.get().map_or_else(String::new, |c| c.date.day().to_string())}
                }
            })
        }
        CalendarGridVariant::Standalone { marked_dates, .. } => {
            let has_dot = Memo::new(move |_| {
                cell.get()
                    .is_some_and(|c| marked_dates.with(|set| set.contains(&c.date)))
            });
            Either::Right(view! {
                control(
                    class = "gds-mini-cal__day",
                    tabindex = Focus::Sequential,
                    on:click = move |_| pick_day(),
                    on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                        if is_activate_key(ev) {
                            ev.prevent_default();
                            ev.stop_propagation();
                            pick_day();
                        }
                    },
                    {..base_attrs}
                ) {
                    text(class = "gds-mini-cal__day-num") {
                        {move || cell.get().map_or_else(String::new, |c| c.date.day().to_string())}
                    }
                    Show(when = move || has_dot.get(), fallback = || ()) {
                        box(class = "gds-mini-cal__dot", a11y:hidden = true) {}
                    }
                }
            })
        }
    }
}

/// Shared 6×7 calendar month header and day grid parameterized by [`CalendarGridVariant`].
#[allow(clippy::too_many_arguments)]
#[component]
pub(super) fn CalendarMonthGrid(
    year: Signal<i32, LocalStorage>,
    month: Signal<u32, LocalStorage>,
    week_start: Signal<WeekStartDay, LocalStorage>,
    today: Signal<NaiveDate, LocalStorage>,
    selected: Signal<Option<NaiveDate>, LocalStorage>,
    variant: CalendarGridVariant,
    #[prop(optional)] on_select: Option<UnsyncCallback<NaiveDate>>,
) -> impl IntoView {
    let cells = Memo::new(move |_| build_month_cells(year.get(), month.get(), week_start.get()));
    let headers = Signal::derive_local(move || weekday_short_initials(week_start.get(), is_zh()));

    match variant {
        CalendarGridVariant::Popup { .. } => Either::Left(view! {
            box(class = "gds-date-picker__weekdays", a11y:hidden = true) {
                for idx in move || 0..7_usize, key = |i: &usize| *i {
                    text(class = "gds-date-picker__weekday") {
                        {move || headers.get()[idx]}
                    }
                }
            }
            box(class = "gds-date-picker__days") {
                for index in move || 0..42_usize, key = |i: &usize| *i {
                    CalendarDayCellView(
                        cells = cells,
                        index = index,
                        today = today,
                        selected = selected,
                        variant = variant,
                        on_select = on_select,
                    )
                }
            }
        }),
        CalendarGridVariant::Standalone {
            show_week_numbers,
            week_mode,
            ..
        } => Either::Right(view! {
            row(class = "gds-mini-cal__dows") {
                {show_week_numbers.then(|| AnyView::new(view! {
                    box(class = "gds-mini-cal__wk-col", a11y:hidden = true) {}
                }))}
                for idx in move || 0..7_usize, key = |i: &usize| *i {
                    text(class = "gds-mini-cal__dow") {
                        {move || headers.get()[idx]}
                    }
                }
            }
            column(class = "gds-mini-cal__grid") {
                for week_idx in move || 0..6_usize, key = |w: &usize| *w {
                    {{
                        let start = week_idx * 7;
                        let week_selected = move || {
                            if !week_mode {
                                return None;
                            }
                            let sel = selected.get()?;
                            let active = cells.with(|list| {
                                list.get(start..start + 7)
                                    .is_some_and(|wk| wk.iter().any(|c| c.date == sel))
                            });
                            attr_flag(active)
                        };
                        AnyView::new(view! {
                            row(
                                class = "gds-mini-cal__week",
                                attr:data-week-selected = week_selected,
                            ) {
                                {show_week_numbers.then(|| AnyView::new(view! {
                                    text(class = "gds-mini-cal__wk-num") {
                                        {move || {
                                            let wk_num = cells.with(|list| {
                                                list.get(start).map_or(1, |c| c.date.iso_week().week())
                                            });
                                            format!("{wk_num:02}")
                                        }}
                                    }
                                }))}
                                for offset in move || 0..7_usize, key = |d: &usize| *d {
                                    CalendarDayCellView(
                                        cells = cells,
                                        index = start + offset,
                                        today = today,
                                        selected = selected,
                                        variant = variant,
                                        on_select = on_select,
                                    )
                                }
                            }
                        })
                    }}
                }
            }
        }),
    }
}
