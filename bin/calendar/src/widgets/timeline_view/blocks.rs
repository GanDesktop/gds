//! Timed event block rendering, micro single-line pills, past-event dimming,
//! drag-move, and bottom-edge duration resize handlers for [`super::WeekView`] / [`super::DayView`].

use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::Tz;
use gds::ui::{IconName, IconProps, tooltip::HintTooltipProps};
use zgui::{
    prelude::*,
    view,
    vocab::{PointerButton, Role},
};

use super::{
    ActiveDrag, DRAG_THRESHOLD_PX, DragKind, create_popover::InlineCreateState,
    current_scale_untracked, pointer_to_slot,
};
use crate::{
    entities::{
        DayColumn, DragScopeChoice, EXACT_SNAP_MINUTES, EventStatus, ItipMethod, MoveTarget,
        ResizeTarget, Rgb, TimedBlock, plan_drag_move, plan_duration_resize,
    },
    features::{
        formatting::{accent_css, block_fill_css, border_css, event_tooltip_text},
        workspace_state::{CalendarController, RescheduleOp, SelectedEvent},
    },
    shared::time::format_minutes_of_day,
};

#[derive(Clone, Copy)]
pub(super) struct BlockRenderCtx {
    pub controller: CalendarController,
    pub scale: crate::entities::TimelineScale,
    pub use_24h: bool,
    pub zone: Tz,
    pub now_utc: DateTime<Utc>,
    pub cols_ref: NodeRef,
    pub days: Signal<Vec<DayColumn>, LocalStorage>,
    pub active_drag: RwSignal<Option<ActiveDrag>, LocalStorage>,
    pub inline_create: RwSignal<Option<InlineCreateState>, LocalStorage>,
    pub narrow_inspector: Signal<bool, LocalStorage>,
}

