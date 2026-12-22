//! Week (7-day) and Day (1-day + summary) 24-hour timeline views with adaptive zoom scale,
//! sweep-line overlap columns, blank-space drag-to-create inline input, past-event dimming,
//! live minute-boundary "Now" ticker, and pointer drag-to-move / bottom-edge duration resize.

mod blocks;
mod create_popover;
mod header;
mod overlays;

use chrono::NaiveDate;
use gds::i18n::text_untracked as text;
use zgui::{
    component,
    geom::{DevicePx, Point},
    include_css,
    prelude::*,
    reactive::RenderEffect,
    view,
    view::{ScrollBehavior, ScrollTarget, install_stylesheet},
    vocab::{PointerButton, Role, ScrollDelta},
};

use self::{
    blocks::BlockRenderCtx,
    create_popover::{InlineCreatePopoverProps, InlineCreateState},
};
use crate::{
    entities::{
        DateWindow, DayColumn, DaySummary, DayTimeline, EXACT_SNAP_MINUTES, EventOccurrence,
        OccurrenceSpan, Rgb, SpanSegment, TimelineScale, WeekTimeline, plan_drag_create,
    },
    features::workspace_state::CalendarController,
    shared::time::{format_hour, format_month_day, format_secondary_hour, short_tz_label},
};

const SHEET: &str = "gds-calendar-timeline";
const CSS: &str = include_css!("timeline_view.css");
pub(super) const MAX_ALL_DAY_LANES: usize = 3;
const DEFAULT_SCROLL_HOUR: f32 = 6.75;
pub(super) const DRAG_THRESHOLD_PX: f32 = 4.0;

#[derive(Clone, Copy, Debug)]
pub(super) enum DragKind {
    Move { grab_offset_min: i32 },
    Resize,
}

#[derive(Clone, Debug)]
pub(super) struct ActiveDrag {
    pub occurrence: EventOccurrence,
    pub kind: DragKind,
    pub origin_px: (f32, f32),
    pub engaged: bool,
    pub target_date: NaiveDate,
    pub target_minute: i32,
    pub snap_minutes: u16,
    pub preview_span: OccurrenceSpan,
    pub accent_rgb: Rgb,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ActiveBlankSelect {
    pub date: NaiveDate,
    pub anchor_minute: i32,
    pub current_minute: i32,
    pub origin_px: (f32, f32),
    pub dragged: bool,
    pub alt_exact: bool,
}

pub(super) fn node_css_bounds(node: &NodeRef) -> Option<(f32, f32, f32, f32)> {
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

pub(super) fn pointer_to_slot(
    cols_ref: &NodeRef,
    dates: &[NaiveDate],
    pos: (f32, f32),
    scale: TimelineScale,
) -> Option<(NaiveDate, i32)> {
    let (left, top, width, _) = node_css_bounds(cols_ref)?;
    if dates.is_empty() || width <= 1.0 {
        return None;
    }
    let rel_x = (pos.0 - left).clamp(0.0, (width - 1.0).max(0.0));
    let idx = ((rel_x / width) * dates.len() as f32).floor() as usize;
    let date = dates[idx.min(dates.len() - 1)];
    let rel_y = (pos.1 - top).clamp(0.0, scale.total_height_px());
    Some((date, scale.px_to_minute(rel_y)))
}

pub(super) fn current_scale_untracked(controller: CalendarController) -> TimelineScale {
    let prefs = controller.prefs.snapshot();
    TimelineScale::new(prefs.timeline_px_per_hour, prefs.timeline_snap_minutes)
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
    let active_select: RwSignal<Option<ActiveBlankSelect>, LocalStorage> =
        RwSignal::new_local(None);
    let inline_create: RwSignal<Option<InlineCreateState>, LocalStorage> =
        RwSignal::new_local(None);
    let inline_gen: RwSignal<u64, LocalStorage> = RwSignal::new_local(0);
    let now_tick: RwSignal<u64, LocalStorage> = RwSignal::new_local(0);

    if !controller.is_headless() {
        overlays::start_now_clock(now_tick);
    }

    let scrolled_once = RwSignal::new_local(false);
    let auto_scroll = RenderEffect::new(move |_| {
        if scroll_ref.get().is_some() && !scrolled_once.get_untracked() {
            scrolled_once.set(true);
            let dpi_scale = scroll_ref.scale().max(1.0);
            let tl_scale = current_scale_untracked(controller);
            let target_y = DEFAULT_SCROLL_HOUR * tl_scale.px_per_hour * dpi_scale;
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
            {move || header::render_day_summary_strip(controller, day_summary)}
            {header::render_sticky_day_header(controller, days, gutter_label, dual_tz)}
            {move || {
                header::render_all_day_tray(
                    controller,
                    days,
                    all_day,
                    all_day_lanes,
                    narrow_inspector,
                )
            }}

            // Scrollable 24-Hour Timeline Body (Ctrl+Wheel zooms vertically)
            scroll(
                node_ref = scroll_ref,
                class = "cal-tl-scroll",
                on:wheel = move |ev: &mut EventCx<'_, events::Wheel>| {
                    if !ev.modifiers.control() {
                        return;
                    }
                    let dy = match ev.delta {
                        ScrollDelta::Lines { y, .. } => y,
                        ScrollDelta::Pixels(px) => px.height.0,
                        _ => 0.0,
                    };
                    if dy < -0.01 {
                        controller.zoom_timeline_in();
                        ev.prevent_default();
                        ev.stop_propagation();
                    } else if dy > 0.01 {
                        controller.zoom_timeline_out();
                        ev.prevent_default();
                        ev.stop_propagation();
                    }
                },
            ) {
                row(
                    class = "cal-tl-grid",
                    style:height = move || Some(format!("{:.1}px", controller.timeline_scale().total_height_px())),
                ) {
                    row(class = "cal-tl-gutter-group") {
                        {move || {
                            let Some((primary_tz, sec_tz)) = dual_tz.get() else {
                                return AnyView::new(());
                            };
                            let scale = controller.timeline_scale();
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
                                            style:height = format!("{:.1}px", scale.px_per_hour),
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
                                let scale = controller.timeline_scale();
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
                                                style:height = format!("{:.1}px", scale.px_per_hour),
                                            ) {
                                                text(class = "cal-tl-gutter__time cal-tabular") { {label} }
                                            }
                                        })
                                    })
                                    .collect::<Vec<_>>()
                            }}
                        }
                    }

