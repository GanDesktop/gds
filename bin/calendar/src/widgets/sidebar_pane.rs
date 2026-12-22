//! Left GDS SideBar: fixed New Event header, Calendar/Tasks navigation, and persistent monogram calendar toggles.

use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName, IconProps, Shortcut,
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
};

use crate::{
    features::{
        formatting::accent_css,
        workspace_state::{CalendarController, Subpage},
    },
    shared::time::format_event_count,
};

const SHEET: &str = "gds-calendar-sidebar";
const CSS: &str = include_css!("sidebar_pane.css");

/// Derives a compact badge monogram from a calendar display name.
pub fn calendar_monogram(name: &str) -> String {
    let trimmed = name.trim();
    let base = match trimmed.find(['(', '（']) {
        Some(idx) if !trimmed[..idx].trim().is_empty() => trimmed[..idx].trim(),
        _ => trimmed,
    };
    let Some(first_char) = base.chars().find(|c| c.is_alphanumeric()) else {
        return "•".to_owned();
    };
    if !first_char.is_ascii() {
        return first_char.to_string();
    }
    let mut tokens = base
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty());
    let Some(first_tok) = tokens.next() else {
        return "•".to_owned();
    };
    let mut out = String::with_capacity(2);
    let mut first_chars = first_tok.chars();
    if let Some(ch) = first_chars.next() {
        out.extend(ch.to_uppercase());
    }
    if let Some(second_tok) = tokens.next() {
        if let Some(ch) = second_tok.chars().next() {
            out.extend(ch.to_uppercase());
        }
    } else if let Some(ch) = first_chars.next() {
        out.extend(ch.to_lowercase());
    }
    out
}

