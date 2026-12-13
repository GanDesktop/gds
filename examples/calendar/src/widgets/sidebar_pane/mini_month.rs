//! Compact 6x7 Mini-Month calendar widget for the left sidebar.

use chrono::Datelike as _;
use gds::{
    i18n::text_untracked as text,
    ui::{IconButtonProps, IconName, button::ButtonSize, sidebar::SidebarPresentation},
};
use zgui::{component, include_css, prelude::*, view, view::install_stylesheet, vocab::Role};

use crate::{
    entities::MonthGrid,
    features::{formatting::weekday_initials, workspace_state::CalendarController},
    shared::time::{format_date_long, month_heading, month_short_of},
};

const SHEET: &str = "gds-calendar-mini-month";
const CSS: &str = include_css!("mini_month.css");

#[component]
pub fn MiniMonth(
    controller: CalendarController,
    presentation: Signal<SidebarPresentation, LocalStorage>,
) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let collapsed = Signal::derive_local(move || presentation.get().width() < 150.0);

    let grid = Signal::derive_local(move || {
        let month = controller.mini_month.get();
        let ws = controller.week_start();
        let today = controller.today();
        let window = MonthGrid::window(month, ws);
        let occs = controller.occurrences_in(window);
        MonthGrid::build(&occs, month, ws, today)
    });

    view! {
        box(class = "cal-mini-wrap") {
            {move || {
                if collapsed.get() {
                    let today = controller.today();
                    let day_num = today.day().to_string();
                    let mon = month_short_of(today);
                    AnyView::new(view! {
                        column(
                            class = "cal-mini-rail-badge",
                            a11y:role = Role::Button,
                            a11y:label = format!("{}: {}", text("cal-today"), format_date_long(today)),
                            on:click = move |_| controller.go_today(),
                        ) {
                            text(class = "cal-mini-rail-mon") { {mon} }
                            text(class = "cal-mini-rail-day cal-tabular") { {day_num} }
                        }
                    })
                } else {
                    let heading = move || month_heading(controller.mini_month.get());
                    let headers = move || weekday_initials(controller.week_start());
                    AnyView::new(view! {
                        column(class = "cal-mini") {
                            row(class = "cal-mini__header") {
                                text(class = "cal-mini__title") { {heading} }
                                row(class = "cal-mini__nav") {
                                    IconButton(
                                        icon = IconName::ArrowLeft,
                                        size = ButtonSize::IconXs,
                                        label = text("cal-prev-month"),
                                        on:click = move |_| controller.shift_mini_month(false),
                                    )
                                    IconButton(
                                        icon = IconName::ArrowRight,
                                        size = ButtonSize::IconXs,
                                        label = text("cal-next-month"),
                                        on:click = move |_| controller.shift_mini_month(true),
                                    )
                                }
                            }
                            row(class = "cal-mini__weekdays") {
                                {move || {
                                    headers()
                                        .into_iter()
                                        .map(|ch| {
                                            AnyView::new(view! {
                                                text(class = "cal-mini__weekday") { {ch} }
                                            })
                                        })
                                        .collect::<Vec<_>>()
                                }}
                            }
                            column(class = "cal-mini__grid") {
                                {move || {
                                    let current_grid = grid.get();
                                    let selected_day = controller.selected_date.get();
                                    current_grid
                                        .weeks
                                        .into_iter()
                                        .map(|week| {
                                            let cells: Vec<AnyView> = week
                                                .days
                                                .into_iter()
                                                .map(|day| {
                                                    let d = day.date;
                                                    let is_selected = d == selected_day;
                                                    let has_events = day.busy > 0;
                                                    let label = format_date_long(d);
                                                    let num = d.day().to_string();
                                                    AnyView::new(view! {
                                                        column(
                                                            class = "cal-mini__cell",
                                                            class:cal-mini-cell-outside = !day.in_month,
                                                            class:cal-mini-cell-today = day.is_today,
                                                            class:cal-mini-cell-selected = is_selected && !day.is_today,
                                                            a11y:role = Role::Button,
                                                            a11y:label = label,
                                                            on:click = move |_| controller.select_date(d),
                                                        ) {
                                                            text(class = "cal-mini__num cal-tabular") { {num} }
                                                            box(
                                                                class = "cal-mini__dot",
                                                                class:cal-mini-dot-busy = has_events,
                                                                class:cal-mini-dot-today = day.is_today && has_events,
                                                            ) {}
                                                        }
                                                    })
                                                })
                                                .collect();
                                            AnyView::new(view! {
                                                row(class = "cal-mini__row") { {cells} }
                                            })
                                        })
                                        .collect::<Vec<_>>()
                                }}
                            }
                        }
                    })
                }
            }}
        }
    }
}
