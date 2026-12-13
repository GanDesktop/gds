//! Non-modal `Space` Quick-Peek Popover placed via `entities::positioner::place_popup`
//! (`xdg_positioner` anchor/gravity + `flip_x | slide_y | resize_y`).

use gds::{
    app::ui::register_transient_dismissal,
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName, IconProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
    },
};
use zgui::{
    component, include_css,
    prelude::*,
    reactive::on_cleanup_local,
    view,
    view::{OverlayLayer, Portal, install_stylesheet},
    vocab::Role,
};

use crate::{
    entities::{EventStatus, ItipMethod, PartStat, PositionerSpec, Rect, Size, place_popup},
    features::{
        formatting::{accent_css, format_secondary_tz, format_span_summary},
        workspace_state::CalendarController,
    },
    shared::time::format_duration_minutes,
};

const SHEET: &str = "gds-calendar-quick-peek";
const CSS: &str = include_css!("quick_peek.css");
const POPOVER_W: f32 = 336.0;
const POPOVER_H: f32 = 272.0;

#[component]
pub fn QuickPeekPopover(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let dismiss_guard = register_transient_dismissal(move || {
        if controller.quick_peek.get_untracked().is_some() {
            controller.quick_peek.set(None);
        }
    });
    on_cleanup_local(move || drop(dismiss_guard));

    let win_size = try_use_window().map(|w| w.size());

    Portal::new(move || {
        AnyView::new(view! {
            box(class = "cal-peek-portal") {
                {move || {
                    let Some((ax, ay)) = controller.quick_peek.get() else {
                        return AnyView::new(());
                    };
                    let Some(occ) = controller.selected_occurrence() else {
                        return AnyView::new(());
                    };
                    let (vw, vh) = win_size.map_or(
                        (
                            gds::ui::window::INITIAL_WIDTH,
                            gds::ui::window::INITIAL_HEIGHT,
                        ),
                        |s| {
                            let sz = s.get();
                            (sz.width.0, sz.height.0)
                        },
                    );
                    let viewport = Rect::new(0.0, 0.0, vw, vh);
                    let anchor = Rect::new(ax, ay, 24.0, 24.0);
                    let placed = place_popup(
                        viewport,
                        anchor,
                        Size::new(POPOVER_W, POPOVER_H),
                        PositionerSpec::quick_peek(),
                    );

                    let event = occ.event.clone();
                    let col = controller.collection_for(&event.calendar_id);
                    let cal_name = col
                        .as_ref()
                        .map(|c| c.display_name.clone())
                        .unwrap_or_else(|| event.calendar_id.to_string());
                    let cal_accent = col
                        .as_ref()
                        .map(|c| accent_css(c.color.hex))
                        .unwrap_or_else(|| "#3B82F6".to_owned());
                    let read_only = col.as_ref().is_some_and(|c| c.read_only);
                    let use_24h = controller.use_24h();
                    let span_text = format_span_summary(&occ.span, use_24h);
                    let duration_text = if event.timing.is_all_day() {
                        None
                    } else {
                        Some(format_duration_minutes(event.timing.duration().num_minutes()))
                    };
                    let secondary_readout = controller
                        .secondary_zone()
                        .and_then(|tz| format_secondary_tz(&occ.span, tz, use_24h));

                    let user_email = controller.user_email();
                    let my_stat = event.attendee(&user_email).map(|a| a.partstat);
                    let show_rsvp =
                        event.itip_method == Some(ItipMethod::Request) || my_stat.is_some();
                    let status_badge = match event.status {
                        EventStatus::Confirmed if event.itip_method == Some(ItipMethod::Request) => {
                            Some((text("cal-status-invitation"), "cal-badge cal-badge--accent"))
                        }
                        EventStatus::Tentative => {
                            Some((text("cal-tentative"), "cal-badge cal-badge--warning"))
                        }
                        EventStatus::Cancelled => {
                            Some((text("cal-status-cancelled"), "cal-badge cal-badge--error"))
                        }
                        EventStatus::Confirmed => None,
                    };

                    let summary = event.summary.clone();
                    let location = event.location.clone();
                    let conf_url = event.conference_url.clone();
                    let notes = event.description.clone();

                    AnyView::new(view! {
                        box(
                            class = "cal-peek-backdrop",
                            on:pointer_down = move |_| controller.quick_peek.set(None),
                        ) {
                            column(
                                class = "cal-peek-card",
                                style:left = format!("{:.1}px", placed.rect.x),
                                style:top = format!("{:.1}px", placed.rect.y),
                                style:width = format!("{:.1}px", placed.rect.width),
                                style:max-height = format!("{:.1}px", placed.rect.height.max(180.0)),
                                a11y:role = Role::Dialog,
                                a11y:label = text("cal-quick-peek-title"),
                                on:pointer_down = |ev: &mut EventCx<'_, events::PointerDown>| {
                                    ev.stop_propagation();
                                },
                            ) {
                                // Header row
                                row(class = "cal-peek-head") {
                                    row(class = "cal-peek-cal") {
                                        box(class = "cal-dot", style:background-color = cal_accent) {}
                                        text(class = "cal-peek-cal-name cal-ellipsis") { {cal_name} }
                                        {status_badge.map(|(lbl, cls)| AnyView::new(view! {
                                            text(class = cls) { {lbl} }
                                        }))}
                                    }
                                    IconButton(
                                        icon = IconName::X,
                                        size = ButtonSize::IconXs,
                                        label = text("cal-close"),
                                        on:click = move |_| controller.quick_peek.set(None),
                                    )
                                }

                                // Title
                                text(class = "cal-peek-title") { {summary} }

                                // Time, Duration, Secondary TZ, Location
                                column(class = "cal-peek-meta") {
                                    row(class = "cal-peek-row") {
                                        Icon(name = IconName::Clock, size = 13.0, class = "cal-muted")
                                        text(class = "cal-peek-text cal-tabular") { {span_text} }
                                    }
                                    {duration_text.map(|dur| AnyView::new(view! {
                                        text(class = "cal-peek-sub cal-tabular") {
                                            {format!("{}: {dur}", text("cal-duration"))}
                                        }
                                    }))}
                                    {secondary_readout.map(|sec| AnyView::new(view! {
                                        row(class = "cal-peek-row") {
                                            Icon(name = IconName::Globe, size = 12.0, class = "cal-muted")
                                            text(class = "cal-peek-sub cal-tabular") { {sec} }
                                        }
                                    }))}
                                    {(!location.is_empty()).then(|| AnyView::new(view! {
                                        row(class = "cal-peek-row") {
                                            Icon(name = IconName::Pin, size = 13.0, class = "cal-muted")
                                            text(class = "cal-peek-text cal-ellipsis") { {location} }
                                        }
                                    }))}
                                }

                                // Optional Notes Excerpt
                                {(!notes.is_empty()).then(|| AnyView::new(view! {
                                    text(class = "cal-peek-notes") { {notes} }
                                }))}

                                // Optional Quick RSVP
                                {show_rsvp.then(|| {
                                    let acc = my_stat == Some(PartStat::Accepted);
                                    let tent = my_stat == Some(PartStat::Tentative);
                                    let dec = my_stat == Some(PartStat::Declined);
                                    AnyView::new(view! {
                                        row(class = "cal-peek-rsvp") {
                                            Button(
                                                variant = if acc { ButtonVariant::Default } else { ButtonVariant::Outline },
                                                size = ButtonSize::Xs,
                                                icon = IconName::Check,
                                                on:click = move |_| controller.respond_selected(PartStat::Accepted),
                                            ) { {text("cal-accept")} }
                                            Button(
                                                variant = if tent { ButtonVariant::Default } else { ButtonVariant::Outline },
                                                size = ButtonSize::Xs,
                                                on:click = move |_| controller.respond_selected(PartStat::Tentative),
                                            ) { {text("cal-tentative")} }
                                            Button(
                                                variant = if dec { ButtonVariant::Destructive } else { ButtonVariant::Outline },
                                                size = ButtonSize::Xs,
                                                on:click = move |_| controller.respond_selected(PartStat::Declined),
                                            ) { {text("cal-decline")} }
                                        }
                                    })
                                })}

                                // Footer Actions
                                row(class = "cal-peek-actions") {
                                    {conf_url.map(|url| {
                                        let join_url = url.clone();
                                        AnyView::new(view! {
                                            Button(
                                                variant = ButtonVariant::Default,
                                                size = ButtonSize::Xs,
                                                icon = IconName::Video,
                                                on:click = move |_| {
                                                    controller.quick_peek.set(None);
                                                    controller.join_conference(&join_url);
                                                },
                                            ) { {text("cal-join")} }
                                        })
                                    })}
                                    Button(
                                        variant = ButtonVariant::Outline,
                                        size = ButtonSize::Xs,
                                        icon = IconName::Pencil,
                                        disabled = Signal::stored_local(read_only),
                                        on:click = move |_| {
                                            controller.quick_peek.set(None);
                                            controller.open_edit_selected();
                                        },
                                    ) { {text("cal-edit")} }
                                    IconButton(
                                        icon = IconName::Trash,
                                        size = ButtonSize::IconXs,
                                        variant = ButtonVariant::Outline,
                                        disabled = Signal::stored_local(read_only),
                                        label = text("cal-delete"),
                                        on:click = move |_| {
                                            controller.quick_peek.set(None);
                                            controller.request_delete_selected();
                                        },
                                    )
                                }
                            }
                        }
                    })
                }}
            }
        })
    })
    .layer(OverlayLayer::Popover)
}
