//! Day summary strip, sticky weekday header row, and all-day/multi-day lane tray for [`super::WeekView`] / [`super::DayView`].

use chrono::Datelike as _;
use chrono_tz::Tz;
use gds::{
    i18n::text_untracked as text,
    ui::{IconName, IconProps, tooltip::HintTooltipProps},
};
use zgui::{prelude::*, view, vocab::Role};

use super::MAX_ALL_DAY_LANES;
use crate::{
    entities::{DayColumn, DaySummary, EventStatus, Rgb, SpanSegment, project_secondary_date},
    features::{
        formatting::{accent_css, block_fill_css, event_tooltip_text},
        workspace_state::CalendarController,
    },
    shared::time::{
        format_date_full, format_duration_minutes, format_event_count, format_minutes_of_day,
        short_tz_label, weekday_short_of,
    },
};

pub(super) fn render_day_summary_strip(
    controller: CalendarController,
    day_summary: Signal<Option<DaySummary>, LocalStorage>,
) -> AnyView {
    let Some(summary) = day_summary.get() else {
        return AnyView::new(());
    };
    let use_24h = controller.use_24h();
    let scheduled = format_duration_minutes(i64::from(summary.scheduled_minutes));
    let free_text = if summary.free_blocks.is_empty() {
        text("cal-fully-booked")
    } else {
        summary
            .free_blocks
            .iter()
            .take(3)
            .map(|block| {
                format!(
                    "{}–{}",
                    format_minutes_of_day(block.start, use_24h),
                    format_minutes_of_day(block.end, use_24h)
                )
            })
            .collect::<Vec<_>>()
            .join(" · ")
    };
    AnyView::new(view! {
        row(class = "cal-tl-summary") {
            row(class = "cal-tl-summary__stat") {
                Icon(name = IconName::Calendar, size = 14.0, class = "cal-muted")
                text(class = "cal-tl-summary__val cal-tabular") {
                    {format_event_count(summary.event_count)}
                }
            }
            row(class = "cal-tl-summary__stat") {
                Icon(name = IconName::Clock, size = 14.0, class = "cal-muted")
                text(class = "cal-tl-summary__val cal-tabular") {
                    {format!("{scheduled} {}", text("cal-scheduled-suffix"))}
                }
            }
            row(class = "cal-tl-summary__stat cal-tl-summary__free") {
                Icon(name = IconName::Sparkles, size = 14.0, class = "cal-muted")
                text(class = "cal-tl-summary__val cal-tabular cal-ellipsis") {
                    {format!("{}: {free_text}", text("cal-focus-blocks"))}
                }
            }
        }
    })
}

pub(super) fn render_sticky_day_header(
    controller: CalendarController,
    days: Signal<Vec<DayColumn>, LocalStorage>,
    gutter_label: Signal<String, LocalStorage>,
    dual_tz: Signal<Option<(Tz, Tz)>, LocalStorage>,
) -> AnyView {
    AnyView::new(view! {
        row(class = "cal-tl-head") {
            row(class = "cal-tl-head__gutter") {
                {move || {
                    dual_tz.get().map(|(_, sec)| AnyView::new(view! {
                        box(class = "cal-tl-head__sec-gutter") {
                            text(class = "cal-tl-head__sec-tz cal-tabular") {
                                {short_tz_label(sec)}
                            }
                        }
                    }))
                }}
                box(class = "cal-tl-head__pri-gutter") {
                    text(class = "cal-tl-head__wk cal-tabular") { {move || gutter_label.get()} }
                }
            }
            row(class = "cal-tl-head__days") {
                {move || {
                    let cols = days.get();
                    let multi = cols.len() > 1;
                    let selected_day = controller.selected_date.get();
                    let secondary_cal = controller.secondary_calendar();
                    cols.into_iter()
                        .map(|col| {
                            let d = col.date;
                            let weekday = weekday_short_of(d);
                            let day_num = d.day().to_string();
                            let is_sel = d == selected_day;
                            let alt_label = project_secondary_date(d, secondary_cal);
                            let day_a11y = match &alt_label {
                                Some(alt) => format!("{} · {}", format_date_full(d), alt.full),
                                None => format_date_full(d),
                            };
                            AnyView::new(view! {
                                column(
                                    class = "cal-tl-head__day",
                                    class:cal-tl-head-day-today = col.is_today,
                                    class:cal-tl-head-day-selected = is_sel,
                                    a11y:role = Role::Button,
                                    a11y:label = day_a11y,
                                    on:click = move |_| controller.select_day_overview(d),
                                    on:double_click = move |_| {
                                        if multi {
                                            controller.drill_to_day(d);
                                        }
                                    },
                                    on:context_menu = move |ev: &mut EventCx<'_, events::ContextMenu>| {
                                        ev.prevent_default();
                                        ev.stop_propagation();
                                        controller.open_cell_context_menu(
                                            d,
                                            None,
                                            (ev.position.x.0, ev.position.y.0),
                                        );
                                    },
                                ) {
                                    row(class = "cal-tl-head__day-main") {
                                        text(class = "cal-tl-head__dow") { {weekday} }
                                        box(
                                            class = "cal-tl-head__num-badge",
                                            class:cal-tl-head-num-badge-today = col.is_today,
                                        ) {
                                            text(class = "cal-tl-head__num cal-tabular") { {day_num} }
                                        }
                                    }
                                    {alt_label.map(|alt| {
                                        let accent = alt.is_festival || alt.is_month_start;
                                        AnyView::new(view! {
                                            text(
                                                class = "cal-tl-head__alt cal-ellipsis",
                                                class:cal-tl-head-alt-accent = accent,
                                            ) { {alt.short} }
                                        })
                                    })}
                                }
                            })
                        })
                        .collect::<Vec<_>>()
                }}
            }
        }
    })
}

