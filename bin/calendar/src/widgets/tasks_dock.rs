//! Tasks (`VTODO`) quick-add and 1-click time-blocking body for `RightSidePane`.

use gds::{
    i18n::text_untracked as text,
    ui::{
        CheckboxProps, CheckboxSize, EmptyStateProps, IconButtonProps, IconName, TagProps, TagSize,
        TagTone, button::ButtonSize, checkbox::bool_binding, field::InputFieldProps,
    },
};
use zgui::{
    component, include_css,
    prelude::*,
    reactive::UnsyncCallback,
    view,
    view::install_stylesheet,
    vocab::{Key, NamedKey},
};
use zgui_ui_primitives::Binding;

use crate::{
    entities::{TodoDue, TodoItem, TodoStatus},
    features::{formatting::accent_css, workspace_state::CalendarController},
    shared::time::{format_month_day, format_time},
};

const SHEET: &str = "gds-calendar-tasks-dock";
const CSS: &str = include_css!("tasks_dock.css");

#[component]
pub fn TasksDockBody(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let draft_title = RwSignal::new_local(String::new());
    let title_bind = Binding::controlled(
        Signal::derive_local(move || draft_title.get()),
        move |v: String| draft_title.set(v),
    );

    let add_quick_task = move || {
        let title = draft_title.get_untracked();
        if title.trim().is_empty() {
            return;
        }
        controller.create_todo(title, 5, None);
        draft_title.set(String::new());
    };

    view! {
        column(class = "cal-tdock-body") {
            box(class = "cal-tdock-compose") {
                InputField(
                    class = "cal-tdock-input",
                    value = title_bind,
                    compact = true,
                    clearable = true,
                    leading_icon = IconName::Plus,
                    placeholder = Signal::derive_local(|| text("cal-tasks-quick-add-ph")),
                    label = Signal::derive_local(|| text("cal-tasks")),
                    on_clear = UnsyncCallback::new(move |()| draft_title.set(String::new())),
                    on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                        if ev.key == Key::Named(NamedKey::Enter) {
                            ev.prevent_default();
                            ev.stop_propagation();
                            add_quick_task();
                        }
                    },
                )
            }

            scroll(class = "cal-tdock-scroll") {
                column(class = "cal-tdock-list") {
                    {move || {
                        let open: Vec<TodoItem> = controller
                            .todos
                            .get()
                            .into_iter()
                            .filter(|t| !matches!(t.status, TodoStatus::Completed | TodoStatus::Cancelled))
                            .collect();
                        if open.is_empty() {
                            return AnyView::new(view! {
                                EmptyState(
                                    icon = IconName::CircleCheck,
                                    description = Signal::derive_local(|| text("cal-tasks-empty")),
                                    compact = true,
                                )
                            });
                        }
                        let now = controller.now_utc();
                        let zone = controller.display_zone();
                        let use_24h = controller.use_24h();

                        let rows: Vec<AnyView> = open
                            .into_iter()
                            .map(|item| {
                                let overdue = item.is_overdue(now, zone);
                                let uid_toggle = item.uid.clone();
                                let uid_sched = item.uid.clone();
                                let col = controller.collection_for(&item.calendar_id);
                                let accent = col
                                    .as_ref()
                                    .map(|c| accent_css(c.color.hex))
                                    .unwrap_or_else(|| "var(--gds-primary)".to_owned());
                                let prio_badge = match item.priority {
                                    1..=3 => Some((text("cal-prio-high"), TagTone::Danger)),
                                    4..=6 => Some((text("cal-prio-normal"), TagTone::Default)),
                                    7..=9 => Some((text("cal-prio-low"), TagTone::Default)),
                                    _ => None,
                                };
                                let due_label = item.due.map(|due| match due {
                                    TodoDue::Date(d) => format_month_day(d),
                                    TodoDue::Floating(dt) => format!(
                                        "{} {}",
                                        format_month_day(dt.date()),
                                        format_time(dt.time(), use_24h)
                                    ),
                                    TodoDue::Zoned { at, .. } => {
                                        let local = at.with_timezone(&zone).naive_local();
                                        format!(
                                            "{} {}",
                                            format_month_day(local.date()),
                                            format_time(local.time(), use_24h)
                                        )
                                    }
                                });
                                let summary = item.summary;
                                let checked_bind = bool_binding(
                                    Signal::stored_local(false),
                                    move |_| controller.toggle_todo(&uid_toggle),
                                );
                                AnyView::new(view! {
                                    row(class = "cal-tdock-item") {
                                        Checkbox(
                                            checked = checked_bind,
                                            size = CheckboxSize::Sm,
                                            a11y_label = Signal::stored_local(summary.clone()),
                                            class = "cal-tdock-check",
                                        )
                                        column(class = "cal-tdock-item__body") {
                                            text(class = "cal-tdock-item__title cal-ellipsis") { {summary} }
                                            row(class = "cal-tdock-item__meta") {
                                                box(class = "cal-dot", style:background-color = accent) {}
                                                {prio_badge.map(|(label, tone)| AnyView::new(view! {
                                                    Tag(tone = tone, size = TagSize::Xs) { {label} }
                                                }))}
                                                {due_label.map(|due_text| {
                                                    let tone = if overdue {
                                                        TagTone::Danger
                                                    } else {
                                                        TagTone::Default
                                                    };
                                                    AnyView::new(view! {
                                                        Tag(tone = tone, size = TagSize::Xs, tabular = true) { {due_text} }
                                                    })
                                                })}
                                            }
                                        }
                                        IconButton(
                                            icon = IconName::Calendar,
                                            size = ButtonSize::IconXs,
                                            label = text("cal-tasks-schedule"),
                                            on:click = move |_| {
                                                let _ = controller.schedule_todo_time_block(&uid_sched, None, 60);
                                            },
                                        )
                                    }
                                })
                            })
                            .collect();

                        AnyView::new(view! {
                            column(class = "cal-tdock-rows") { {rows} }
                        })
                    }}
                }
            }
        }
    }
}
