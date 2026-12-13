//! RFC 5545 `VTODO` Tasks workspace backed by atomic vdir persistence (`TodoRepository`).

use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName, IconProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::InputFieldProps,
        page::{ContentPageProps, PageContentProps, PageHeaderProps, PageTitleProps},
    },
};
use zgui::{
    component, include_css,
    prelude::*,
    reactive::UnsyncCallback,
    view,
    view::install_stylesheet,
    vocab::{Key, NamedKey, Role},
};
use zgui_ui::{
    SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps, SelectValueProps,
};
use zgui_ui_primitives::Binding;

use crate::{
    entities::{TodoDue, TodoItem, TodoStatus},
    features::{formatting::accent_css, workspace_state::CalendarController},
    shared::time::{format_month_day, format_time},
};

const SHEET: &str = "gds-calendar-tasks";
const CSS: &str = include_css!("tasks_view.css");

#[component]
pub fn TasksView(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let draft_title = RwSignal::new_local(String::new());
    let draft_priority = RwSignal::new_local("5".to_owned());

    let title_bind = Binding::controlled(
        Signal::derive_local(move || draft_title.get()),
        move |v: String| draft_title.set(v),
    );
    let prio_bind = Binding::controlled(
        Signal::derive_local(move || draft_priority.get()),
        move |v: String| draft_priority.set(v),
    );

    let add_task = move || {
        let title = draft_title.get_untracked();
        if title.trim().is_empty() {
            return;
        }
        let prio = draft_priority.get_untracked().parse::<u8>().unwrap_or(5);
        let due = Some(controller.today_untracked() + chrono::Duration::days(2));
        controller.create_todo(title, prio, due);
        draft_title.set(String::new());
    };

    view! {
        ContentPage {
            PageHeader {
                PageTitle { {move || text("cal-tasks")} }
            }
            PageContent {
                scroll(class = "cal-tasks-scroll") {
                    column(class = "cal-tasks") {
                row(class = "cal-tasks__compose") {
                    InputField(
                        class = "cal-tasks__input",
                        value = title_bind,
                        compact = true,
                        clearable = true,
                        leading_icon = IconName::ListTodo,
                        placeholder = Signal::derive_local(|| text("cal-tasks-placeholder")),
                        label = Signal::derive_local(|| text("cal-tasks")),
                        on_clear = UnsyncCallback::new(move |()| draft_title.set(String::new())),
                        on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                            if ev.key == Key::Named(NamedKey::Enter) {
                                ev.prevent_default();
                                ev.stop_propagation();
                                add_task();
                            }
                        },
                    )
                    box(class = "cal-tasks__prio") {
                        Select(value = prio_bind) {
                            SelectTrigger { SelectValue() }
                            SelectContent {
                                SelectItem(value = "1".to_owned(), text = text("cal-prio-high")) { {text("cal-prio-high")} }
                                SelectItem(value = "5".to_owned(), text = text("cal-prio-normal")) { {text("cal-prio-normal")} }
                                SelectItem(value = "9".to_owned(), text = text("cal-prio-low")) { {text("cal-prio-low")} }
                            }
                        }
                    }
                    Button(
                        variant = ButtonVariant::Default,
                        size = ButtonSize::Sm,
                        icon = IconName::Plus,
                        disabled = Signal::derive_local(move || draft_title.with(|t| t.trim().is_empty())),
                        on:click = move |_| add_task(),
                    ) { {text("cal-add")} }
                }

                {move || {
                    let all = controller.todos.get();
                    if all.is_empty() {
                        return AnyView::new(view! {
                            column(class = "cal-tasks__empty") {
                                Icon(name = IconName::CircleCheck, size = 28.0, class = "cal-muted")
                                text(class = "cal-tasks__empty-text") { {text("cal-tasks-empty")} }
                            }
                        });
                    }
                    let now = controller.now_utc();
                    let zone = controller.display_zone();
                    let use_24h = controller.use_24h();
                    let (done, open): (Vec<TodoItem>, Vec<TodoItem>) = all
                        .into_iter()
                        .partition(|t| matches!(t.status, TodoStatus::Completed | TodoStatus::Cancelled));

                    let render_row = |item: TodoItem| {
                        let is_done = item.status == TodoStatus::Completed;
                        let overdue = item.is_overdue(now, zone);
                        let uid_toggle = item.uid.clone();
                        let uid_del = item.uid.clone();
                        let col = controller.collection_for(&item.calendar_id);
                        let accent = col
                            .as_ref()
                            .map(|c| accent_css(c.color.hex))
                            .unwrap_or_else(|| "#3B82F6".to_owned());
                        let cal_name = col
                            .as_ref()
                            .map(|c| c.display_name.clone())
                            .unwrap_or_else(|| item.calendar_id.to_string());
                        let prio_badge = match item.priority {
                            1..=3 => Some((text("cal-prio-high"), "cal-badge cal-badge--error")),
                            4..=6 => Some((text("cal-prio-normal"), "cal-badge")),
                            7..=9 => Some((text("cal-prio-low"), "cal-badge")),
                            _ => None,
                        };
                        let due_label = item.due.map(|due| match due {
                            TodoDue::Date(d) => format_month_day(d),
                            TodoDue::Floating(dt) => {
                                format!("{} {}", format_month_day(dt.date()), format_time(dt.time(), use_24h))
                            }
                            TodoDue::Zoned { at, .. } => {
                                let local = at.with_timezone(&zone).naive_local();
                                format!("{} {}", format_month_day(local.date()), format_time(local.time(), use_24h))
                            }
                        });
                        let summary = item.summary.clone();
                        let desc = item.description.clone();
                        AnyView::new(view! {
                            row(
                                class = "cal-task-row",
                                class:cal-task-row-done = is_done,
                            ) {
                                box(
                                    class = "cal-task-check",
                                    class:cal-task-check-done = is_done,
                                    a11y:role = Role::CheckBox,
                                    a11y:label = summary.clone(),
                                    on:click = move |_| controller.toggle_todo(&uid_toggle),
                                ) {
                                    {is_done.then(|| AnyView::new(view! {
                                        Icon(name = IconName::Check, size = 12.0, class = "cal-task-check-icon")
                                    }))}
                                }
                                column(class = "cal-task-body") {
                                    row(class = "cal-task-head") {
                                        text(
                                            class = "cal-task-title cal-ellipsis",
                                            class:cal-task-title-done = is_done,
                                        ) { {summary} }
                                        {prio_badge.map(|(label, cls)| AnyView::new(view! {
                                            text(class = cls) { {label} }
                                        }))}
                                        {due_label.map(|due_text| {
                                            let cls = if overdue {
                                                "cal-badge cal-badge--error cal-tabular"
                                            } else {
                                                "cal-badge cal-tabular"
                                            };
                                            AnyView::new(view! { text(class = cls) { {due_text} } })
                                        })}
                                    }
                                    row(class = "cal-task-meta") {
                                        box(class = "cal-dot", style:background-color = accent) {}
                                        text(class = "cal-task-meta-text") { {cal_name} }
                                        {(!desc.is_empty()).then(|| AnyView::new(view! {
                                            text(class = "cal-task-meta-text cal-ellipsis") {
                                                {format!("· {desc}")}
                                            }
                                        }))}
                                    }
                                }
                                IconButton(
                                    icon = IconName::Trash,
                                    size = ButtonSize::IconXs,
                                    label = text("cal-delete"),
                                    on:click = move |_| controller.delete_todo(&uid_del),
                                )
                            }
                        })
                    };

                    let open_count = open.len();
                    let done_count = done.len();
                    let open_rows: Vec<AnyView> = open.into_iter().map(render_row).collect();
                    let done_rows: Vec<AnyView> = done.into_iter().map(render_row).collect();

                    AnyView::new(view! {
                        column(class = "cal-tasks__sections") {
                            {(!open_rows.is_empty()).then(|| AnyView::new(view! {
                                column(class = "cal-tasks__group") {
                                    row(class = "cal-tasks__group-head") {
                                        text(class = "cal-tasks__group-title") { {text("cal-tasks-open")} }
                                        text(class = "cal-badge cal-tabular") { {open_count.to_string()} }
                                    }
                                    column(class = "cal-tasks__list") { {open_rows} }
                                }
                            }))}
                            {(!done_rows.is_empty()).then(|| AnyView::new(view! {
                                column(class = "cal-tasks__group") {
                                    row(class = "cal-tasks__group-head") {
                                        text(class = "cal-tasks__group-title") { {text("cal-tasks-completed")} }
                                        text(class = "cal-badge cal-tabular") { {done_count.to_string()} }
                                    }
                                    column(class = "cal-tasks__list") { {done_rows} }
                                }
                            }))}
                        }
                    })
                }}
                    }
                }
            }
        }
    }
}