#[component]
pub fn CalendarSidebar(
    controller: CalendarController,
    presentation: Signal<SidebarPresentation, LocalStorage>,
    compact_height: Signal<bool, LocalStorage>,
) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let rail_collapsed = Signal::derive_local(move || presentation.get().width() < 120.0);

    view! {
        SideBar(
            presentation = presentation,
            label = Signal::derive_local(|| text("cal-calendars")),
        ) {
            SideBarHeader {
                box(class = "cal-sb-new-wrap") {
                    {move || {
                        if rail_collapsed.get() {
                            AnyView::new(view! {
                                IconButton(
                                    icon = IconName::Plus,
                                    variant = ButtonVariant::Default,
                                    size = ButtonSize::Icon,
                                    label = text("cal-new-event"),
                                    shortcut = Shortcut::parse("Ctrl+N"),
                                    class = "cal-sb-new-btn-icon",
                                    on:click = move |_| {
                                        controller.subpage.set(None);
                                        controller.open_create_event();
                                    },
                                )
                            })
                        } else {
                            AnyView::new(view! {
                                Button(
                                    variant = ButtonVariant::Default,
                                    size = ButtonSize::Sm,
                                    icon = IconName::Plus,
                                    class = "cal-sb-new-btn",
                                    tooltip = Signal::derive_local(|| text("cal-new-event-tooltip")),
                                    on:click = move |_| {
                                        controller.subpage.set(None);
                                        controller.open_create_event();
                                    },
                                ) { {text("cal-new-event")} }
                            })
                        }
                    }}
                }
            }
            SideBarContent {
                SideBarSection(class = "cal-sb-section") {
                    SideBarSectionContent {
                        NavItem(
                            presentation = presentation,
                            selected = Signal::derive_local(move || controller.subpage.get().is_none()),
                            icon = AnyView::new(view! { Icon(name = IconName::Calendar, size = 18.0) }),
                            label = AnyView::new(view! { {move || text("cal-nav-calendar")} }),
                            tooltip = Signal::derive_local(|| text("cal-nav-calendar")),
                            on_click = UnsyncCallback::new(move |()| controller.subpage.set(None)),
                        ) {}
                        NavItem(
                            presentation = presentation,
                            selected = Signal::derive_local(move || controller.subpage.get() == Some(Subpage::Tasks)),
                            icon = AnyView::new(view! { Icon(name = IconName::ListTodo, size = 18.0) }),
                            label = AnyView::new(view! { {move || text("cal-tasks")} }),
                            trailing = Some(AnyView::new(view! {
                                box(class = "cal-sb-trailing-pill") {
                                    text(class = "cal-sb-cal-count cal-tabular") {
                                        {move || controller.open_todo_count().to_string()}
                                    }
                                }
                            })),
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

                box(class = "cal-sb-divider") {}

                SideBarSection(class = "cal-sb-section") {
                    SideBarSectionHeader {
                        SideBarSectionTitle { {move || text("cal-calendars")} }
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
                                on:click = move |_| controller.open_import_file_picker(),
                            )
                        }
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
                                        let (badge_bg, badge_fg) = if cal.visible {
                                            (
                                                color_hex.clone(),
                                                "var(--gds-primary-foreground)".to_owned(),
                                            )
                                        } else {
                                            ("transparent".to_owned(), color_hex.clone())
                                        };
                                        let name = cal.display_name.clone();
                                        let monogram = calendar_monogram(&name);
                                        let tip_text = format!(
                                            "{} ({})",
                                            cal.display_name,
                                            format_event_count(count)
                                        );
                                        let read_only = cal.read_only;
                                        let reserve = read_only.then_some(12.0);
                                        let badge = AnyView::new(view! {
                                            box(class = "cal-sb-cal-badge-slot") {
                                                box(
                                                    class = "cal-sb-cal-badge",
                                                    style:background-color = badge_bg,
                                                    style:border-color = color_hex,
                                                ) {
                                                    text(
                                                        class = "cal-sb-cal-monogram",
                                                        style:color = badge_fg,
                                                    ) {
                                                        {monogram}
                                                    }
                                                }
                                            }
                                        });
                                        let trailing = AnyView::new(view! {
                                            row(class = "cal-sb-trailing-pill") {
                                                {if read_only {
                                                    AnyView::new(view! {
                                                        Icon(name = IconName::Lock, size = 11.0, class = "cal-muted")
                                                    })
                                                } else {
                                                    AnyView::new(())
                                                }}
                                                text(class = "cal-sb-cal-count cal-tabular") {
                                                    {count.to_string()}
                                                }
                                            }
                                        });
                                        AnyView::new(view! {
                                            NavItem(
                                                presentation = presentation,
                                                class = if cal.visible { "" } else { "cal-sb-cal-row-hidden" },
                                                icon = badge,
                                                label = AnyView::new(view! { {name} }),
                                                trailing = Some(trailing),
                                                reserve_trailing_keytip = reserve,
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
            }
            SideBarFooter {
                {move || {
                    if rail_collapsed.get() || compact_height.get() {
                        return AnyView::new(());
                    }
                    let plan = controller.reminder_plan();
                    let Some(due) = plan.due.first().cloned() else {
                        return AnyView::new(());
                    };
                    let key_snooze = due.key.clone();
                    let key_dismiss = due.key;
                    let summary = due.occurrence.event.summary.clone();
                    AnyView::new(view! {
                        column(class = "cal-sb-due-wrap") {
                            column(class = "cal-sb-due-pill") {
                                row(class = "cal-sb-due-head") {
                                    Icon(name = IconName::Bell, size = 13.0, class = "cal-sb-due-icon")
                                    text(class = "cal-sb-due-title cal-ellipsis") { {summary} }
                                    IconButton(
                                        icon = IconName::X,
                                        size = ButtonSize::IconXs,
                                        label = text("cal-dismiss"),
                                        on:click = move |_| controller.dismiss_reminder(&key_dismiss),
                                    )
                                }
                                row(class = "cal-sb-due-actions") {
                                    Button(
                                        variant = ButtonVariant::Outline,
                                        size = ButtonSize::Xs,
                                        on:click = move |_| controller.snooze_reminder(&key_snooze, 10),
                                    ) { {text("cal-snooze")} }
                                }
                            }
                        }
                    })
                }}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::calendar_monogram;

    #[test]
    fn calendar_monogram_formats_latin_and_cjk_names() {
        assert_eq!(calendar_monogram("Work"), "Wo");
        assert_eq!(calendar_monogram("Wayland OSS"), "WO");
        assert_eq!(calendar_monogram("Personal"), "Pe");
        assert_eq!(calendar_monogram("Holidays"), "Ho");
        assert_eq!(calendar_monogram("Releases (webcal)"), "Re");
        assert_eq!(calendar_monogram("工作"), "工");
        assert_eq!(calendar_monogram("节假日"), "节");
        assert_eq!(calendar_monogram(""), "•");
        assert_eq!(calendar_monogram("A"), "A");
    }
}
