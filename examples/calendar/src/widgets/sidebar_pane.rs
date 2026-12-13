//! Left GDS SideBar: Mini-Month, Calendars collection toggles (+ New / Import), Tasks, and Upcoming card.

mod mini_month;

use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName, IconProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        navigation::NavItemProps,
        sidebar::{
            SideBarContentProps, SideBarFooterProps, SideBarHeaderProps, SideBarProps,
            SideBarSectionContentProps, SideBarSectionHeaderProps, SideBarSectionProps,
            SideBarSectionTitleProps, SidebarPresentation,
        },
    },
};
use zgui::{
    component, include_css, prelude::*, reactive::UnsyncCallback, view, view::install_stylesheet,
    vocab::Role,
};

use crate::{
    entities::OccurrenceSpan,
    features::{
        formatting::accent_css,
        workspace_state::{CalendarController, Subpage},
    },
    shared::time::{format_countdown, format_event_count, format_month_day, format_time},
};
use mini_month::MiniMonthProps;

const SHEET: &str = "gds-calendar-sidebar";
const CSS: &str = include_css!("sidebar_pane.css");

#[component]
pub fn CalendarSidebar(
    controller: CalendarController,
    presentation: Signal<SidebarPresentation, LocalStorage>,
    compact_height: Signal<bool, LocalStorage>,
) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let collapsed = Signal::derive_local(move || presentation.get().width() < 150.0);

    view! {
        SideBar(
            presentation = presentation,
            label = Signal::derive_local(|| text("cal-calendars")),
        ) {
            SideBarHeader {
                MiniMonth(controller = controller, presentation = presentation)
            }
            SideBarContent {
                SideBarSection {
                    SideBarSectionHeader {
                        SideBarSectionTitle { {move || text("cal-calendars")} }
                        {move || {
                            if collapsed.get() {
                                AnyView::new(())
                            } else {
                                AnyView::new(view! {
                                    row(class = "cal-sb-section-actions") {
                                        IconButton(
                                            icon = IconName::Plus,
                                            size = ButtonSize::IconXs,
                                            label = text("cal-new-calendar"),
                                            on:click = move |_| {
                                                gds::app::ui::dismiss_transients();
                                                controller.new_calendar_gen.update(|g| *g = g.wrapping_add(1));
                                                controller.new_calendar_open.set(true);
                                            },
                                        )
                                        IconButton(
                                            icon = IconName::Upload,
                                            size = ButtonSize::IconXs,
                                            label = text("cal-import-ics"),
                                            on:click = move |_| controller.open_sample_invitation_import(),
                                        )
                                    }
                                })
                            }
                        }}
                    }
                    SideBarSectionContent {
                        column(class = "cal-sb-calendars") {
                            {move || {
                                controller
                                    .collections()
                                    .into_iter()
                                    .map(|cal| {
                                        let id = cal.id.clone();
                                        let count = controller.collection_event_count(&cal.id);
                                        let color_hex = accent_css(cal.color.hex);
                                        let dot_bg = if cal.visible {
                                            color_hex.clone()
                                        } else {
                                            "transparent".to_owned()
                                        };
                                        let name = cal.display_name.clone();
                                        let tip_text = format!(
                                            "{} ({})",
                                            cal.display_name,
                                            format_event_count(count)
                                        );
                                        let read_only = cal.read_only;
                                        let swatch = AnyView::new(view! {
                                            box(
                                                class = "cal-sb-cal-swatch",
                                                style:background-color = dot_bg,
                                                style:border-color = color_hex,
                                            ) {
                                                {if cal.visible {
                                                    AnyView::new(view! {
                                                        Icon(name = IconName::Check, size = 10.0, class = "cal-sb-cal-check")
                                                    })
                                                } else {
                                                    AnyView::new(())
                                                }}
                                            }
                                        });
                                        let row_label = AnyView::new(view! {
                                            row(class = "cal-sb-cal-meta") {
                                                text(class = "cal-sb-cal-name cal-ellipsis") { {name} }
                                                {if read_only {
                                                    AnyView::new(view! {
                                                        Icon(name = IconName::Lock, size = 11.0, class = "cal-muted")
                                                    })
                                                } else {
                                                    AnyView::new(())
                                                }}
                                                text(class = "cal-sb-cal-count cal-tabular") { {count.to_string()} }
                                            }
                                        });
                                        AnyView::new(view! {
                                            NavItem(
                                                presentation = presentation,
                                                class = if cal.visible { "" } else { "cal-sb-cal-row-hidden" },
                                                icon = swatch,
                                                label = row_label,
                                                tooltip = Signal::stored_local(tip_text),
                                                on_click = UnsyncCallback::new(move |()| {
                                                    controller.toggle_calendar_visible(&id);
                                                }),
                                            ) {}
                                        })
                                    })
                                    .collect::<Vec<_>>()
                            }}
                        }
                    }
                }

                // VTODO Tasks quick entry
                SideBarSection {
                    SideBarSectionContent {
                        NavItem(
                            presentation = presentation,
                            selected = Signal::derive_local(move || controller.subpage.get() == Some(Subpage::Tasks)),
                            icon = AnyView::new(view! { Icon(name = IconName::ListTodo, size = 16.0) }),
                            label = AnyView::new(view! {
                                row(class = "cal-sb-cal-meta") {
                                    text(class = "cal-sb-cal-name cal-ellipsis") { {move || text("cal-tasks")} }
                                    text(class = "cal-sb-cal-count cal-tabular") {
                                        {move || controller.open_todo_count().to_string()}
                                    }
                                }
                            }),
                            tooltip = Signal::derive_local(|| text("cal-tasks")),
                            on_click = UnsyncCallback::new(move |()| {
                                controller.subpage.update(|s| {
                                    *s = if *s == Some(Subpage::Tasks) {
                                        None
                                    } else {
                                        Some(Subpage::Tasks)
                                    };
                                });
                            }),
                        ) {}
                    }
                }
            }
            SideBarFooter {
                {move || {
                    if collapsed.get() || compact_height.get() {
                        AnyView::new(())
                    } else {
                        let plan = controller.reminder_plan();
                        let next_events = controller.next_upcoming_events(2);
                        let now = controller.now_utc();
                        let zone = controller.display_zone();
                        let use_24h = controller.use_24h();
                        let due_first = plan.due.first().cloned();
                        AnyView::new(view! {
                            column(class = "cal-sb-upcoming") {
                                row(class = "cal-sb-upcoming__head") {
                                    Icon(name = IconName::Bell, size = 13.0, class = "cal-muted")
                                    text(class = "cal-sb-upcoming__title") { {text("cal-upcoming")} }
                                }
                                {if let Some(due) = due_first {
                                    let key_snooze = due.key.clone();
                                    let key_dismiss = due.key.clone();
                                    let summary = due.occurrence.event.summary.clone();
                                    AnyView::new(view! {
                                        column(class = "cal-sb-reminder-banner") {
                                            text(class = "cal-sb-reminder-title cal-ellipsis") { {summary} }
                                            row(class = "cal-sb-reminder-actions") {
                                                Button(
                                                    variant = ButtonVariant::Outline,
                                                    size = ButtonSize::Xs,
                                                    on:click = move |_| controller.snooze_reminder(&key_snooze, 10),
                                                ) { {text("cal-snooze")} }
                                                Button(
                                                    variant = ButtonVariant::Ghost,
                                                    size = ButtonSize::Xs,
                                                    on:click = move |_| controller.dismiss_reminder(&key_dismiss),
                                                ) { {text("cal-dismiss")} }
                                            }
                                        }
                                    })
                                } else {
                                    AnyView::new(())
                                }}
                                {if next_events.is_empty() {
                                    AnyView::new(view! {
                                        text(class = "cal-sb-empty") { {text("cal-no-upcoming")} }
                                    })
                                } else {
                                    let rows: Vec<AnyView> = next_events
                                        .into_iter()
                                        .map(|occ| {
                                            let countdown = format_countdown(occ.span.start_utc(zone), now);
                                            let when = match &occ.span {
                                                OccurrenceSpan::AllDay { start, .. } => {
                                                    format!("{} · {}", format_month_day(*start), text("cal-all-day"))
                                                }
                                                OccurrenceSpan::Timed { start, .. } => {
                                                    let l = start.naive_local();
                                                    format!(
                                                        "{} {}",
                                                        format_month_day(l.date()),
                                                        format_time(l.time(), use_24h)
                                                    )
                                                }
                                            };
                                            let accent = controller
                                                .collection_for(&occ.event.calendar_id)
                                                .map(|c| accent_css(c.color.hex))
                                                .unwrap_or_else(|| "#3B82F6".to_owned());
                                            let summary = occ.event.summary.clone();
                                            let click_occ = occ.clone();
                                            AnyView::new(view! {
                                                column(
                                                    class = "cal-sb-next-item",
                                                    a11y:role = Role::Button,
                                                    a11y:label = summary.clone(),
                                                    on:click = move |_| controller.select_occurrence(&click_occ, false),
                                                ) {
                                                    row(class = "cal-sb-next-row") {
                                                        box(class = "cal-dot", style:background-color = accent) {}
                                                        text(class = "cal-sb-next-title cal-ellipsis") { {summary} }
                                                    }
                                                    row(class = "cal-sb-next-meta") {
                                                        text(class = "cal-sb-next-when cal-tabular") { {when} }
                                                        text(class = "cal-sb-next-countdown cal-tabular") { {countdown} }
                                                    }
                                                }
                                            })
                                        })
                                        .collect();
                                    AnyView::new(view! {
                                        column(class = "cal-sb-next-list") { {rows} }
                                    })
                                }}
                            }
                        })
                    }
                }}
            }
        }
    }
}
