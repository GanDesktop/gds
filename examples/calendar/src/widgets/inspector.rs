//! Fixed 280px "No Shock" Event Inspector pane (and Compact/Micro ModalDialog sheet).

use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName, IconProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        dialog::{DialogHeaderProps, DialogSize, DialogTitleProps, ModalDialogProps},
    },
};
use zgui::{component, include_css, prelude::*, view, view::install_stylesheet, vocab::Role};

use crate::{
    entities::{DateWindow, EventStatus, ItipMethod, PartStat},
    features::{
        formatting::{accent_css, format_secondary_tz, format_span_summary},
        workspace_state::CalendarController,
    },
    shared::time::{
        format_date_weekday_md, format_duration_minutes, format_event_count,
        format_reminder_minutes,
    },
};

pub const WIDTH: f32 = 280.0;

const SHEET: &str = "gds-calendar-inspector";
const CSS: &str = include_css!("inspector.css");

#[component]
pub fn EventInspectorPane(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);
    view! {
        column(
            class = "cal-insp-pane",
            style:width = format!("{WIDTH:.0}px"),
            a11y:role = Role::Complementary,
            a11y:label = text("cal-inspector"),
        ) {
            EventInspectorBody(controller = controller)
        }
    }
}

#[component]
pub fn EventInspectorDialog(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);
    view! {
        ModalDialog(
            open = controller.inspector_modal_open,
            size = DialogSize::Md,
            generation = controller.inspector_modal_gen,
        ) {
            DialogHeader {
                DialogTitle { {move || text("cal-inspector")} }
            }
            box(class = "cal-insp-modal-body") {
                EventInspectorBody(controller = controller)
            }
        }
    }
}

