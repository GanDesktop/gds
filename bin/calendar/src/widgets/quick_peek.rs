//! Non-modal `Space` Quick-Peek Popover built on shared GDS [`RectPopover`](gds::ui::RectPopover).

use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName, IconProps, PopoverRect, RectPopoverProps, TagProps, TagSize,
        TagTone,
        button::{ButtonProps, ButtonSize, ButtonVariant},
    },
};
use zgui::{component, include_css, prelude::*, view, view::install_stylesheet};
use zgui_ui_primitives::{Align, Binding, Placement, Side};

use crate::{
    entities::{EventStatus, ItipMethod, PartStat},
    features::{
        formatting::{accent_css, format_secondary_tz, format_span_summary},
        workspace_state::CalendarController,
    },
    shared::time::format_duration_minutes,
};

const SHEET: &str = "gds-calendar-quick-peek";
const CSS: &str = include_css!("quick_peek.css");

#[component]
pub fn QuickPeekPopover(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let anchor_bind = Binding::controlled(
        Signal::derive_local(move || {
            let (ax, ay) = controller.quick_peek.get()?;
            controller.selected_occurrence()?;
            Some(PopoverRect::new(ax, ay, 24.0, 24.0))
        }),
        move |next: Option<PopoverRect>| {
            if next.is_none() {
                controller.quick_peek.set(None);
            }
        },
    );

    view! {
        RectPopover(
            anchor = anchor_bind,
            placement = Signal::stored_local(Placement::new(Side::Right, Align::Start)),
            offset = 8.0,
            label = Signal::derive_local(|| text("cal-quick-peek-title")),
            class = "cal-peek-card",
        ) {
            {move || {
                let Some(occ) = controller.selected_occurrence() else {
                    return AnyView::new(());
                };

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
                        Some((text("cal-status-invitation"), TagTone::Primary))
                    }
                    EventStatus::Tentative => Some((text("cal-tentative"), TagTone::Warning)),
                    EventStatus::Cancelled => Some((text("cal-status-cancelled"), TagTone::Danger)),
                    EventStatus::Confirmed => None,
                };

                let summary = event.summary.clone();
                let location = event.location.clone();
                let conf_url = event.conference_url.clone();
                let notes = event.description.clone();

                AnyView::new(view! {
                    column(class = "cal-peek-content") {
                        // Header row
                        row(class = "cal-peek-head") {
                            row(class = "cal-peek-cal") {
                                box(class = "cal-dot", style:background-color = cal_accent) {}
                                text(class = "cal-peek-cal-name cal-ellipsis") { {cal_name} }
                                {status_badge.map(|(lbl, tone)| AnyView::new(view! {
                                    Tag(tone = tone, size = TagSize::Xs) { {lbl} }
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
                                column(class = "cal-peek-meta") {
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
                                    {move || {
                                        if controller.last_reply_ics.get().is_none() {
                                            return AnyView::new(());
                                        }
                                        AnyView::new(view! {
                                            row(class = "cal-peek-rsvp") {
                                                Button(
                                                    variant = ButtonVariant::Outline,
                                                    size = ButtonSize::Xs,
                                                    icon = IconName::Send,
                                                    on:click = move |_| controller.email_last_rsvp_reply(),
                                                ) { {text("cal-rsvp-email")} }
                                                Button(
                                                    variant = ButtonVariant::Outline,
                                                    size = ButtonSize::Xs,
                                                    icon = IconName::Download,
                                                    on:click = move |_| controller.save_last_rsvp_reply_ics(),
                                                ) { {text("cal-rsvp-save-ics")} }
                                            }
                                        })
                                    }}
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
                            Button(
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::Xs,
                                icon = IconName::PanelRight,
                                on:click = move |_| {
                                    controller.quick_peek.set(None);
                                    controller.open_right_pane(
                                        crate::features::workspace_state::RightPaneTab::Details,
                                    );
                                },
                            ) { {text("cal-details")} }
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
                })
            }}
        }
    }
}
