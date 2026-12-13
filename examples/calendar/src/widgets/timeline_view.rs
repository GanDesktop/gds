//! Week (7-day) and Day (1-day + summary) 24-hour timeline views with sweep-line overlap columns,
//! interactive pointer drag-to-move & bottom-edge duration resize, narrow 3-way wrapping, and hover tooltips.

mod header;

use chrono::{NaiveDate, Timelike as _};
use gds::{
    i18n::text_untracked as text,
    ui::{IconName, IconProps, tooltip::HintTooltipProps},
};
use zgui::{
    component,
    geom::{DevicePx, Point},
    include_css,
    prelude::*,
    reactive::RenderEffect,
    view,
    view::{ScrollBehavior, ScrollTarget, install_stylesheet},
    vocab::{PointerButton, Role},
};

use crate::{
    entities::{
        DateWindow, DayColumn, DaySummary, DayTimeline, DragScopeChoice, EventOccurrence,
        EventStatus, ItipMethod, MoveTarget, OccurrenceSpan, ResizeTarget, Rgb, SpanSegment,
        WeekTimeline, plan_drag_move, plan_duration_resize,
    },
    features::{
        formatting::{accent_css, block_fill_css, border_css, event_tooltip_text},
        workspace_state::{CalendarController, RescheduleOp},
    },
    shared::time::{
        format_hour, format_minutes_of_day, format_month_day, format_secondary_hour, short_tz_label,
    },
};

const SHEET: &str = "gds-calendar-timeline";
const CSS: &str = include_css!("timeline_view.css");
const HOUR_HEIGHT_PX: f32 = 52.0;
pub(super) const MAX_ALL_DAY_LANES: usize = 3;
const DEFAULT_SCROLL_HOUR: f32 = 6.75;
const DRAG_THRESHOLD_PX: f32 = 4.0;

#[derive(Clone, Copy, Debug)]
enum DragKind {
    Move { grab_offset_min: i32 },
    Resize,
}

#[derive(Clone, Debug)]
struct ActiveDrag {
    occurrence: EventOccurrence,
    kind: DragKind,
    origin_px: (f32, f32),
    engaged: bool,
    target_date: NaiveDate,
    target_minute: i32,
    preview_span: OccurrenceSpan,
    accent_rgb: Rgb,
}

fn node_css_bounds(node: &NodeRef) -> Option<(f32, f32, f32, f32)> {
    let rect = node.window_bounds()?;
    let scale = node.scale();
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    Some((
        rect.origin.x.0 / scale,
        rect.origin.y.0 / scale,
        rect.size.width.0 / scale,
        rect.size.height.0 / scale,
    ))
}

fn pointer_to_slot(
    cols_ref: &NodeRef,
    dates: &[NaiveDate],
    pos: (f32, f32),
) -> Option<(NaiveDate, i32)> {
    let (left, top, width, _) = node_css_bounds(cols_ref)?;
    if dates.is_empty() || width <= 1.0 {
        return None;
    }
    let rel_x = (pos.0 - left).clamp(0.0, (width - 1.0).max(0.0));
    let idx = ((rel_x / width) * dates.len() as f32).floor() as usize;
    let date = dates[idx.min(dates.len() - 1)];
    let rel_y = (pos.1 - top).clamp(0.0, 24.0 * HOUR_HEIGHT_PX);
    let minute = ((rel_y / HOUR_HEIGHT_PX) * 60.0).round() as i32;
    Some((date, minute))
}

