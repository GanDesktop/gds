//! 6x7 Month grid with optional ISO week rail, multi-day spanning bars, timed pills, tooltips, and drill-down.

use chrono::Datelike as _;
use gds::{i18n::text_untracked as text, ui::tooltip::HintTooltipProps};
use zgui::{component, include_css, prelude::*, view, view::install_stylesheet, vocab::Role};

use crate::{
    entities::{EventStatus, MonthGrid, OccurrenceSpan, Rgb, project_secondary_date},
    features::{
        formatting::{accent_css, block_fill_css, event_tooltip_text, weekday_short_headers},
        workspace_state::CalendarController,
    },
    shared::time::{format_date_full, format_month_day, format_time},
};

const SHEET: &str = "gds-calendar-month";
const CSS: &str = include_css!("month_view.css");
const MAX_VISIBLE_LANES: usize = 2;
const MAX_CELL_ITEMS: usize = 4;

#[component]
pub fn MonthView(
    controller: CalendarController,
    narrow_inspector: Signal<bool, LocalStorage>,
) -> impl IntoView {
    install_stylesheet(SHEET, CSS);
    let _ = narrow_inspector;

    let grid = Signal::derive_local(move || {
        let month = controller.anchor_date.get();
        let ws = controller.week_start();
        let today = controller.today();
        let window = MonthGrid::window(month, ws);
        let occs = controller.occurrences_in(window);
        MonthGrid::build(&occs, month, ws, today)
    });

    view! {
        column(class = "cal-month") {
            row(class = "cal-month__header") {
                {move || {
                    if controller.show_iso_weeks() {
                        AnyView::new(view! {
                            box(class = "cal-month__wk-head") {
                                text(class = "cal-month__wk-head-text") { {text("cal-week-abbr")} }
                            }
                        })
                    } else {
                        AnyView::new(())
                    }
                }}
                row(class = "cal-month__weekdays") {
                    {move || {
                        weekday_short_headers(controller.week_start())
                            .into_iter()
                            .map(|day| {
                                AnyView::new(view! {
                                    box(class = "cal-month__weekday") {
                                        text(class = "cal-month__weekday-text") { {day} }
                                    }
                                })
                            })
                            .collect::<Vec<_>>()
                    }}
                }
            }
            column(class = "cal-month__weeks") {
                {move || {
                    let current = grid.get();
                    let show_wk = controller.show_iso_weeks();
                    let secondary_cal = controller.secondary_calendar();
                    let use_24h = controller.use_24h();
                    let low_noise = controller.low_noise_mode();
                    let selected_day = controller.selected_date.get();
                    let selected_ev = controller.selected.get();

                    current
                        .weeks
                        .into_iter()
                        .map(|week| {
                            let wk_label = format!("W{:02}", week.iso_week);
                            let visible_lanes = week.lane_count.min(MAX_VISIBLE_LANES);
                            let lane_spacer_px = visible_lanes * 21;

                            let day_cells: Vec<AnyView> = week
                                .days
                                .into_iter()
                                .map(|day| {
                                    let date = day.date;
                                    let is_selected = date == selected_day;
                                    let is_first_of_month = date.day() == 1;
                                    let day_label = if is_first_of_month {
                                        format_month_day(date)
                                    } else {
                                        date.day().to_string()
                                    };
                                    let alt_label = project_secondary_date(date, secondary_cal);
                                    let cell_a11y = match &alt_label {
                                        Some(alt) => format!("{} · {}", format_date_full(date), alt.full),
                                        None => format_date_full(date),
                                    };
                                    let max_timed = MAX_CELL_ITEMS.saturating_sub(visible_lanes);
                                    let total_timed = day.timed.len();
                                    let overflow = total_timed.saturating_sub(max_timed);
                                    let shown_timed = if overflow > 0 {
                                        max_timed.saturating_sub(1)
                                    } else {
                                        total_timed
                                    };

                                    let pills: Vec<AnyView> = day
                                        .timed
                                        .into_iter()
                                        .take(shown_timed)
                                        .map(|occ| {
                                            let col_info = controller.collection_for(&occ.event.calendar_id);
                                            let accent_rgb = col_info
                                                .as_ref()
                                                .map(|c| c.color.hex)
                                                .unwrap_or(Rgb { r: 0x3B, g: 0x82, b: 0xF6 });
                                            let cal_name = col_info
                                                .as_ref()
                                                .map(|c| c.display_name.as_str())
                                                .unwrap_or_else(|| occ.event.calendar_id.as_str());
                                            let is_ev_sel = selected_ev.as_ref().is_some_and(|s| {
                                                s.uid == occ.event.uid && s.key == occ.key
                                            });
                                            let tentative = occ.event.status == EventStatus::Tentative;
                                            let cancelled = occ.event.status == EventStatus::Cancelled;
                                            let bg = block_fill_css(accent_rgb, is_ev_sel, tentative);
                                            let bar = accent_css(accent_rgb);
                                            let start_str = match &occ.span {
                                                OccurrenceSpan::Timed { start, .. } => {
                                                    format_time(start.naive_local().time(), use_24h)
                                                }
                                                OccurrenceSpan::AllDay { .. } => text("cal-all-day"),
                                            };
                                            let title = occ.event.summary.clone();
                                            let tip = event_tooltip_text(&occ, cal_name, use_24h);
                                            let click_occ = occ.clone();
                                            let ctx_occ = occ.clone();
                                            AnyView::new(view! {
                                                HintTooltip(
                                                    text = Signal::stored_local(tip),
                                                    trigger_class = "cal-month__pill-trigger",
                                                ) {
                                                    row(
                                                        class = "cal-month__pill",
                                                        class:cal-month-pill-selected = is_ev_sel,
                                                        class:cal-month-pill-cancelled = cancelled,
                                                        style:background-color = bg,
                                                        style:border-left-color = bar.clone(),
                                                        a11y:role = Role::Button,
                                                        a11y:label = format!("{start_str} {title}"),
                                                        on:click = move |ev: &mut EventCx<'_, events::Click>| {
                                                            ev.stop_propagation();
                                                            controller.select_occurrence(&click_occ, false);
                                                            if !controller.is_details_pane_active_untracked() {
                                                                controller.open_quick_peek_at(Some((ev.position.x.0, ev.position.y.0)));
                                                            }
                                                        },
                                                        on:context_menu = move |ev: &mut EventCx<'_, events::ContextMenu>| {
                                                            ev.prevent_default();
                                                            ev.stop_propagation();
                                                            controller.open_event_context_menu(
                                                                ctx_occ.clone(),
                                                                (ev.position.x.0, ev.position.y.0),
                                                            );
                                                        },
                                                    ) {
                                                        {if low_noise {
                                                            AnyView::new(view! {
                                                                box(class = "cal-dot", style:background-color = bar) {}
                                                            })
                                                        } else {
                                                            AnyView::new(view! {
                                                                text(class = "cal-month__pill-time cal-tabular") { {start_str} }
                                                            })
                                                        }}
                                                        text(class = "cal-month__pill-title cal-ellipsis") { {title} }
                                                    }
                                                }
                                            })
                                        })
                                        .collect();

                                    let overflow_btn = if overflow > 0 {
                                        let more_text = format!("+{overflow} {}", text("cal-more-suffix"));
                                        AnyView::new(view! {
                                            box(
                                                class = "cal-month__more",
                                                a11y:role = Role::Button,
                                                a11y:label = format!("{more_text} · {}", format_month_day(date)),
                                                on:click = move |ev: &mut EventCx<'_, events::Click>| {
                                                    ev.stop_propagation();
                                                    controller.select_day_overview(date);
                                                },
                                            ) {
                                                text(class = "cal-month__more-text cal-tabular") {
                                                    {more_text}
                                                }
                                            }
                                        })
                                    } else {
                                        AnyView::new(())
                                    };

                                    let spacer = if lane_spacer_px > 0 {
                                        AnyView::new(view! {
                                            box(style:height = format!("{lane_spacer_px}px"), class = "cal-month__lane-spacer") {}
                                        })
                                    } else {
                                        AnyView::new(())
                                    };

                                    AnyView::new(view! {
                                        column(
                                            class = "cal-month__cell",
                                            class:cal-month-cell-outside = !day.in_month,
                                            class:cal-month-cell-selected = is_selected,
                                            class:cal-month-cell-today = day.is_today,
                                            a11y:role = Role::Button,
                                            a11y:label = cell_a11y,
                                            on:click = move |_| controller.select_day_overview(date),
                                            on:double_click = move |_| controller.open_create_at(date, 10),
                                            on:context_menu = move |ev: &mut EventCx<'_, events::ContextMenu>| {
                                                ev.prevent_default();
                                                ev.stop_propagation();
                                                controller.open_cell_context_menu(
                                                    date,
                                                    None,
                                                    (ev.position.x.0, ev.position.y.0),
                                                );
                                            },
                                        ) {
                                            row(class = "cal-month__day-head") {
                                                box(
                                                    class = "cal-month__day-badge",
                                                    class:cal-month-day-badge-today = day.is_today,
                                                    a11y:role = Role::Button,
                                                    a11y:label = format!("{} · {}", text("cal-ctx-open-day"), format_date_full(date)),
                                                    on:double_click = move |ev: &mut EventCx<'_, events::DoubleClick>| {
                                                        ev.stop_propagation();
                                                        controller.drill_to_day(date);
                                                    },
                                                ) {
                                                    text(class = "cal-month__day-num cal-tabular") { {day_label} }
                                                }
                                                {alt_label.map(|alt| {
                                                    let accent = alt.is_festival || alt.is_month_start;
                                                    AnyView::new(view! {
                                                        text(
                                                            class = "cal-month__day-alt cal-ellipsis",
                                                            class:cal-month-day-alt-accent = accent,
                                                        ) { {alt.short} }
                                                    })
                                                })}
                                            }
                                            {spacer}
                                            column(class = "cal-month__pills") {
                                                {pills}
                                                {overflow_btn}
                                            }
                                        }
                                    })
                                })
                                .collect();

                            let span_bars: Vec<AnyView> = week
                                .segments
                                .into_iter()
                                .filter(|seg| seg.lane < MAX_VISIBLE_LANES)
                                .map(|seg| {
                                    let col_info = controller.collection_for(&seg.occurrence.event.calendar_id);
                                    let accent_rgb = col_info
                                        .as_ref()
                                        .map(|c| c.color.hex)
                                        .unwrap_or(Rgb { r: 0x3B, g: 0x82, b: 0xF6 });
                                    let cal_name = col_info
                                        .as_ref()
                                        .map(|c| c.display_name.as_str())
                                        .unwrap_or_else(|| seg.occurrence.event.calendar_id.as_str());
                                    let is_ev_sel = selected_ev.as_ref().is_some_and(|s| {
                                        s.uid == seg.occurrence.event.uid && s.key == seg.occurrence.key
                                    });
                                    let tentative = seg.occurrence.event.status == EventStatus::Tentative;
                                    let bg = block_fill_css(accent_rgb, is_ev_sel, tentative);
                                    let bar = accent_css(accent_rgb);
                                    let top_px = 28 + seg.lane * 21;
                                    let left_pct = (seg.start_column as f32) * (100.0 / 7.0);
                                    let width_pct = (seg.column_span as f32) * (100.0 / 7.0);
                                    let title = seg.occurrence.event.summary.clone();
                                    let tip = event_tooltip_text(&seg.occurrence, cal_name, use_24h);
                                    let click_occ = seg.occurrence.clone();
                                    let ctx_occ = seg.occurrence.clone();
                                    AnyView::new(view! {
                                        box(
                                            class = "cal-month__span-slot",
                                            style:top = format!("{top_px}px"),
                                            style:left = format!("{left_pct:.4}%"),
                                            style:width = format!("{width_pct:.4}%"),
                                        ) {
                                            HintTooltip(
                                                text = Signal::stored_local(tip),
                                                trigger_class = "cal-month__span-trigger",
                                            ) {
                                                row(
                                                    class = "cal-month__span",
                                                    class:cal-month-span-selected = is_ev_sel,
                                                    style:background-color = bg,
                                                    style:border-left-color = bar,
                                                    a11y:role = Role::Button,
                                                    a11y:label = title.clone(),
                                                    on:click = move |ev: &mut EventCx<'_, events::Click>| {
                                                        ev.stop_propagation();
                                                        controller.select_occurrence(&click_occ, false);
                                                        if !controller.is_details_pane_active_untracked() {
                                                            controller.open_quick_peek_at(Some((ev.position.x.0, ev.position.y.0)));
                                                        }
                                                    },
                                                    on:context_menu = move |ev: &mut EventCx<'_, events::ContextMenu>| {
                                                        ev.prevent_default();
                                                        ev.stop_propagation();
                                                        controller.open_event_context_menu(
                                                            ctx_occ.clone(),
                                                            (ev.position.x.0, ev.position.y.0),
                                                        );
                                                    },
                                                ) {
                                                    text(class = "cal-month__span-text cal-ellipsis") { {title} }
                                                }
                                            }
                                        }
                                    })
                                })
                                .collect();

                            AnyView::new(view! {
                                row(class = "cal-month__week") {
                                    {if show_wk {
                                        AnyView::new(view! {
                                            box(class = "cal-month__wk-rail") {
                                                text(class = "cal-month__wk-text cal-tabular") { {wk_label} }
                                            }
                                        })
                                    } else {
                                        AnyView::new(())
                                    }}
                                    box(class = "cal-month__week-body") {
                                        row(class = "cal-month__day-row") { {day_cells} }
                                        {span_bars}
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