#[allow(clippy::too_many_lines)]
pub(super) fn render_block(
    ctx: &BlockRenderCtx,
    d: NaiveDate,
    block: TimedBlock,
    selected_ev: Option<&SelectedEvent>,
) -> AnyView {
    let controller = ctx.controller;
    let scale = ctx.scale;
    let use_24h = ctx.use_24h;
    let cols_ref = ctx.cols_ref;
    let days = ctx.days;
    let active_drag = ctx.active_drag;
    let inline_create = ctx.inline_create;
    let _ = ctx.narrow_inspector;

    let occ = block.occurrence;
    let col_info = controller.collection_for(&occ.event.calendar_id);
    let accent_rgb = col_info.as_ref().map(|c| c.color.hex).unwrap_or(Rgb {
        r: 0x3B,
        g: 0x82,
        b: 0xF6,
    });
    let cal_name = col_info
        .as_ref()
        .map(|c| c.display_name.as_str())
        .unwrap_or_else(|| occ.event.calendar_id.as_str());
    let read_only = col_info.as_ref().is_some_and(|c| c.read_only);
    let is_sel = selected_ev.is_some_and(|s| s.uid == occ.event.uid && s.key == occ.key);
    let is_past = occ.span.end_utc(ctx.zone) <= ctx.now_utc;
    let tentative = occ.event.status == EventStatus::Tentative;
    let cancelled = occ.event.status == EventStatus::Cancelled;
    let bg = block_fill_css(accent_rgb, is_sel, tentative);
    let bar = accent_css(accent_rgb);
    let bdr = border_css(accent_rgb, is_sel);

    let top = scale.minute_to_px(block.start_minute);
    let dur_min = block.end_minute.saturating_sub(block.start_minute).max(1);
    let height = ((f32::from(dur_min) / 60.0) * scale.px_per_hour - 2.0).max(16.0);
    let col_cnt = block.column_count.max(1) as f32;
    let left_pct = (block.column_index as f32) * (100.0 / col_cnt);
    let width_pct = 100.0 / col_cnt;

    let start_str = format_minutes_of_day(block.start_minute, use_24h);
    let time_str = format!(
        "{start_str}–{}",
        format_minutes_of_day(block.end_minute, use_24h)
    );
    let title = occ.event.summary.clone();
    let location = occ.event.location.clone();
    let has_conf = occ.event.conference_url.is_some();
    let is_rec = occ.event.is_recurring();
    let is_invite = occ.event.itip_method == Some(ItipMethod::Request);
    let micro_block = height < 26.0;
    let compact_block = !micro_block && height < 36.0;
    let narrow_block = block.column_count >= 3;
    let low_noise = controller.low_noise_mode();
    let show_time = !low_noise && !micro_block && !compact_block && !narrow_block;
    let show_meta = !low_noise
        && height >= 44.0
        && !narrow_block
        && (!location.is_empty() || has_conf || is_rec || is_invite);
    let show_badges = !low_noise && !narrow_block;
    let tip = event_tooltip_text(&occ, cal_name, use_24h);

    let dates_snapshot = move || -> Vec<NaiveDate> {
        days.with_untracked(|cols| cols.iter().map(|c| c.date).collect())
    };

    let drag_uid = occ.event.uid.clone();
    let drag_key = occ.key;
    let move_occ = occ.clone();
    let resize_occ = occ.clone();
    let click_occ = occ.clone();
    let ctx_occ = occ.clone();
    let start_min_i32 = i32::from(block.start_minute);
    let end_min_i32 = i32::from(block.end_minute);

    let title_cls = if narrow_block && !micro_block {
        "cal-tl-block__title cal-tl-block-title-narrow"
    } else {
        "cal-tl-block__title cal-ellipsis"
    };

    let body = if micro_block {
        AnyView::new(view! {
            row(class = "cal-tl-block__micro-row") {
                text(class = "cal-tl-block__title cal-ellipsis") { {title.clone()} }
                {(!narrow_block && !low_noise).then(|| AnyView::new(view! {
                    text(class = "cal-tl-block__micro-time cal-tabular") { {start_str} }
                }))}
            }
        })
    } else {
        AnyView::new(view! {
            column(class = "cal-tl-block__body") {
                row(class = "cal-tl-block__top") {
                    text(class = title_cls) { {title.clone()} }
                    {(show_badges && is_invite).then(|| AnyView::new(view! {
                        Icon(name = IconName::Bell, size = 11.0, class = "cal-tl-block__icon")
                    }))}
                    {(show_badges && is_rec).then(|| AnyView::new(view! {
                        Icon(name = IconName::RefreshCw, size = 11.0, class = "cal-tl-block__icon")
                    }))}
                }
                {show_time.then(|| AnyView::new(view! {
                    text(class = "cal-tl-block__time cal-tabular cal-ellipsis") {
                        {time_str.clone()}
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
            }
        })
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
                    class:cal-tl-block-past = is_past,
                    class:cal-tl-block-tentative = tentative,
                    class:cal-tl-block-cancelled = cancelled,
                    class:cal-tl-block-micro = micro_block,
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
                        inline_create.set(None);
                        if read_only {
                            return;
                        }
                        let scale_now = current_scale_untracked(controller);
                        let dates = dates_snapshot();
                        let (_, ptr_min) = pointer_to_slot(
                            &cols_ref,
                            &dates,
                            (ev.position.x.0, ev.position.y.0),
                            scale_now,
                        )
                        .unwrap_or((d, start_min_i32));
                        let grab_offset_min = (ptr_min - start_min_i32).max(0);
                        let snap = if ev.modifiers.alt() {
                            EXACT_SNAP_MINUTES
                        } else {
                            scale_now.snap_minutes
                        };
                        active_drag.set(Some(ActiveDrag {
                            occurrence: move_occ.clone(),
                            kind: DragKind::Move { grab_offset_min },
                            origin_px: (ev.position.x.0, ev.position.y.0),
                            engaged: false,
                            target_date: d,
                            target_minute: start_min_i32,
                            snap_minutes: snap,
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
                        let scale_now = current_scale_untracked(controller);
                        let dates = dates_snapshot();
                        let Some((target_date, ptr_min)) = pointer_to_slot(
                            &cols_ref,
                            &dates,
                            (ev.position.x.0, ev.position.y.0),
                            scale_now,
                        ) else {
                            return;
                        };
                        let snap = if ev.modifiers.alt() {
                            EXACT_SNAP_MINUTES
                        } else {
                            scale_now.snap_minutes
                        };
                        let start_min = ptr_min - grab_offset_min;
                        let zone = controller.prefs.snapshot().display_zone();
                        let plan = plan_drag_move(
                            &drag.occurrence,
                            MoveTarget::with_snap(target_date, start_min, snap),
                            zone,
                            DragScopeChoice::SingleOccurrence,
                        );
                        drag.engaged = true;
                        drag.target_date = target_date;
                        drag.target_minute = start_min;
                        drag.snap_minutes = snap;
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
                                let snap = if ev.modifiers.alt() {
                                    EXACT_SNAP_MINUTES
                                } else {
                                    drag.snap_minutes
                                };
                                controller.apply_timeline_reschedule(
                                    drag.occurrence,
                                    RescheduleOp::Move(MoveTarget::with_snap(
                                        drag.target_date,
                                        drag.target_minute,
                                        snap,
                                    )),
                                );
                            }
                        } else {
                            controller.select_occurrence(&click_occ, false);
                            if !controller.is_details_pane_active_untracked() {
                                controller
                                    .open_quick_peek_at(Some((ev.position.x.0, ev.position.y.0)));
                            }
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
                            controller.select_occurrence(&occ, false);
                            if !controller.is_details_pane_active_untracked() {
                                controller
                                    .open_quick_peek_at(Some((ev.position.x.0, ev.position.y.0)));
                            }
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
                    {body}
                    // Bottom-edge duration resize handle (respects configured snap; Alt=1m exact)
                    {(!read_only && height >= 26.0).then(|| AnyView::new(view! {
                        box(
                            class = "cal-tl-resize-handle",
                            on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                                if ev.button != Some(PointerButton::Primary) {
                                    return;
                                }
                                ev.stop_propagation();
                                inline_create.set(None);
                                let scale_now = current_scale_untracked(controller);
                                let snap = if ev.modifiers.alt() {
                                    EXACT_SNAP_MINUTES
                                } else {
                                    scale_now.snap_minutes
                                };
                                active_drag.set(Some(ActiveDrag {
                                    occurrence: resize_occ.clone(),
                                    kind: DragKind::Resize,
                                    origin_px: (ev.position.x.0, ev.position.y.0),
                                    engaged: true,
                                    target_date: d,
                                    target_minute: end_min_i32,
                                    snap_minutes: snap,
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
                                let snap = if ev.modifiers.alt() {
                                    EXACT_SNAP_MINUTES
                                } else {
                                    scale_now.snap_minutes
                                };
                                let zone = controller.prefs.snapshot().display_zone();
                                let plan = plan_duration_resize(
                                    &drag.occurrence,
                                    ResizeTarget::with_snap(ptr_min, snap),
                                    zone,
                                    DragScopeChoice::SingleOccurrence,
                                );
                                drag.target_minute = ptr_min;
                                drag.snap_minutes = snap;
                                drag.preview_span = plan.preview_span;
                                active_drag.set(Some(drag));
                            },
                            on:pointer_up = move |ev: &mut EventCx<'_, events::PointerUp>| {
                                let Some(drag) = active_drag.try_update(Option::take).flatten() else {
                                    return;
                                };
                                ev.release_pointer();
                                ev.stop_propagation();
                                let snap = if ev.modifiers.alt() {
                                    EXACT_SNAP_MINUTES
                                } else {
                                    drag.snap_minutes
                                };
                                controller.apply_timeline_reschedule(
                                    drag.occurrence,
                                    RescheduleOp::Resize(ResizeTarget::with_snap(
                                        drag.target_minute,
                                        snap,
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
}