#[component]
pub fn WeekView(
    controller: CalendarController,
    narrow_inspector: Signal<bool, LocalStorage>,
) -> impl IntoView {
    install_stylesheet(SHEET, CSS);
    let timeline = Signal::derive_local(move || {
        let anchor = controller.anchor_date.get();
        let ws = controller.week_start();
        let today = controller.today();
        let window = WeekTimeline::window(anchor, ws);
        let occs = controller.occurrences_in(window);
        WeekTimeline::build(&occs, anchor, ws, today)
    });
    let days = Signal::derive_local(move || timeline.get().days);
    let all_day = Signal::derive_local(move || timeline.get().all_day);
    let all_day_lanes = Signal::derive_local(move || timeline.get().all_day_lanes);
    let gutter_label = Signal::derive_local(move || {
        if controller.show_iso_weeks() {
            format!("W{:02}", timeline.get().iso_week)
        } else {
            short_tz_label(controller.display_zone())
        }
    });

    view! {
        TimelineShell(
            controller = controller,
            days = days,
            all_day = all_day,
            all_day_lanes = all_day_lanes,
            gutter_label = gutter_label,
            day_summary = Signal::stored_local(None),
            narrow_inspector = narrow_inspector,
        )
    }
}

#[component]
pub fn DayView(
    controller: CalendarController,
    narrow_inspector: Signal<bool, LocalStorage>,
) -> impl IntoView {
    install_stylesheet(SHEET, CSS);
    let timeline = Signal::derive_local(move || {
        let date = controller.anchor_date.get();
        let today = controller.today();
        let occs = controller.occurrences_in(DateWindow::single_day(date));
        DayTimeline::build(&occs, date, today)
    });
    let days = Signal::derive_local(move || vec![timeline.get().column]);
    let all_day = Signal::derive_local(move || timeline.get().all_day);
    let all_day_lanes = Signal::derive_local(move || timeline.get().all_day_lanes);
    let summary = Signal::derive_local(move || Some(timeline.get().summary));
    let gutter_label = Signal::derive_local(move || short_tz_label(controller.display_zone()));

    view! {
        TimelineShell(
            controller = controller,
            days = days,
            all_day = all_day,
            all_day_lanes = all_day_lanes,
            gutter_label = gutter_label,
            day_summary = summary,
            narrow_inspector = narrow_inspector,
        )
    }
}

