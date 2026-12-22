//! Minute-boundary "Now" clock ticker and drag/resize/selection ghost overlays
//! for [`super::WeekView`] and [`super::DayView`].

use chrono::{NaiveDate, Timelike as _};
use gds::app::Gds;
use zgui::{prelude::*, view};

use super::{ActiveBlankSelect, ActiveDrag, create_popover::InlineCreateState, node_css_bounds};
use crate::{
    entities::{
        DayColumn, EXACT_SNAP_MINUTES, OccurrenceSpan, Rect, TimelineScale, plan_drag_create,
    },
    features::{
        formatting::{accent_css, block_fill_css},
        workspace_state::CalendarController,
    },
    shared::time::{format_duration_minutes, format_minutes_of_day},
};

fn duration_until_next_minute() -> std::time::Duration {
    let now = chrono::Utc::now();
    let secs = u64::from(now.second());
    if secs >= 60 {
        return std::time::Duration::from_secs(1);
    }
    let nanos = u64::from(now.nanosecond());
    std::time::Duration::from_secs(60 - secs)
        .saturating_sub(std::time::Duration::from_nanos(nanos))
        .saturating_add(std::time::Duration::from_millis(50))
        .max(std::time::Duration::from_millis(250))
}

pub(super) fn start_now_clock(now_tick: RwSignal<u64, LocalStorage>) {
    let Some(gds) = Gds::try_current() else {
        return;
    };
    let scope = gds.tasks().owner_scope("Timeline Now Clock");
    let (tx, mut rx) = tokio::sync::mpsc::channel::<()>(2);
    drop(
        scope.spawn_cancellable_named("Tick timeline now clock", async move {
            loop {
                tokio::time::sleep(duration_until_next_minute()).await;
                if tx.send(()).await.is_err() {
                    break;
                }
            }
        }),
    );
    zgui::reactive::spawn_local(async move {
        while rx.recv().await.is_some() {
            now_tick.update(|t| *t = t.wrapping_add(1));
        }
    });
}

pub(super) fn selection_anchor_rect(
    cols_ref: &NodeRef,
    dates: &[NaiveDate],
    date: NaiveDate,
    start_minute: u16,
    end_minute: u16,
    scale: TimelineScale,
    fallback: (f32, f32),
) -> Rect {
    if let (Some((left, top, width, _)), Some(col_idx)) = (
        node_css_bounds(cols_ref),
        dates.iter().position(|dt| *dt == date),
    ) {
        let col_w = width / dates.len().max(1) as f32;
        let y_start = top + scale.minute_to_px(start_minute);
        let dur = end_minute.saturating_sub(start_minute).max(1);
        let y_h = ((f32::from(dur) / 60.0) * scale.px_per_hour).max(16.0);
        Rect::new(left + col_idx as f32 * col_w, y_start, col_w, y_h)
    } else {
        Rect::new(fallback.0, fallback.1, 24.0, 24.0)
    }
}

pub(super) fn render_drag_ghost(
    controller: CalendarController,
    days: Signal<Vec<DayColumn>, LocalStorage>,
    active_drag: RwSignal<Option<ActiveDrag>, LocalStorage>,
) -> AnyView {
    use chrono::Timelike as _;
    let Some(drag) = active_drag.get().filter(|d| d.engaged) else {
        return AnyView::new(());
    };
    let OccurrenceSpan::Timed { start, end } = drag.preview_span else {
        return AnyView::new(());
    };
    let scale = controller.timeline_scale();
    let cols = days.get();
    let col_count = cols.len().max(1);
    let start_date = start.date_naive();
    let Some(col_idx) = cols.iter().position(|c| c.date == start_date) else {
        return AnyView::new(());
    };
    let s_min = (start.hour() * 60 + start.minute()) as u16;
    let e_min = if end.date_naive() > start_date {
        1440_u16
    } else {
        ((end.hour() * 60 + end.minute()) as u16).max(s_min.saturating_add(1))
    };
    let dur_min = e_min.saturating_sub(s_min).max(1);
    let top = scale.minute_to_px(s_min);
    let height = ((f32::from(dur_min) / 60.0) * scale.px_per_hour - 2.0).max(16.0);
    let left_pct = (col_idx as f32) * (100.0 / col_count as f32);
    let width_pct = 100.0 / col_count as f32;
    let use_24h = controller.use_24h();
    let range_label = format!(
        "{}–{} · {}",
        format_minutes_of_day(s_min, use_24h),
        format_minutes_of_day(e_min, use_24h),
        format_duration_minutes(i64::from(dur_min))
    );
    let bar = accent_css(drag.accent_rgb);
    let bg = block_fill_css(drag.accent_rgb, true, false);
    AnyView::new(view! {
        box(
            class = "cal-tl-ghost-slot",
            style:top = format!("{top:.1}px"),
            style:height = format!("{height:.1}px"),
            style:left = format!("{left_pct:.4}%"),
            style:width = format!("{width_pct:.4}%"),
        ) {
            column(
                class = "cal-tl-ghost",
                style:background-color = bg,
                style:border-color = bar.clone(),
                style:border-left-color = bar,
            ) {
                text(class = "cal-tl-block__title cal-ellipsis") {
                    {drag.occurrence.event.summary.clone()}
                }
                text(class = "cal-tl-block__time cal-tabular") { {range_label} }
            }
        }
    })
}

pub(super) fn render_select_ghost(
    controller: CalendarController,
    days: Signal<Vec<DayColumn>, LocalStorage>,
    active_select: RwSignal<Option<ActiveBlankSelect>, LocalStorage>,
    inline_create: RwSignal<Option<InlineCreateState>, LocalStorage>,
) -> AnyView {
    let scale = controller.timeline_scale();
    let (date, s_min, e_min) = if let Some(sel) = active_select.get().filter(|s| s.dragged) {
        let snap = if sel.alt_exact {
            EXACT_SNAP_MINUTES
        } else {
            scale.snap_minutes
        };
        let plan = plan_drag_create(
            sel.date,
            sel.anchor_minute,
            sel.current_minute,
            true,
            snap,
            controller.default_event_duration_min(),
            controller.display_zone(),
        );
        (plan.date, plan.start_minute, plan.end_minute)
    } else if let Some(created) = inline_create.get() {
        (
            created.plan.date,
            created.plan.start_minute,
            created.plan.end_minute,
        )
    } else {
        return AnyView::new(());
    };

    let cols = days.get();
    let col_count = cols.len().max(1);
    let Some(col_idx) = cols.iter().position(|c| c.date == date) else {
        return AnyView::new(());
    };
    let dur_min = e_min.saturating_sub(s_min).max(1);
    let top = scale.minute_to_px(s_min);
    let height = ((f32::from(dur_min) / 60.0) * scale.px_per_hour - 2.0).max(16.0);
    let left_pct = (col_idx as f32) * (100.0 / col_count as f32);
    let width_pct = 100.0 / col_count as f32;
    let use_24h = controller.use_24h();
    let badge = format!(
        "{}–{} · {}",
        format_minutes_of_day(s_min, use_24h),
        format_minutes_of_day(e_min, use_24h),
        format_duration_minutes(i64::from(dur_min))
    );
    AnyView::new(view! {
        box(
            class = "cal-tl-ghost-slot",
            style:top = format!("{top:.1}px"),
            style:height = format!("{height:.1}px"),
            style:left = format!("{left_pct:.4}%"),
            style:width = format!("{width_pct:.4}%"),
        ) {
            box(class = "cal-tl-select-ghost") {
                text(class = "cal-tl-select-ghost__badge cal-tabular cal-ellipsis") { {badge} }
            }
        }
    })
}
