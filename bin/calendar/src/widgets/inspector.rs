//! "No Shock" Event Inspector and Day Schedule Overview body for `RightSidePane`.

use gds::{
    i18n::text_untracked as text,
    ui::{
        AvatarProps, AvatarSize, EmptyStateProps, IconButtonProps, IconName, IconProps, LinkProps,
        LinkTone, TagProps, TagSize, TagTone,
        button::{ButtonProps, ButtonSize, ButtonVariant},
    },
};
use zgui::{
    component, include_css, prelude::*, reactive::UnsyncCallback, view, view::install_stylesheet,
    vocab::Role,
};

use crate::{
    entities::{
        DateWindow, EventStatus, ItipMethod, OccurrenceSpan, PartStat, project_secondary_date,
    },
    features::{
        formatting::{accent_css, format_secondary_tz, format_span_summary},
        workspace_state::CalendarController,
    },
    shared::time::{
        format_date_weekday_md, format_duration_minutes, format_event_count,
        format_reminder_minutes, format_time,
    },
};

const SHEET: &str = "gds-calendar-inspector";
const CSS: &str = include_css!("inspector.css");

#[component]
pub fn EventInspectorBody(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);
    let rsvp_single_occ = RwSignal::new_local(true);
    view! {
        scroll(class = "cal-insp-scroll") {
            column(class = "cal-insp-inner") {
                {move || {
                    let Some(occ) = controller.selected_occurrence() else {
                        let sel_day = controller.selected_date.get();
                        let occs = controller.occurrences_in(DateWindow::single_day(sel_day));
                        let use_24h = controller.use_24h();
                        let alt = project_secondary_date(sel_day, controller.secondary_calendar());
                        let count_str = format_event_count(occs.len());
                        let subtitle = match alt {
                            Some(alt) => format!("{count_str} · {}", alt.full),
                            None => count_str,
                        };
                        let body = if occs.is_empty() {
                            AnyView::new(view! {
                                EmptyState(
                                    icon = IconName::Calendar,
                                    description = Signal::derive_local(|| text("cal-day-no-events")),
                                    compact = true,
                                )
                            })
                        } else {
                            let rows: Vec<AnyView> = occs
                                .into_iter()
                                .map(|occ| {
                                    let col = controller.collection_for(&occ.event.calendar_id);
                                    let cal_name = col
                                        .as_ref()
                                        .map(|c| c.display_name.clone())
                                        .unwrap_or_else(|| occ.event.calendar_id.to_string());
                                    let cal_accent = col
                                        .as_ref()
                                        .map(|c| accent_css(c.color.hex))
                                        .unwrap_or_else(|| "#3B82F6".to_owned());
                                    let time_label = match &occ.span {
                                        OccurrenceSpan::AllDay { .. } => text("cal-all-day"),
                                        OccurrenceSpan::Timed { start, end } => format!(
                                            "{} – {}",
                                            format_time(start.naive_local().time(), use_24h),
                                            format_time(end.naive_local().time(), use_24h),
                                        ),
                                    };
                                    let title = occ.event.summary.clone();
                                    let location = occ.event.location.clone();
                                    let click_occ = occ.clone();
                                    AnyView::new(view! {
                                        column(
                                            class = "cal-insp-day-item",
                                            style:border-left-color = cal_accent.clone(),
                                            a11y:role = Role::Button,
                                            a11y:label = format!("{time_label} {title}"),
                                            on:click = move |_| controller.select_occurrence(&click_occ, false),
                                        ) {
                                            row(class = "cal-insp-day-item__top") {
                                                text(class = "cal-insp-day-item__time cal-tabular") {
                                                    {time_label}
                                                }
                                                row(class = "cal-insp-day-item__cal") {
                                                    box(class = "cal-dot", style:background-color = cal_accent) {}
                                                    text(class = "cal-insp-day-item__cal-name cal-ellipsis") {
                                                        {cal_name}
                                                    }
                                                }
                                            }
                                            text(class = "cal-insp-day-item__title cal-ellipsis") {
                                                {title}
                                            }
                                            {(!location.trim().is_empty()).then(|| AnyView::new(view! {
                                                row(class = "cal-insp-day-item__loc") {
                                                    Icon(name = IconName::Pin, size = 11.0, class = "cal-muted")
                                                    text(class = "cal-insp-sub cal-ellipsis") { {location} }
                                                }
                                            }))}
                                        }
                                    })
                                })
                                .collect();
                            AnyView::new(view! { column(class = "cal-insp-day-list") { {rows} } })
                        };
                        return AnyView::new(view! {
                            column(class = "cal-insp-day") {
                                row(class = "cal-insp-day-head") {
                                    column(class = "cal-insp-day-head__text") {
                                        text(class = "cal-insp-day-head__title") {
                                            {format_date_weekday_md(sel_day)}
                                        }
                                        text(class = "cal-insp-sub cal-tabular") {
                                            {subtitle}
                                        }
                                    }
                                    Button(
                                        variant = ButtonVariant::Outline,
                                        size = ButtonSize::Xs,
                                        icon = IconName::Calendar,
                                        on:click = move |_| controller.drill_to_day(sel_day),
                                    ) { {text("cal-open-day-view")} }
                                }
                                {body}
                                Button(
                                    variant = ButtonVariant::Outline,
                                    size = ButtonSize::Sm,
                                    icon = IconName::Plus,
                                    class = "cal-insp-day-cta",
                                    on:click = move |_| controller.open_create_at(sel_day, 10),
                                ) { {text("cal-new-event")} }
                            }
                        });
                    };

                    let back_day = occ.span.first_day();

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
                        .map(|r| r.describe_localized(crate::shared::time::is_zh()))
                        .or_else(|| event.is_override().then(|| text("cal-edited-occurrence")));

                    let user_email = controller.user_email();
                    let my_stat = event.attendee(&user_email).map(|a| a.partstat);
                    let show_rsvp = event.itip_method == Some(ItipMethod::Request)
                        || my_stat.is_some();

                    let status_badge = match event.status {
                        EventStatus::Confirmed if event.itip_method == Some(ItipMethod::Request) => {
                            Some((text("cal-status-invitation"), TagTone::Primary))
                        }
                        EventStatus::Tentative => Some((text("cal-tentative"), TagTone::Warning)),
                        EventStatus::Cancelled => Some((text("cal-status-cancelled"), TagTone::Danger)),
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
                            // Subtle back link to that event's day schedule overview
                            row(
                                class = "cal-insp-back-day",
                                a11y:role = Role::Button,
                                a11y:label = format_date_weekday_md(back_day),
                                on:click = move |_| controller.select_day_overview(back_day),
                            ) {
                                Icon(name = IconName::ArrowLeft, size = 12.0, class = "cal-muted")
                                text(class = "cal-insp-back-day__text cal-tabular cal-ellipsis") {
                                    {format_date_weekday_md(back_day)}
                                }
                            }

                            // Top calendar badge & status
                            row(class = "cal-insp-cal-row") {
                                box(class = "cal-dot", style:background-color = cal_accent) {}
                                text(class = "cal-insp-cal-name cal-ellipsis") { {cal_name} }
                                {status_badge.map(|(label, tone)| {
                                    AnyView::new(view! {
                                        Tag(tone = tone, size = TagSize::Xs) { {label} }
                                    })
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
                                let link_href = url.clone();
                                AnyView::new(view! {
                                    column(class = "cal-insp-section") {
                                        Button(
                                            variant = ButtonVariant::Default,
                                            size = ButtonSize::Sm,
                                            icon = IconName::Video,
                                            class = "cal-insp-join-btn",
                                            on:click = move |_| controller.join_conference(&open_url),
                                        ) { {text("cal-join")} }
                                        Link(
                                            href = Signal::stored_local(link_href),
                                            tone = LinkTone::Muted,
                                            external = true,
                                            class = "cal-insp-conf-link",
                                            on_open = UnsyncCallback::new(move |target: String| {
                                                controller.join_conference(&target);
                                            }),
                                        ) { {url} }
                                    }
                                })
                            })}

                            // iTIP Invitation RSVP Controls
                            {show_rsvp.then(|| {
                                let acc_active = my_stat == Some(PartStat::Accepted);
                                let tent_active = my_stat == Some(PartStat::Tentative);
                                let dec_active = my_stat == Some(PartStat::Declined);
                                let is_recurring_master =
                                    event.is_recurring() && !event.is_override();
                                AnyView::new(view! {
                                    column(class = "cal-insp-section cal-insp-rsvp") {
                                        text(class = "cal-insp-sec-label") { {text("cal-rsvp-title")} }
                                        {is_recurring_master.then(|| AnyView::new(view! {
                                            {move || {
                                                let single = rsvp_single_occ.get();
                                                view! {
                                                    row(class = "cal-insp-rsvp-btns") {
                                                        Button(
                                                            variant = if single { ButtonVariant::Default } else { ButtonVariant::Outline },
                                                            size = ButtonSize::Xs,
                                                            on:click = move |_| rsvp_single_occ.set(true),
                                                        ) { {text("cal-ed-this-occ")} }
                                                        Button(
                                                            variant = if !single { ButtonVariant::Default } else { ButtonVariant::Outline },
                                                            size = ButtonSize::Xs,
                                                            on:click = move |_| rsvp_single_occ.set(false),
                                                        ) { {text("cal-ed-entire-series")} }
                                                    }
                                                }
                                            }}
                                        }))}
                                        row(class = "cal-insp-rsvp-btns") {
                                            Button(
                                                variant = if acc_active { ButtonVariant::Default } else { ButtonVariant::Outline },
                                                size = ButtonSize::Xs,
                                                icon = IconName::Check,
                                                on:click = move |_| {
                                                    controller.respond_selected_with_scope(
                                                        PartStat::Accepted,
                                                        rsvp_single_occ.get_untracked(),
                                                    );
                                                },
                                            ) { {text("cal-accept")} }
                                            Button(
                                                variant = if tent_active { ButtonVariant::Default } else { ButtonVariant::Outline },
                                                size = ButtonSize::Xs,
                                                on:click = move |_| {
                                                    controller.respond_selected_with_scope(
                                                        PartStat::Tentative,
                                                        rsvp_single_occ.get_untracked(),
                                                    );
                                                },
                                            ) { {text("cal-tentative")} }
                                            Button(
                                                variant = if dec_active { ButtonVariant::Destructive } else { ButtonVariant::Outline },
                                                size = ButtonSize::Xs,
                                                on:click = move |_| {
                                                    controller.respond_selected_with_scope(
                                                        PartStat::Declined,
                                                        rsvp_single_occ.get_untracked(),
                                                    );
                                                },
                                            ) { {text("cal-decline")} }
                                        }
                                        {move || {
                                            if controller.last_reply_ics.get().is_none() {
                                                return AnyView::new(());
                                            }
                                            let has_accounts =
                                                !controller.accounts.records.get().is_empty();
                                            AnyView::new(view! {
                                                column(class = "cal-insp-rsvp") {
                                                    text(class = "cal-insp-sec-label") {
                                                        {text("cal-rsvp-delivery")}
                                                    }
                                                    row(class = "cal-insp-rsvp-btns") {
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
                                                        Button(
                                                            variant = ButtonVariant::Outline,
                                                            size = ButtonSize::Xs,
                                                            icon = IconName::Copy,
                                                            on:click = move |_| controller.copy_last_rsvp_reply_ics(),
                                                        ) { {text("cal-rsvp-copy")} }
                                                        {has_accounts.then(|| AnyView::new(view! {
                                                            Button(
                                                                variant = ButtonVariant::Outline,
                                                                size = ButtonSize::Xs,
                                                                icon = IconName::RefreshCw,
                                                                on:click = move |_| controller.sync_all_accounts(),
                                                            ) { {text("cal-rsvp-sync")} }
                                                        }))}
                                                    }
                                                }
                                            })
                                        }}
                                    }
                                })
                            })}

                            // Organizer & Attendees
                            {(organizer.is_some() || !attendees.is_empty()).then(|| {
                                let attendee_rows: Vec<AnyView> = attendees
                                    .into_iter()
                                    .map(|p| {
                                        let name = p.display_name().to_owned();
                                        let (stat_label, stat_tone) = match p.partstat {
                                            PartStat::Accepted => (text("cal-status-accepted"), TagTone::Success),
                                            PartStat::Tentative => (text("cal-status-tentative"), TagTone::Warning),
                                            PartStat::Declined => (text("cal-status-declined"), TagTone::Danger),
                                            PartStat::NeedsAction => (text("cal-status-pending"), TagTone::Default),
                                        };
                                        AnyView::new(view! {
                                            row(class = "cal-insp-person") {
                                                Avatar(size = AvatarSize::Sm, label = name.clone())
                                                text(class = "cal-insp-person-name cal-ellipsis") { {name} }
                                                Tag(tone = stat_tone, size = TagSize::Xs) { {stat_label} }
                                            }
                                        })
                                    })
                                    .collect();
                                AnyView::new(view! {
                                    column(class = "cal-insp-section") {
                                        text(class = "cal-insp-sec-label") { {text("cal-people")} }
                                        {organizer.map(|org| {
                                            let org_name = org.display_name().to_owned();
                                            AnyView::new(view! {
                                                row(class = "cal-insp-person") {
                                                    Avatar(size = AvatarSize::Sm, label = org_name.clone())
                                                    text(class = "cal-insp-person-name cal-ellipsis") {
                                                        {org_name}
                                                    }
                                                    Tag(size = TagSize::Xs) { {text("cal-organizer")} }
                                                }
                                            })
                                        })}
                                        {attendee_rows}
                                    }
                                })
                            })}

                            // Alarms (VALARM) + Test Notification
                            column(class = "cal-insp-section") {
                                row(class = "cal-insp-sec-row") {
                                    text(class = "cal-insp-sec-label") { {text("cal-reminders")} }
                                    Link(
                                        label = Signal::derive_local(|| text("cal-test-reminder")),
                                        on_open = UnsyncCallback::new(move |_| {
                                            controller.trigger_test_reminder();
                                        }),
                                    ) { {text("cal-test")} }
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