pub(super) fn render_all_day_tray(
    controller: CalendarController,
    days: Signal<Vec<DayColumn>, LocalStorage>,
    all_day: Signal<Vec<SpanSegment>, LocalStorage>,
    all_day_lanes: Signal<usize, LocalStorage>,
    narrow_inspector: Signal<bool, LocalStorage>,
) -> AnyView {
    let segs = all_day.get();
    let _ = narrow_inspector;
    if segs.is_empty() {
        return AnyView::new(());
    }
    let col_count = days.with(|d| d.len().max(1));
    let total_lanes = all_day_lanes.get();
    let visible_lanes = total_lanes.clamp(1, MAX_ALL_DAY_LANES);
    let hidden = total_lanes.saturating_sub(MAX_ALL_DAY_LANES);
    let tray_height = visible_lanes * 24 + 6;
    let selected_ev = controller.selected.get();
    let use_24h = controller.use_24h();
    let bars: Vec<AnyView> = segs
        .into_iter()
        .filter(|seg| seg.lane < MAX_ALL_DAY_LANES)
        .map(|seg| {
            let col_info = controller.collection_for(&seg.occurrence.event.calendar_id);
            let accent_rgb = col_info.as_ref().map(|c| c.color.hex).unwrap_or(Rgb {
                r: 0x3B,
                g: 0x82,
                b: 0xF6,
            });
            let cal_name = col_info
                .as_ref()
                .map(|c| c.display_name.as_str())
                .unwrap_or_else(|| seg.occurrence.event.calendar_id.as_str());
            let is_sel = selected_ev
                .as_ref()
                .is_some_and(|s| s.uid == seg.occurrence.event.uid && s.key == seg.occurrence.key);
            let tentative = seg.occurrence.event.status == EventStatus::Tentative;
            let bg = block_fill_css(accent_rgb, is_sel, tentative);
            let bar = accent_css(accent_rgb);
            let top = 3 + seg.lane * 24;
            let left_pct = (seg.start_column as f32) * (100.0 / col_count as f32);
            let width_pct = (seg.column_span as f32) * (100.0 / col_count as f32);
            let title = seg.occurrence.event.summary.clone();
            let tip = event_tooltip_text(&seg.occurrence, cal_name, use_24h);
            let click_occ = seg.occurrence.clone();
            let ctx_occ = seg.occurrence.clone();
            AnyView::new(view! {
                box(
                    class = "cal-tl-allday__slot",
                    style:top = format!("{top}px"),
                    style:left = format!("{left_pct:.4}%"),
                    style:width = format!("{width_pct:.4}%"),
                ) {
                    HintTooltip(
                        text = Signal::stored_local(tip),
                        trigger_class = "cal-tl-block-trigger",
                    ) {
                        row(
                            class = "cal-tl-allday__bar",
                            class:cal-tl-allday-bar-selected = is_sel,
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
                            text(class = "cal-tl-allday__text cal-ellipsis") { {title} }
                        }
                    }
                }
            })
        })
        .collect();

    AnyView::new(view! {
        row(class = "cal-tl-allday") {
            column(class = "cal-tl-allday__gutter") {
                text(class = "cal-tl-allday__label") { {text("cal-all-day")} }
                {(hidden > 0).then(|| {
                    AnyView::new(view! {
                        text(class = "cal-tl-allday__more cal-tabular") {
                            {format!("+{hidden}")}
                        }
                    })
                })}
            }
            box(
                class = "cal-tl-allday__lanes",
                style:height = format!("{tray_height}px"),
            ) {
                {bars}
            }
        }
    })
}
