//! Grouped chronological Agenda schedule stream with badges and empty-state guidance.

use chrono::Duration;
use gds::{
    i18n::text_untracked as text,
    ui::{
        EmptyStateProps, IconName, IconProps, TagProps, TagSize, TagTone,
        button::{ButtonProps, ButtonSize, ButtonVariant},
    },
};
use zgui::{component, include_css, prelude::*, view, view::install_stylesheet, vocab::Role};

use crate::{
    entities::{AgendaGroup, AgendaTime, DateWindow, EventStatus, ItipMethod, PartStat},
    features::{formatting::accent_css, workspace_state::CalendarController},
    shared::time::{format_date_weekday_md, format_event_count, format_time},
};

const SHEET: &str = "gds-calendar-agenda";
const CSS: &str = include_css!("agenda_view.css");

#[component]
pub fn AgendaView(
    controller: CalendarController,
    narrow_inspector: Signal<bool, LocalStorage>,
) -> impl IntoView {
    install_stylesheet(SHEET, CSS);
    let _ = narrow_inspector;

    let groups = Signal::derive_local(move || {
        let anchor = controller.anchor_date.get();
        let today = controller.today();
        let searching =
            controller.search_open.get() && !controller.search_query.get().trim().is_empty();
        let window = if searching {
            DateWindow::new(anchor - Duration::days(30), anchor + Duration::days(60))
        } else {
            DateWindow::new(anchor, anchor + Duration::days(21))
        };
        let occs = controller.occurrences_in(window);
        AgendaGroup::build(&occs, window, today)
    });

    view! {
        scroll(class = "cal-agenda-scroll") {
            column(class = "cal-agenda") {
                {move || {
                    let list = groups.get();
                    if list.is_empty() {
                        let query = controller.search_query.get();
                        let subtitle = if !query.trim().is_empty() {
                            format!("\"{query}\" — {}", text("cal-agenda-empty-desc"))
                        } else {
                            text("cal-agenda-empty-desc")
                        };
                        return AnyView::new(view! {
                            EmptyState(
                                icon = IconName::Calendar,
                                icon_size = 32.0,
                                title = Signal::derive_local(|| text("cal-agenda-empty-title")),
                                description = Signal::stored_local(subtitle),
                                action = AnyView::new(view! {
                                    Button(
                                        variant = ButtonVariant::Default,
                                        size = ButtonSize::Sm,
                                        icon = IconName::Plus,
                                        on:click = move |_| controller.open_create_event(),
                                    ) { {text("cal-new-event")} }
                                }),
                            )
                        });
                    }

                    let use_24h = controller.use_24h();
                    let selected_ev = controller.selected.get();
                    let user_email = controller.user_email();

                    let sections: Vec<AnyView> = list
                        .into_iter()
                        .map(|group| {
                            let date_title = format_date_weekday_md(group.date);
                            let count_label = format_event_count(group.items.len());
                            let rows: Vec<AnyView> = group
                                .items
                                .into_iter()
                                .map(|item| {
                                    let occ = item.occurrence;
                                    let time_label = match item.time {
                                        AgendaTime::AllDay => text("cal-all-day"),
                                        AgendaTime::Range { start, end } => format!(
                                            "{} – {}",
                                            format_time(start, use_24h),
                                            format_time(end, use_24h)
                                        ),
                                        AgendaTime::Starts(t) => {
                                            format!("{} {}", text("cal-agenda-starts"), format_time(t, use_24h))
                                        }
                                        AgendaTime::Ends(t) => {
                                            format!("{} {}", text("cal-agenda-ends"), format_time(t, use_24h))
                                        }
                                        AgendaTime::Continues => text("cal-agenda-continues"),
                                    };
                                    let col = controller.collection_for(&occ.event.calendar_id);
                                    let accent = col
                                        .as_ref()
                                        .map(|c| accent_css(c.color.hex))
                                        .unwrap_or_else(|| "#3B82F6".to_owned());
                                    let cal_name = col
                                        .as_ref()
                                        .map(|c| c.display_name.clone())
                                        .unwrap_or_else(|| occ.event.calendar_id.to_string());
                                    let is_sel = selected_ev.as_ref().is_some_and(|s| {
                                        s.uid == occ.event.uid && s.key == occ.key
                                    });
                                    let cancelled = occ.event.status == EventStatus::Cancelled;
                                    let tentative = occ.event.status == EventStatus::Tentative;
                                    let needs_rsvp = occ.event.itip_method == Some(ItipMethod::Request)
                                        && occ.event.awaits_reply_from(&user_email);
                                    let accepted = occ
                                        .event
                                        .attendee(&user_email)
                                        .is_some_and(|a| a.partstat == PartStat::Accepted)
                                        && occ.event.itip_method == Some(ItipMethod::Request);
                                    let summary = occ.event.summary.clone();
                                    let location = occ.event.location.clone();
                                    let has_conf = occ.event.conference_url.is_some();
                                    let is_rec = occ.event.is_recurring();
                                    let click_occ = occ.clone();
                                    let ctx_occ = occ.clone();

                                    AnyView::new(view! {
                                        row(
                                            class = "cal-agenda-item",
                                            class:cal-agenda-item-selected = is_sel,
                                            class:cal-agenda-item-cancelled = cancelled,
                                            a11y:role = Role::Button,
                                            a11y:label = format!("{time_label} {summary}"),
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
                                            text(class = "cal-agenda-item__time cal-tabular") { {time_label} }
                                            box(class = "cal-agenda-item__bar", style:background-color = accent.clone()) {}
                                            column(class = "cal-agenda-item__body") {
                                                row(class = "cal-agenda-item__top") {
                                                    text(class = "cal-agenda-item__title cal-ellipsis") { {summary} }
                                                    {needs_rsvp.then(|| AnyView::new(view! {
                                                        Tag(tone = TagTone::Warning, size = TagSize::Xs) { {text("cal-status-rsvp")} }
                                                    }))}
                                                    {accepted.then(|| AnyView::new(view! {
                                                        Tag(tone = TagTone::Success, size = TagSize::Xs) { {text("cal-status-accepted")} }
                                                    }))}
                                                    {tentative.then(|| AnyView::new(view! {
                                                        Tag(size = TagSize::Xs) { {text("cal-tentative")} }
                                                    }))}
                                                }
                                                row(class = "cal-agenda-item__meta") {
                                                    row(class = "cal-agenda-item__cal") {
                                                        box(class = "cal-dot", style:background-color = accent) {}
                                                        text(class = "cal-agenda-item__meta-text") { {cal_name} }
                                                    }
                                                    {(!location.is_empty()).then(|| AnyView::new(view! {
                                                        text(class = "cal-agenda-item__meta-text cal-ellipsis") {
                                                            {format!("· {location}")}
                                                        }
                                                    }))}
                                                    {has_conf.then(|| AnyView::new(view! {
                                                        row(class = "cal-agenda-item__tag") {
                                                            Icon(name = IconName::Video, size = 11.0, class = "cal-muted")
                                                            text(class = "cal-agenda-item__meta-text") { {text("cal-agenda-video")} }
                                                        }
                                                    }))}
                                                    {is_rec.then(|| AnyView::new(view! {
                                                        row(class = "cal-agenda-item__tag") {
                                                            Icon(name = IconName::RefreshCw, size = 11.0, class = "cal-muted")
                                                            text(class = "cal-agenda-item__meta-text") { {text("cal-agenda-repeats")} }
                                                        }
                                                    }))}
                                                }
                                            }
                                        }
                                    })
                                })
                                .collect();

                            AnyView::new(view! {
                                column(class = "cal-agenda-group") {
                                    row(class = "cal-agenda-group__head") {
                                        text(class = "cal-agenda-group__date cal-tabular") { {date_title} }
                                        {group.is_today.then(|| AnyView::new(view! {
                                            Tag(tone = TagTone::Primary, size = TagSize::Xs) { {text("cal-today")} }
                                        }))}
                                        text(class = "cal-agenda-group__count cal-tabular") { {count_label} }
                                    }
                                    column(class = "cal-agenda-group__list") { {rows} }
                                }
                            })
                        })
                        .collect();

                    AnyView::new(view! {
                        column(class = "cal-agenda-groups") { {sections} }
                    })
                }}
            }
        }
    }
}
