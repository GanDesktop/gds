//! 12-month Year Overview heatmap (`YearOverview`) with semantic GDS primary density tinting.

use chrono::Datelike as _;
use gds::{
    i18n::text_untracked as text,
    ui::{IconName, IconProps, tooltip::HintTooltipProps, window::WidthTier},
};
use zgui::{component, include_css, prelude::*, view, view::install_stylesheet, vocab::Role};

use crate::{
    entities::{HeatLevel, YearOverview},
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

    view! {
        column(class = "cal-year") {
            // Year Summary & Heat Density Legend Strip
            row(class = "cal-year-summary") {
                {move || {
                    let data = overview.get();
                    let summary = data.summary;
                    let total_label = format_event_count(summary.total_events);
                    let hours_label = format!(
                        "{}: {:.1}h",
                        text("cal-year-scheduled"),
                        summary.scheduled_hours
                    );
                    let busiest_label = summary.busiest_month.map(|m| {
                        format!("{}: {}", text("cal-year-busiest"), month_name(m))
                    });
                    AnyView::new(view! {
                        row(class = "cal-year-summary__stats") {
                            row(class = "cal-year-summary__stat") {
                                Icon(name = IconName::Calendar, size = 14.0, class = "cal-muted")
                                text(class = "cal-year-summary__val cal-tabular") { {total_label} }
                            }
                            row(class = "cal-year-summary__stat") {
                                Icon(name = IconName::Clock, size = 14.0, class = "cal-muted")
                                text(class = "cal-year-summary__val cal-tabular") { {hours_label} }
                            }
                            {busiest_label.map(|b| AnyView::new(view! {
                                text(class = "cal-badge cal-badge--accent cal-tabular") { {b} }
                            }))}
                        }
                    })
                }}
                row(class = "cal-year-legend") {
                    text(class = "cal-year-legend__label") { {move || text("cal-year-less")} }
                    box(class = "cal-year-legend__swatch heat-empty") {}
                    box(class = "cal-year-legend__swatch heat-light") {}
                    box(class = "cal-year-legend__swatch heat-moderate") {}
                    box(class = "cal-year-legend__swatch heat-busy") {}
                    box(class = "cal-year-legend__swatch heat-peak") {}
                    text(class = "cal-year-legend__label") { {move || text("cal-year-more")} }
                }
            }

            // Scrollable 3x4 (Wide) / 4x3 (Compact) / 6x2 (Micro) Month Grid
            scroll(class = "cal-year-scroll") {
                row(class = "cal-year-grid") {
                    {move || {
                        let data = overview.get();
                        let headers = weekday_initials(data.week_start);
                        let busiest = data.summary.busiest_month;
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
                                let is_busiest = busiest == Some(month.month);
                                let count_badge = month.event_count.to_string();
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
                                                            a11y:role = Role::Button,
                                                            a11y:label = tip,
                                                            on:click = move |_| controller.drill_to_day(d),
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
                                        column(
                                            class = "cal-year-card",
                                            class:cal-year-card-busiest = is_busiest,
                                        ) {
                                            row(
                                                class = "cal-year-card__head",
                                                a11y:role = Role::Button,
                                                a11y:label = format!("{title} ({count_badge})"),
                                                on:click = move |_| controller.jump_to_month(first_day),
                                            ) {
                                                text(class = "cal-year-card__title") { {title} }
                                                text(
                                                    class = if is_busiest {
                                                        "cal-badge cal-badge--accent cal-tabular"
                                                    } else {
                                                        "cal-badge cal-tabular"
                                                    },
                                                ) { {count_badge} }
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
        }
    }
}
