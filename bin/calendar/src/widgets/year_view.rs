//! 12-month Year Overview heatmap (`YearOverview`) and continuous 12-row Big Year wall planner.

use chrono::Datelike as _;
use gds::{
    i18n::text_untracked as text,
    ui::{
        SegmentedControlProps, SegmentedOption, SegmentedSize, TagProps, TagSize,
        tooltip::HintTooltipProps, window::WidthTier,
    },
};
use zgui::{
    component, include_css, prelude::*, reactive::UnsyncCallback, view, view::install_stylesheet,
    vocab::Role,
};

use crate::{
    entities::{BigYearGrid, HeatLevel, YearDisplayMode, YearOverview},
    features::{formatting::weekday_initials, workspace_state::CalendarController},
    shared::time::{format_date_long, format_event_count, month_name},
};

const SHEET: &str = "gds-calendar-year";
const CSS: &str = include_css!("year_view.css");

#[component]
pub fn YearView(
    controller: CalendarController,
    width_tier: Signal<WidthTier, LocalStorage>,
) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let overview = Signal::derive_local(move || {
        let year = controller.anchor_date.get().year();
        let ws = controller.week_start();
        let today = controller.today();
        let window = YearOverview::window(year);
        let occs = controller.occurrences_in(window);
        YearOverview::build(&occs, year, ws, today)
    });

    let big_grid = Signal::derive_local(move || {
        let year = controller.anchor_date.get().year();
        let ws = controller.week_start();
        let today = controller.today();
        let window = YearOverview::window(year);
        let occs = controller.occurrences_in(window);
        BigYearGrid::build(&occs, year, ws, today)
    });

    let mode_options = Signal::derive_local(|| {
        vec![
            SegmentedOption::new("heatmap", text("cal-year-mode-heatmap")),
            SegmentedOption::new("big", text("cal-year-mode-big")),
        ]
    });
    let mode_value = Signal::derive_local(move || match controller.year_mode.get() {
        YearDisplayMode::Heatmap => "heatmap".to_owned(),
        YearDisplayMode::BigYear => "big".to_owned(),
    });

    view! {
        column(class = "cal-year") {
            // Mode Toggle Bar
            row(class = "cal-year-bar") {
                SegmentedControl(
                    options = mode_options,
                    value = mode_value,
                    size = SegmentedSize::Sm,
                    label = Signal::derive_local(|| text("cal-view-year")),
                    on_change = UnsyncCallback::new(move |val: String| {
                        controller.year_mode.set(if val == "big" {
                            YearDisplayMode::BigYear
                        } else {
                            YearDisplayMode::Heatmap
                        });
                    }),
                )
            }

            {move || match controller.year_mode.get() {
                YearDisplayMode::Heatmap => AnyView::new(view! {
                    // Scrollable 3x4 (Wide) / 4x3 (Compact) / 6x2 (Micro) Month Grid
                    scroll(class = "cal-year-scroll") {
                        row(class = "cal-year-grid") {
                            {move || {
                                let data = overview.get();
                                let selected_day = controller.selected_date.get();
                                let headers = weekday_initials(data.week_start);
                                let card_width = match width_tier.get() {
                                    WidthTier::Wide => "25%",
                                    WidthTier::Compact => "33.3333%",
                                    WidthTier::Micro => "50%",
                                };
                                data.months
                                    .into_iter()
                                    .map(|month| {
                                        let title = month_name(month.month);
                                        let first_day = month.first_day;
                                        let event_count = month.event_count;
                                        let head_label = if event_count > 0 {
                                            format!("{title} ({event_count})")
                                        } else {
                                            title.to_owned()
                                        };
                                        let count_badge =
                                            (event_count > 0).then(|| event_count.to_string());
                                        let dow_views: Vec<AnyView> = headers
                                            .into_iter()
                                            .map(|ch| {
                                                AnyView::new(view! {
                                                    text(class = "cal-year-dow") { {ch} }
                                                })
                                            })
                                            .collect();

                                        let week_rows: Vec<AnyView> = month
                                            .days
                                            .chunks(7)
                                            .map(|week| {
                                                let day_cells: Vec<AnyView> = week
                                                    .iter()
                                                    .map(|day| {
                                                        let d = day.date;
                                                        let in_month = day.in_month;
                                                        let is_today = day.is_today;
                                                        let heat_cls = if in_month {
                                                            day.heat.as_css_class()
                                                        } else {
                                                            HeatLevel::Empty.as_css_class()
                                                        };
                                                        let num = if in_month {
                                                            d.day().to_string()
                                                        } else {
                                                            String::new()
                                                        };
                                                        let tip = format!(
                                                            "{} · {}",
                                                            format_date_long(d),
                                                            format_event_count(day.event_count)
                                                        );
                                                        if !in_month {
                                                            return AnyView::new(view! {
                                                                box(class = "cal-year-day cal-year-day-outside") {}
                                                            });
                                                        }
                                                        AnyView::new(view! {
                                                            HintTooltip(
                                                                text = Signal::stored_local(tip.clone()),
                                                                trigger_class = "cal-year-day-trigger",
                                                            ) {
                                                                box(
                                                                    class = format!("cal-year-day {heat_cls}"),
                                                                    class:cal-year-day-today = is_today,
                                                                    class:cal-year-day-selected = d == selected_day,
                                                                    a11y:role = Role::Button,
                                                                    a11y:label = tip,
                                                                    on:click = move |_| controller.select_day_overview(d),
                                                                    on:double_click = move |_| controller.drill_to_day(d),
                                                                ) {
                                                                    text(class = "cal-year-day__num cal-tabular") { {num} }
                                                                }
                                                            }
                                                        })
                                                    })
                                                    .collect();
                                                AnyView::new(view! {
                                                    row(class = "cal-year-week") { {day_cells} }
                                                })
                                            })
                                            .collect();

                                        AnyView::new(view! {
                                            box(
                                                class = "cal-year-slot",
                                                style:width = card_width,
                                            ) {
                                                column(class = "cal-year-card") {
                                                    row(
                                                        class = "cal-year-card__head",
                                                        a11y:role = Role::Button,
                                                        a11y:label = head_label,
                                                        on:click = move |_| controller.jump_to_month(first_day),
                                                    ) {
                                                        text(class = "cal-year-card__title") { {title} }
                                                        {count_badge.map(|badge| AnyView::new(view! {
                                                            Tag(size = TagSize::Xs, tabular = true) { {badge} }
                                                        }))}
                                                    }
                                                    row(class = "cal-year-dows") { {dow_views} }
                                                    column(class = "cal-year-weeks") { {week_rows} }
                                                }
                                            }
                                        })
                                    })
                                    .collect::<Vec<_>>()
                            }}
                        }
                    }
                }),
                YearDisplayMode::BigYear => AnyView::new(view! {
                    scroll(class = "cal-big-year-scroll") {
                        {move || {
                            let grid = big_grid.get();
                            let selected_day = controller.selected_date.get();
                            let headers = weekday_initials(grid.week_start);
                            let weekdays = grid.week_start.weekdays();
                            let col_heads: Vec<AnyView> = (0..37usize)
                                .map(|col| {
                                    let is_weekend = matches!(
                                        weekdays[col % 7],
                                        chrono::Weekday::Sat | chrono::Weekday::Sun
                                    );
                                    let label = headers[col % 7];
                                    AnyView::new(view! {
                                        box(
                                            class = "cal-big-year-dow",
                                            class:cal-big-year-weekend-head = is_weekend,
                                        ) {
                                            text(class = "cal-big-year-dow__text") { {label} }
                                        }
                                    })
                                })
                                .collect();

                            let rows: Vec<AnyView> = grid
                                .rows
                                .into_iter()
                                .map(|row| {
                                    let title = month_name(row.month);
                                    let first_day = row.first_day;
                                    let cell_views: Vec<AnyView> = row
                                        .cells
                                        .into_iter()
                                        .map(|cell| {
                                            let is_weekend = cell.is_weekend;
                                            let Some(d) = cell.date else {
                                                return AnyView::new(view! {
                                                    box(class = "cal-big-year-cell-slot") {
                                                        box(
                                                            class = "cal-big-year-cell cal-big-year-cell-empty",
                                                            class:cal-big-year-weekend = is_weekend,
                                                        ) {}
                                                    }
                                                });
                                            };
                                            let heat_cls = cell.heat.as_css_class();
                                            let is_today = cell.is_today;
                                            let day_num = d.day().to_string();
                                            let count_str = format_event_count(cell.event_count);
                                            let tip = match cell.top_summary.as_deref() {
                                                Some(top) => format!(
                                                    "{} · {count_str} · {top}",
                                                    format_date_long(d)
                                                ),
                                                None => {
                                                    format!("{} · {count_str}", format_date_long(d))
                                                }
                                            };
                                            let top_summary = cell.top_summary;
                                            let has_events = cell.event_count > 0;
                                            let cell_cls = if is_weekend && !has_events {
                                                format!("cal-big-year-cell cal-big-year-weekend {heat_cls}")
                                            } else {
                                                format!("cal-big-year-cell {heat_cls}")
                                            };
                                            AnyView::new(view! {
                                                box(class = "cal-big-year-cell-slot") {
                                                    HintTooltip(
                                                        text = Signal::stored_local(tip.clone()),
                                                        trigger_class = "cal-big-year-trigger",
                                                    ) {
                                                        column(
                                                            class = cell_cls,
                                                            class:cal-big-year-cell-today = is_today,
                                                            class:cal-big-year-cell-selected = d == selected_day,
                                                            a11y:role = Role::Button,
                                                            a11y:label = tip,
                                                            on:click = move |_| controller.select_day_overview(d),
                                                            on:double_click = move |_| controller.drill_to_day(d),
                                                        ) {
                                                            text(class = "cal-big-year-cell__num cal-tabular") {
                                                                {day_num}
                                                            }
                                                            {top_summary.map(|label| AnyView::new(view! {
                                                                text(class = "cal-big-year-cell__event cal-ellipsis") {
                                                                    {label}
                                                                }
                                                            }))}
                                                        }
                                                    }
                                                }
                                            })
                                        })
                                        .collect();

                                    AnyView::new(view! {
                                        row(class = "cal-big-year-row") {
                                            box(
                                                class = "cal-big-year-month",
                                                a11y:role = Role::Button,
                                                a11y:label = title,
                                                on:click = move |_| controller.jump_to_month(first_day),
                                            ) {
                                                text(class = "cal-big-year-month__text") { {title} }
                                            }
                                            {cell_views}
                                        }
                                    })
                                })
                                .collect();

                            AnyView::new(view! {
                                column(class = "cal-big-year-table") {
                                    row(class = "cal-big-year-header") {
                                        box(class = "cal-big-year-month-head") {}
                                        {col_heads}
                                    }
                                    {rows}
                                }
                            })
                        }}
                    }
                }),
            }}
        }
    }
}