#[component]
fn EventInspectorBody(controller: CalendarController) -> impl IntoView {
    view! {
        scroll(class = "cal-insp-scroll") {
            column(class = "cal-insp-inner") {
                {move || {
                    let Some(occ) = controller.selected_occurrence() else {
                        let sel_day = controller.selected_date.get();
                        let count = controller
                            .occurrences_in(DateWindow::single_day(sel_day))
                            .len();
                        return AnyView::new(view! {
                            column(class = "cal-insp-empty") {
                                Icon(name = IconName::Calendar, size = 28.0, class = "cal-muted")
                                text(class = "cal-insp-empty__title") {
                                    {format_date_weekday_md(sel_day)}
                                }
                                text(class = "cal-insp-empty__sub cal-tabular") {
                                    {format!("{} · {}", format_event_count(count), text("cal-inspector-empty-hint"))}
                                }
                                Button(
                                    variant = ButtonVariant::Outline,
                                    size = ButtonSize::Sm,
                                    icon = IconName::Plus,
                                    on:click = move |_| controller.open_create_event(),
                                ) { {text("cal-new-event")} }
                            }
                        });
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
                        .and_then(|tz| format_secondary_tz(&occ.span, tz, use_24h))
                        .or_else(|| {
                            event
                                .timing
                                .zone()
                                .filter(|z| *z != controller.display_zone())
                                .and_then(|tz| format_secondary_tz(&occ.span, tz, use_24h))
                        });

                    let recurrence_label = event
                        .recurrence
                        .as_ref()
                        .and_then(|r| r.rule.as_ref())
                        .map(|r| r.describe())
                        .or_else(|| event.is_override().then(|| text("cal-edited-occurrence")));

                    let user_email = controller.user_email();
                    let my_stat = event.attendee(&user_email).map(|a| a.partstat);
                    let show_rsvp = event.itip_method == Some(ItipMethod::Request)
                        || my_stat.is_some();

                    let status_badge = match event.status {
                        EventStatus::Confirmed if event.itip_method == Some(ItipMethod::Request) => {
                            Some((text("cal-status-invitation"), "cal-badge cal-badge--accent"))
                        }
                        EventStatus::Tentative => Some((text("cal-tentative"), "cal-badge cal-badge--warning")),
                        EventStatus::Cancelled => Some((text("cal-status-cancelled"), "cal-badge cal-badge--error")),
                        EventStatus::Confirmed => None,
                    };

                    let conf_url = event.conference_url.clone();
                    let location = event.location.clone();
                    let description = event.description.clone();
                    let organizer = event.organizer.clone();
                    let attendees = event.attendees.clone();
                    let alarms = event.alarms.clone();
                    let summary = event.summary.clone();

                    AnyView::new(view! {
                        column(class = "cal-insp-content") {
                            // Top calendar badge & status
                            row(class = "cal-insp-cal-row") {
                                box(class = "cal-dot", style:background-color = cal_accent) {}
                                text(class = "cal-insp-cal-name cal-ellipsis") { {cal_name} }
                                {status_badge.map(|(label, cls)| {
                                    AnyView::new(view! { text(class = cls) { {label} } })
                                })}
                            }

                            // Fixed 2-line title slot (No Shock)
                            box(class = "cal-insp-title-slot") {
                                text(class = "cal-insp-title") { {summary} }
                            }

                            // Timing & Secondary Timezone
                            column(class = "cal-insp-section") {
                                row(class = "cal-insp-row") {
                                    Icon(name = IconName::Clock, size = 14.0, class = "cal-muted")
                                    column(class = "cal-insp-row-body") {
                                        text(class = "cal-insp-text cal-tabular") { {span_text} }
                                        {duration_text.map(|dur| AnyView::new(view! {
                                            text(class = "cal-insp-sub cal-tabular") { {format!("{}: {dur}", text("cal-duration"))} }
                                        }))}
                                        {secondary_readout.map(|sec| AnyView::new(view! {
                                            row(class = "cal-insp-tz-row") {
                                                Icon(name = IconName::Globe, size = 12.0, class = "cal-muted")
                                                text(class = "cal-insp-sub cal-tabular") { {sec} }
                                            }
                                        }))}
                                    }
                                }
                                {recurrence_label.map(|rec| AnyView::new(view! {
                                    row(class = "cal-insp-row") {
                                        Icon(name = IconName::RefreshCw, size = 14.0, class = "cal-muted")
                                        text(class = "cal-insp-text") { {rec} }
                                    }
                                }))}
                                {(!location.is_empty()).then(|| AnyView::new(view! {
                                    row(class = "cal-insp-row") {
                                        Icon(name = IconName::Pin, size = 14.0, class = "cal-muted")
                                        text(class = "cal-insp-text") { {location} }
                                    }
                                }))}
                            }

                            // Conference Join CTA
                            {conf_url.map(|url| {
                                let open_url = url.clone();
                                AnyView::new(view! {
                                    column(class = "cal-insp-section") {
                                        Button(
                                            variant = ButtonVariant::Default,
                                            size = ButtonSize::Sm,
                                            icon = IconName::Video,
                                            class = "cal-insp-join-btn",
                                            on:click = move |_| controller.join_conference(&open_url),
                                        ) { {text("cal-join")} }
                                        text(class = "cal-insp-sub cal-ellipsis") { {url} }
                                    }
                                })
                            })}

                            // iTIP Invitation RSVP Controls
                            {show_rsvp.then(|| {
                                let acc_active = my_stat == Some(PartStat::Accepted);
                                let tent_active = my_stat == Some(PartStat::Tentative);
                                let dec_active = my_stat == Some(PartStat::Declined);
                                AnyView::new(view! {
                                    column(class = "cal-insp-section cal-insp-rsvp") {
                                        text(class = "cal-insp-sec-label") { {text("cal-rsvp-title")} }
                                        row(class = "cal-insp-rsvp-btns") {
                                            Button(
                                                variant = if acc_active { ButtonVariant::Default } else { ButtonVariant::Outline },
                                                size = ButtonSize::Xs,
                                                icon = IconName::Check,
                                                on:click = move |_| controller.respond_selected(PartStat::Accepted),
                                            ) { {text("cal-accept")} }
                                            Button(
                                                variant = if tent_active { ButtonVariant::Default } else { ButtonVariant::Outline },
                                                size = ButtonSize::Xs,
                                                on:click = move |_| controller.respond_selected(PartStat::Tentative),
                                            ) { {text("cal-tentative")} }
                                            Button(
                                                variant = if dec_active { ButtonVariant::Destructive } else { ButtonVariant::Outline },
                                                size = ButtonSize::Xs,
                                                on:click = move |_| controller.respond_selected(PartStat::Declined),
                                            ) { {text("cal-decline")} }
                                        }
                                    }
                                })
                            })}

                            // Organizer & Attendees
                            {(organizer.is_some() || !attendees.is_empty()).then(|| {
                                let attendee_rows: Vec<AnyView> = attendees
                                    .into_iter()
                                    .map(|p| {
                                        let name = p.display_name().to_owned();
                                        let (stat_label, stat_cls) = match p.partstat {
                                            PartStat::Accepted => (text("cal-status-accepted"), "cal-badge cal-badge--success"),
                                            PartStat::Tentative => (text("cal-status-tentative"), "cal-badge cal-badge--warning"),
                                            PartStat::Declined => (text("cal-status-declined"), "cal-badge cal-badge--error"),
                                            PartStat::NeedsAction => (text("cal-status-pending"), "cal-badge"),
                                        };
                                        AnyView::new(view! {
                                            row(class = "cal-insp-person") {
                                                Icon(name = IconName::User, size = 12.0, class = "cal-muted")
                                                text(class = "cal-insp-person-name cal-ellipsis") { {name} }
                                                text(class = stat_cls) { {stat_label} }
                                            }
                                        })
                                    })
                                    .collect();
                                AnyView::new(view! {
                                    column(class = "cal-insp-section") {
                                        text(class = "cal-insp-sec-label") { {text("cal-people")} }
                                        {organizer.map(|org| AnyView::new(view! {
                                            row(class = "cal-insp-person") {
                                                Icon(name = IconName::Users, size = 12.0, class = "cal-muted")
                                                text(class = "cal-insp-person-name cal-ellipsis") {
                                                    {org.display_name().to_owned()}
                                                }
                                                text(class = "cal-badge") { {text("cal-organizer")} }
                                            }
                                        }))}
                                        {attendee_rows}
                                    }
                                })
                            })}

                            // Alarms (VALARM) + Test Notification
                            column(class = "cal-insp-section") {
                                row(class = "cal-insp-sec-row") {
                                    text(class = "cal-insp-sec-label") { {text("cal-reminders")} }
                                    box(
                                        class = "cal-insp-link",
                                        a11y:role = Role::Button,
                                        a11y:label = text("cal-test-reminder"),
                                        on:click = move |_| controller.trigger_test_reminder(),
                                    ) {
                                        text(class = "cal-insp-link-text") { {text("cal-test")} }
                                    }
                                }
                                {if alarms.is_empty() {
                                    AnyView::new(view! {
                                        text(class = "cal-insp-sub") { {text("cal-no-reminder")} }
                                    })
                                } else {
                                    let items: Vec<AnyView> = alarms
                                        .into_iter()
                                        .map(|alarm| {
                                            let label = alarm
                                                .minutes_before_start()
                                                .map(format_reminder_minutes)
                                                .unwrap_or_else(|| text("cal-custom-alarm"));
                                            AnyView::new(view! {
                                                row(class = "cal-insp-row") {
                                                    Icon(name = IconName::Bell, size = 13.0, class = "cal-muted")
                                                    text(class = "cal-insp-text cal-tabular") { {label} }
                                                }
                                            })
                                        })
                                        .collect();
                                    AnyView::new(view! { column(class = "cal-insp-alarms") { {items} } })
                                }}
                            }

                            // Description
                            {(!description.is_empty()).then(|| AnyView::new(view! {
                                column(class = "cal-insp-section") {
                                    text(class = "cal-insp-sec-label") { {text("cal-notes")} }
                                    text(class = "cal-insp-notes") { {description} }
                                }
                            }))}

                            // Action Footer
                            row(class = "cal-insp-actions") {
                                Button(
                                    variant = ButtonVariant::Outline,
                                    size = ButtonSize::Sm,
                                    icon = IconName::Pencil,
                                    disabled = Signal::stored_local(read_only),
                                    on:click = move |_| controller.open_edit_selected(),
                                ) { {text("cal-edit")} }
                                IconButton(
                                    icon = IconName::Copy,
                                    size = ButtonSize::IconSm,
                                    variant = ButtonVariant::Outline,
                                    label = text("cal-duplicate"),
                                    on:click = move |_| controller.duplicate_selected(),
                                )
                                IconButton(
                                    icon = IconName::Download,
                                    size = ButtonSize::IconSm,
                                    variant = ButtonVariant::Outline,
                                    label = text("cal-export-ics"),
                                    on:click = move |_| controller.export_selected_ics(),
                                )
                                IconButton(
                                    icon = IconName::Trash,
                                    size = ButtonSize::IconSm,
                                    variant = ButtonVariant::Outline,
                                    disabled = Signal::stored_local(read_only),
                                    label = text("cal-delete"),
                                    on:click = move |_| controller.request_delete_selected(),
                                )
                            }
                        }
                    })
                }}
            }
        }
    }
}