                    box(node_ref = cols_ref, class = "cal-tl-columns-wrap") {
                        row(class = "cal-tl-columns") {
                            {move || {
                                let _tick = now_tick.get();
                                let scale = controller.timeline_scale();
                                let ticks = scale.sub_hour_ticks();
                                let cols = days.get();
                                let use_24h = controller.use_24h();
                                let selected_ev = controller.selected.get();
                                let now_utc = controller.now_utc();
                                let zone = controller.display_zone();
                                let now_min = controller.current_minute_of_day();
                                let now_top = scale.minute_to_px(now_min);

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
                                                let tick_views: Vec<AnyView> = ticks
                                                    .iter()
                                                    .map(|&m| {
                                                        let pct = (f32::from(m) / 60.0) * 100.0;
                                                        AnyView::new(view! {
                                                            box(
                                                                class = "cal-tl-slot__tick",
                                                                style:top = format!("{pct:.4}%"),
                                                                a11y:hidden = true,
                                                            ) {}
                                                        })
                                                    })
                                                    .collect();
                                                AnyView::new(view! {
                                                    box(
                                                        class = "cal-tl-slot",
                                                        style:height = format!("{:.1}px", scale.px_per_hour),
                                                        a11y:role = Role::Button,
                                                        a11y:label = a11y_slot,
                                                        on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                                                            if ev.button != Some(PointerButton::Primary) {
                                                                return;
                                                            }
                                                            ev.stop_propagation();
                                                            inline_create.set(None);
                                                            let scale_now = current_scale_untracked(controller);
                                                            let dates = dates_snapshot();
                                                            let (ptr_date, ptr_min) = pointer_to_slot(
                                                                &cols_ref,
                                                                &dates,
                                                                (ev.position.x.0, ev.position.y.0),
                                                                scale_now,
                                                            )
                                                            .unwrap_or((d, (hour * 60) as i32));
                                                            active_select.set(Some(ActiveBlankSelect {
                                                                date: ptr_date,
                                                                anchor_minute: ptr_min,
                                                                current_minute: ptr_min,
                                                                origin_px: (ev.position.x.0, ev.position.y.0),
                                                                dragged: false,
                                                                alt_exact: ev.modifiers.alt(),
                                                            }));
                                                            ev.capture_pointer();
                                                        },
                                                        on:pointer_move = move |ev: &mut EventCx<'_, events::PointerMove>| {
                                                            let Some(mut sel) = active_select.get_untracked() else {
                                                                return;
                                                            };
                                                            let scale_now = current_scale_untracked(controller);
                                                            let dates = dates_snapshot();
                                                            let Some((_, ptr_min)) = pointer_to_slot(
                                                                &cols_ref,
                                                                &dates,
                                                                (ev.position.x.0, ev.position.y.0),
                                                                scale_now,
                                                            ) else {
                                                                return;
                                                            };
                                                            let dx = ev.position.x.0 - sel.origin_px.0;
                                                            let dy = ev.position.y.0 - sel.origin_px.1;
                                                            if !sel.dragged && (dx * dx + dy * dy).sqrt() >= DRAG_THRESHOLD_PX {
                                                                sel.dragged = true;
                                                            }
                                                            sel.current_minute = ptr_min;
                                                            sel.alt_exact = ev.modifiers.alt();
                                                            active_select.set(Some(sel));
                                                        },
                                                        on:pointer_up = move |ev: &mut EventCx<'_, events::PointerUp>| {
                                                            let Some(sel) = active_select.try_update(Option::take).flatten() else {
                                                                return;
                                                            };
                                                            ev.release_pointer();
                                                            ev.stop_propagation();
                                                            let prefs = controller.prefs.snapshot();
                                                            let scale_now = TimelineScale::new(
                                                                prefs.timeline_px_per_hour,
                                                                prefs.timeline_snap_minutes,
                                                            );
                                                            let snap = if ev.modifiers.alt() {
                                                                EXACT_SNAP_MINUTES
                                                            } else {
                                                                scale_now.snap_minutes
                                                            };
                                                            let plan = plan_drag_create(
                                                                sel.date,
                                                                sel.anchor_minute,
                                                                sel.current_minute,
                                                                sel.dragged,
                                                                snap,
                                                                prefs.default_event_duration_min.max(1),
                                                                prefs.display_zone(),
                                                            );
                                                            let dates = dates_snapshot();
                                                            let anchor = overlays::selection_anchor_rect(
                                                                &cols_ref,
                                                                &dates,
                                                                plan.date,
                                                                plan.start_minute,
                                                                plan.end_minute,
                                                                scale_now,
                                                                (ev.position.x.0, ev.position.y.0),
                                                            );
                                                            let next_gen = inline_gen.get_untracked().wrapping_add(1);
                                                            inline_gen.set(next_gen);
                                                            inline_create.set(Some(InlineCreateState {
                                                                plan,
                                                                anchor,
                                                                generation: next_gen,
                                                            }));
                                                        },
                                                        on:pointer_cancel = move |ev: &mut EventCx<'_, events::PointerCancel>| {
                                                            if active_select.get_untracked().is_some() {
                                                                active_select.set(None);
                                                                ev.release_pointer();
                                                            }
                                                        },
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
                                                        {tick_views}
                                                    }
                                                })
                                            })
                                            .collect();

                                        let ctx = BlockRenderCtx {
                                            controller,
                                            scale,
                                            use_24h,
                                            zone,
                                            now_utc,
                                            cols_ref,
                                            days,
                                            active_drag,
                                            inline_create,
                                            narrow_inspector,
                                        };
                                        let block_views: Vec<AnyView> = col
                                            .blocks
                                            .into_iter()
                                            .map(|block| blocks::render_block(&ctx, d, block, selected_ev.as_ref()))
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
                                                {block_views}
                                                {now_line}
                                            }
                                        })
                                    })
                                    .collect::<Vec<_>>()
                            }}
                        }

                        box(class = "cal-tl-ghost-layer", a11y:hidden = true) {
                            {move || overlays::render_drag_ghost(controller, days, active_drag)}
                            {move || overlays::render_select_ghost(controller, days, active_select, inline_create)}
                        }
                    }
                }
            }

            InlineCreatePopover(controller = controller, state = inline_create)
        }
    }
}