#[allow(clippy::too_many_lines)]
#[component]
fn TimelineShell(
    controller: CalendarController,
    days: Signal<Vec<DayColumn>, LocalStorage>,
    all_day: Signal<Vec<SpanSegment>, LocalStorage>,
    all_day_lanes: Signal<usize, LocalStorage>,
    gutter_label: Signal<String, LocalStorage>,
    day_summary: Signal<Option<DaySummary>, LocalStorage>,
    narrow_inspector: Signal<bool, LocalStorage>,
) -> impl IntoView {
    let scroll_ref = NodeRef::new();
    let cols_ref = NodeRef::new();
    let active_drag: RwSignal<Option<ActiveDrag>, LocalStorage> = RwSignal::new_local(None);

    let scrolled_once = RwSignal::new_local(false);
    let auto_scroll = RenderEffect::new(move |_| {
        if scroll_ref.get().is_some() && !scrolled_once.get_untracked() {
            scrolled_once.set(true);
            let scale = scroll_ref.scale().max(1.0);
            let target_y = DEFAULT_SCROLL_HOUR * HOUR_HEIGHT_PX * scale;
            scroll_ref.scroll_to(
                ScrollTarget::Offset(Point::new(DevicePx(0.0), DevicePx(target_y))),
                ScrollBehavior::Instant,
            );
        }
    });
    on_cleanup_local(move || drop(auto_scroll));

    let dates_snapshot = move || -> Vec<NaiveDate> {
        days.with_untracked(|cols| cols.iter().map(|c| c.date).collect())
    };

    let dual_tz = Signal::derive_local(move || {
        if !controller.show_secondary_tz_gutter() {
            return None;
        }
        let primary = controller.display_zone();
        let secondary = controller.secondary_zone()?;
        (secondary != primary).then_some((primary, secondary))
    });

    view! {
        column(
            class = "cal-tl",
            class:cal-tl-dual-tz = move || dual_tz.get().is_some(),
        ) {
            // Optional Day Summary Strip (Day View only)
            {move || header::render_day_summary_strip(controller, day_summary)}

            // Sticky Day Header Row
            {header::render_sticky_day_header(controller, days, gutter_label, dual_tz)}

            // All-Day / Multi-Day Spanning Lane Tray
            {move || {
                header::render_all_day_tray(
                    controller,
                    days,
                    all_day,
                    all_day_lanes,
                    narrow_inspector,
                )
            }}

            // Scrollable 24-Hour Timeline Body
            scroll(node_ref = scroll_ref, class = "cal-tl-scroll") {
                row(
                    class = "cal-tl-grid",
                    style:height = format!("{:.0}px", 24.0 * HOUR_HEIGHT_PX),
                ) {
                    // Dual-Timezone Secondary + Primary Time Gutter
                    row(class = "cal-tl-gutter-group") {
                        {move || {
                            let Some((primary_tz, sec_tz)) = dual_tz.get() else {
                                return AnyView::new(());
                            };
                            let use_24h = controller.use_24h();
                            let ref_date = controller.anchor_date.get();
                            let cells: Vec<AnyView> = (0_u32..24)
                                .map(|hour| {
                                    let label = if hour == 0 {
                                        String::new()
                                    } else {
                                        format_secondary_hour(
                                            ref_date,
                                            hour,
                                            primary_tz,
                                            sec_tz,
                                            use_24h,
                                        )
                                    };
                                    AnyView::new(view! {
                                        box(
                                            class = "cal-tl-gutter__cell",
                                            style:height = format!("{HOUR_HEIGHT_PX:.0}px"),
                                        ) {
                                            text(class = "cal-tl-gutter__time cal-tl-gutter__time-sec cal-tabular") { {label} }
                                        }
                                    })
                                })
                                .collect();
                            AnyView::new(view! {
                                column(class = "cal-tl-sec-gutter") { {cells} }
                            })
                        }}
                        column(class = "cal-tl-gutter") {
                            {move || {
                                let use_24h = controller.use_24h();
                                (0_u32..24)
                                    .map(|hour| {
                                        let label = if hour == 0 {
                                            String::new()
                                        } else {
                                            format_hour(hour, use_24h)
                                        };
                                        AnyView::new(view! {
                                            box(
                                                class = "cal-tl-gutter__cell",
                                                style:height = format!("{HOUR_HEIGHT_PX:.0}px"),
                                            ) {
                                                text(class = "cal-tl-gutter__time cal-tabular") { {label} }
                                            }
                                        })
                                    })
                                    .collect::<Vec<_>>()
                            }}
                        }
                    }

                    // Day Columns (1 for Day, 7 for Week) + Live Drag/Resize Ghost Layer
                    box(node_ref = cols_ref, class = "cal-tl-columns-wrap") {
                        row(class = "cal-tl-columns") {
                            {move || {
                                let cols = days.get();
                                let use_24h = controller.use_24h();
                                let selected_ev = controller.selected.get();
                                let now_min = controller.current_minute_of_day();
                                let now_top = (f32::from(now_min) / 60.0) * HOUR_HEIGHT_PX;

                                cols.into_iter()
                                    .map(|col| {
                                        let d = col.date;
                                        let slots: Vec<AnyView> = (0_u32..24)
                                            .map(|hour| {
                                                let a11y_slot = format!(
                                                    "{} · {} {}",
                                                    text("cal-new-event"),
                                                    format_month_day(d),
                                                    format_hour(hour, use_24h)
                                                );
                                                AnyView::new(view! {
                                                    box(
                                                        class = "cal-tl-slot",
                                                        style:height = format!("{HOUR_HEIGHT_PX:.0}px"),
                                                        a11y:role = Role::Button,
                                                        a11y:label = a11y_slot,
                                                        on:click = move |_| controller.open_create_at(d, hour),
                                                        on:context_menu = move |ev: &mut EventCx<'_, events::ContextMenu>| {
                                                            ev.prevent_default();
                                                            ev.stop_propagation();
                                                            controller.open_cell_context_menu(
                                                                d,
                                                                Some(hour),
                                                                (ev.position.x.0, ev.position.y.0),
                                                            );
                                                        },
                                                    ) {
                                                        box(class = "cal-tl-slot__half") {}
                                                    }
                                                })
                                            })
                                            .collect();

                                        let blocks: Vec<AnyView> = col
                                            .blocks
                                            .into_iter()
                                            .map(|block| {
                                                let occ = block.occurrence;
                                                let col_info = controller.collection_for(&occ.event.calendar_id);
                                                let accent_rgb = col_info
                                                    .as_ref()
                                                    .map(|c| c.color.hex)
                                                    .unwrap_or(Rgb { r: 0x3B, g: 0x82, b: 0xF6 });
                                                let cal_name = col_info
                                                    .as_ref()
                                                    .map(|c| c.display_name.as_str())
                                                    .unwrap_or_else(|| occ.event.calendar_id.as_str());
                                                let read_only = col_info.as_ref().is_some_and(|c| c.read_only);
                                                let is_sel = selected_ev.as_ref().is_some_and(|s| {
                                                    s.uid == occ.event.uid && s.key == occ.key
                                                });
                                                let tentative = occ.event.status == EventStatus::Tentative;
                                                let cancelled = occ.event.status == EventStatus::Cancelled;
                                                let bg = block_fill_css(accent_rgb, is_sel, tentative);
                                                let bar = accent_css(accent_rgb);
                                                let bdr = border_css(accent_rgb, is_sel);

                                                let top = (f32::from(block.start_minute) / 60.0) * HOUR_HEIGHT_PX;
                                                let dur_min = block.end_minute.saturating_sub(block.start_minute).max(20);
                                                let height = ((f32::from(dur_min) / 60.0) * HOUR_HEIGHT_PX - 2.0).max(22.0);
                                                let col_cnt = block.column_count.max(1) as f32;
                                                let left_pct = (block.column_index as f32) * (100.0 / col_cnt);
                                                let width_pct = 100.0 / col_cnt;

                                                let time_str = format!(
                                                    "{}–{}",
                                                    format_minutes_of_day(block.start_minute, use_24h),
                                                    format_minutes_of_day(block.end_minute, use_24h)
                                                );
                                                let title = occ.event.summary.clone();
                                                let location = occ.event.location.clone();
                                                let has_conf = occ.event.conference_url.is_some();
                                                let is_rec = occ.event.is_recurring();
                                                let is_invite = occ.event.itip_method == Some(ItipMethod::Request);
                                                let compact_block = height < 34.0;
                                                let narrow_block = block.column_count >= 3;
                                                let show_time = !compact_block && !narrow_block;
                                                let show_meta = height >= 44.0
                                                    && !narrow_block
                                                    && (!location.is_empty() || has_conf || is_rec || is_invite);
                                                let show_badges = !narrow_block;
                                                let tip = event_tooltip_text(&occ, cal_name, use_24h);

                                                let drag_uid = occ.event.uid.clone();
                                                let drag_key = occ.key;
                                                let move_occ = occ.clone();
                                                let resize_occ = occ.clone();
                                                let click_occ = occ.clone();
                                                let ctx_occ = occ.clone();
                                                let start_min_i32 = i32::from(block.start_minute);
                                                let end_min_i32 = i32::from(block.end_minute);

                                                let title_cls = if narrow_block {
                                                    "cal-tl-block__title cal-tl-block-title-narrow"
                                                } else {
                                                    "cal-tl-block__title cal-ellipsis"
                                                };

                                                AnyView::new(view! {
                                                    box(
                                                        class = "cal-tl-block-slot",
                                                        style:top = format!("{top:.1}px"),
                                                        style:height = format!("{height:.1}px"),
                                                        style:left = format!("{left_pct:.4}%"),
                                                        style:width = format!("{width_pct:.4}%"),
                                                    ) {
                                                        HintTooltip(
                                                            text = Signal::stored_local(tip),
                                                            trigger_class = "cal-tl-block-trigger",
                                                        ) {
                                                            column(
                                                                class = "cal-tl-block",
                                                                class:cal-tl-block-selected = is_sel,
                                                                class:cal-tl-block-tentative = tentative,
                                                                class:cal-tl-block-cancelled = cancelled,
                                                                class:cal-tl-block-compact = compact_block,
                                                                class:cal-tl-block-narrow = narrow_block,
                                                                class:cal-tl-block-dragging = move || {
                                                                    active_drag.with(|st| {
                                                                        st.as_ref().is_some_and(|a| {
                                                                            a.engaged
                                                                                && a.occurrence.event.uid == drag_uid
                                                                                && a.occurrence.key == drag_key
                                                                        })
                                                                    })
                                                                },
                                                                style:background-color = bg,
                                                                style:border-color = bdr,
                                                                style:border-left-color = bar,
                                                                a11y:role = Role::Button,
                                                                a11y:label = format!("{title}, {time_str}"),
                                                                on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                                                                    if ev.button != Some(PointerButton::Primary) {
                                                                        return;
                                                                    }
                                                                    ev.stop_propagation();
                                                                    if read_only {
                                                                        return;
                                                                    }
                                                                    let dates = dates_snapshot();
                                                                    let (_, ptr_min) = pointer_to_slot(
                                                                        &cols_ref,
                                                                        &dates,
                                                                        (ev.position.x.0, ev.position.y.0),
                                                                    )
                                                                    .unwrap_or((d, start_min_i32));
                                                                    let grab_offset_min = (ptr_min - start_min_i32).max(0);
                                                                    active_drag.set(Some(ActiveDrag {
                                                                        occurrence: move_occ.clone(),
                                                                        kind: DragKind::Move { grab_offset_min },
                                                                        origin_px: (ev.position.x.0, ev.position.y.0),
                                                                        engaged: false,
                                                                        target_date: d,
                                                                        target_minute: start_min_i32,
                                                                        preview_span: move_occ.span,
                                                                        accent_rgb,
                                                                    }));
                                                                    ev.capture_pointer();
                                                                },
                                                                on:pointer_move = move |ev: &mut EventCx<'_, events::PointerMove>| {
                                                                    let Some(mut drag) = active_drag.get_untracked() else {
                                                                        return;
                                                                    };
                                                                    let DragKind::Move { grab_offset_min } = drag.kind else {
                                                                        return;
                                                                    };
                                                                    let dx = ev.position.x.0 - drag.origin_px.0;
                                                                    let dy = ev.position.y.0 - drag.origin_px.1;
                                                                    if !drag.engaged && (dx * dx + dy * dy).sqrt() < DRAG_THRESHOLD_PX {
                                                                        return;
                                                                    }
                                                                    let dates = dates_snapshot();
                                                                    let Some((target_date, ptr_min)) = pointer_to_slot(
                                                                        &cols_ref,
                                                                        &dates,
                                                                        (ev.position.x.0, ev.position.y.0),
                                                                    ) else {
                                                                        return;
                                                                    };
                                                                    let start_min = ptr_min - grab_offset_min;
                                                                    let zone = controller.prefs.snapshot().display_zone();
                                                                    let plan = plan_drag_move(
                                                                        &drag.occurrence,
                                                                        MoveTarget::snapped(target_date, start_min),
                                                                        zone,
                                                                        DragScopeChoice::SingleOccurrence,
                                                                    );
                                                                    drag.engaged = true;
                                                                    drag.target_date = target_date;
                                                                    drag.target_minute = start_min;
                                                                    drag.preview_span = plan.preview_span;
                                                                    active_drag.set(Some(drag));
                                                                },
                                                                on:pointer_up = move |ev: &mut EventCx<'_, events::PointerUp>| {
                                                                    let Some(drag) = active_drag.try_update(Option::take).flatten() else {
                                                                        return;
                                                                    };
                                                                    ev.release_pointer();
                                                                    ev.stop_propagation();
                                                                    if drag.engaged {
                                                                        if let DragKind::Move { .. } = drag.kind {
                                                                            controller.apply_timeline_reschedule(
                                                                                drag.occurrence,
                                                                                RescheduleOp::Move(MoveTarget::snapped(
                                                                                    drag.target_date,
                                                                                    drag.target_minute,
                                                                                )),
                                                                            );
                                                                        }
                                                                    } else {
                                                                        controller.select_occurrence(
                                                                            &click_occ,
                                                                            narrow_inspector.get_untracked(),
                                                                        );
                                                                    }
                                                                },
                                                                on:pointer_cancel = move |ev: &mut EventCx<'_, events::PointerCancel>| {
                                                                    if active_drag.get_untracked().is_some() {
                                                                        active_drag.set(None);
                                                                        ev.release_pointer();
                                                                    }
                                                                },
                                                                on:click = move |ev: &mut EventCx<'_, events::Click>| {
                                                                    ev.stop_propagation();
                                                                    if read_only {
                                                                        controller.select_occurrence(
                                                                            &occ,
                                                                            narrow_inspector.get_untracked(),
                                                                        );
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
                                                                row(class = "cal-tl-block__top") {
                                                                    text(class = title_cls) { {title} }
                                                                    {(show_badges && is_invite).then(|| AnyView::new(view! {
                                                                        Icon(name = IconName::Bell, size = 11.0, class = "cal-tl-block__icon")
                                                                    }))}
                                                                    {(show_badges && is_rec).then(|| AnyView::new(view! {
                                                                        Icon(name = IconName::RefreshCw, size = 11.0, class = "cal-tl-block__icon")
                                                                    }))}
                                                                }
                                                                {show_time.then(|| AnyView::new(view! {
                                                                    text(class = "cal-tl-block__time cal-tabular cal-ellipsis") {
                                                                        {time_str}
                                                                    }
                                                                }))}
                                                                {show_meta.then(|| AnyView::new(view! {
                                                                    row(class = "cal-tl-block__meta") {
                                                                        {has_conf.then(|| AnyView::new(view! {
                                                                            Icon(name = IconName::Video, size = 11.0, class = "cal-muted")
                                                                        }))}
                                                                        {(!location.is_empty()).then(|| AnyView::new(view! {
                                                                            text(class = "cal-tl-block__loc cal-ellipsis") { {location} }
                                                                        }))}
                                                                    }
                                                                }))}
                                                                // Bottom-edge duration resize handle (15-min snap)
                                                                {(!read_only && height >= 26.0).then(|| AnyView::new(view! {
                                                                    box(
                                                                        class = "cal-tl-resize-handle",
                                                                        on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                                                                            if ev.button != Some(PointerButton::Primary) {
                                                                                return;
                                                                            }
                                                                            ev.stop_propagation();
                                                                            active_drag.set(Some(ActiveDrag {
                                                                                occurrence: resize_occ.clone(),
                                                                                kind: DragKind::Resize,
                                                                                origin_px: (ev.position.x.0, ev.position.y.0),
                                                                                engaged: true,
                                                                                target_date: d,
                                                                                target_minute: end_min_i32,
                                                                                preview_span: resize_occ.span,
                                                                                accent_rgb,
                                                                            }));
                                                                            ev.capture_pointer();
                                                                        },
                                                                        on:pointer_move = move |ev: &mut EventCx<'_, events::PointerMove>| {
                                                                            let Some(mut drag) = active_drag.get_untracked() else {
                                                                                return;
                                                                            };
                                                                            if !matches!(drag.kind, DragKind::Resize) {
                                                                                return;
                                                                            }
                                                                            let dates = dates_snapshot();
                                                                            let Some((_, ptr_min)) = pointer_to_slot(
                                                                                &cols_ref,
                                                                                &dates,
                                                                                (ev.position.x.0, ev.position.y.0),
                                                                            ) else {
                                                                                return;
                                                                            };
                                                                            let zone = controller.prefs.snapshot().display_zone();
                                                                            let plan = plan_duration_resize(
                                                                                &drag.occurrence,
                                                                                ResizeTarget::snapped(ptr_min),
                                                                                zone,
                                                                                DragScopeChoice::SingleOccurrence,
                                                                            );
                                                                            drag.target_minute = ptr_min;
                                                                            drag.preview_span = plan.preview_span;
                                                                            active_drag.set(Some(drag));
                                                                        },
                                                                        on:pointer_up = move |ev: &mut EventCx<'_, events::PointerUp>| {
                                                                            let Some(drag) = active_drag.try_update(Option::take).flatten() else {
                                                                                return;
                                                                            };
                                                                            ev.release_pointer();
                                                                            ev.stop_propagation();
                                                                            controller.apply_timeline_reschedule(
                                                                                drag.occurrence,
                                                                                RescheduleOp::Resize(ResizeTarget::snapped(
                                                                                    drag.target_minute,
                                                                                )),
                                                                            );
                                                                        },
                                                                        on:pointer_cancel = move |ev: &mut EventCx<'_, events::PointerCancel>| {
                                                                            if active_drag.get_untracked().is_some() {
                                                                                active_drag.set(None);
                                                                                ev.release_pointer();
                                                                            }
                                                                        },
                                                                        on:click = move |ev: &mut EventCx<'_, events::Click>| {
                                                                            ev.stop_propagation();
                                                                        },
                                                                    ) {
                                                                        box(class = "cal-tl-resize-grip") {}
                                                                    }
                                                                }))}
                                                            }
                                                        }
                                                    }
                                                })
                                            })
                                            .collect();

                                        let now_line = if col.is_today {
                                            AnyView::new(view! {
                                                box(
                                                    class = "cal-tl-now",
                                                    style:top = format!("{now_top:.1}px"),
                                                    a11y:hidden = true,
                                                ) {
                                                    box(class = "cal-tl-now__dot") {}
                                                }
                                            })
                                        } else {
                                            AnyView::new(())
                                        };

                                        AnyView::new(view! {
                                            box(
                                                class = "cal-tl-col",
                                                class:cal-tl-col-today = col.is_today,
                                            ) {
                                                column(class = "cal-tl-slots") { {slots} }
                                                {blocks}
                                                {now_line}
                                            }
                                        })
                                    })
                                    .collect::<Vec<_>>()
                            }}
                        }

                        // Translucent Snapped Drag/Resize Ghost Preview Layer (does not remount blocks!)
                        box(class = "cal-tl-ghost-layer", a11y:hidden = true) {
                            {move || {
                                let Some(drag) = active_drag.get().filter(|d| d.engaged) else {
                                    return AnyView::new(());
                                };
                                let OccurrenceSpan::Timed { start, end } = drag.preview_span else {
                                    return AnyView::new(());
                                };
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
                                    ((end.hour() * 60 + end.minute()) as u16).max(s_min + 15)
                                };
                                let top = (f32::from(s_min) / 60.0) * HOUR_HEIGHT_PX;
                                let height = ((f32::from(e_min - s_min) / 60.0) * HOUR_HEIGHT_PX - 2.0).max(22.0);
                                let left_pct = (col_idx as f32) * (100.0 / col_count as f32);
                                let width_pct = 100.0 / col_count as f32;
                                let use_24h = controller.use_24h();
                                let range_label = format!(
                                    "{}–{}",
                                    format_minutes_of_day(s_min, use_24h),
                                    format_minutes_of_day(e_min, use_24h)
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
                                            text(class = "cal-tl-block__time cal-tabular") {
                                                {range_label}
                                            }
                                        }
                                    }
                                })
                            }}
                        }
                    }
                }
            }
        }
    }
}
