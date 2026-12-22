//! RFC 5545 `VTODO` Tasks workspace backed by atomic vdir persistence (`TodoRepository`).

use std::str::FromStr as _;

use chrono::NaiveDateTime;
use gds::{
    i18n::text_untracked as text,
    ui::{
        CheckboxProps, CheckboxSize, EmptyStateProps, IconButtonProps, IconName, SelectFieldProps,
        SelectOption, TagProps, TagSize, TagTone,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        checkbox::bool_binding,
        field::{InputFieldProps, TextareaFieldProps},
        notifications,
        page::{ContentPageProps, PageContentProps, PageHeaderProps, PageTitleProps},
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
    entities::{CalendarId, EventUid, TodoDue, TodoItem, TodoStatus, resolve_local},
    features::{formatting::accent_css, workspace_state::CalendarController},
    shared::time::{
        format_date_input, format_month_day, format_time, format_time_input, parse_date_input,
        parse_time_input,
    },
};

const SHEET: &str = "gds-calendar-tasks";
const CSS: &str = include_css!("tasks_view.css");

fn bind_signal(sig: RwSignal<String, LocalStorage>) -> Binding<String> {
    Binding::controlled(Signal::derive_local(move || sig.get()), move |v: String| {
        sig.set(v);
    })
}

#[allow(clippy::too_many_lines)]
#[component]
pub fn TasksView(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let draft_title = RwSignal::new_local(String::new());
    let draft_due = RwSignal::new_local(String::new());
    let draft_priority = RwSignal::new_local("5".to_owned());
    let draft_calendar =
        RwSignal::new_local(controller.default_writable_calendar().as_str().to_owned());

    let editing_uid = RwSignal::new_local(Option::<EventUid>::None);
    let edit_title = RwSignal::new_local(String::new());
    let edit_due_date = RwSignal::new_local(String::new());
    let edit_due_time = RwSignal::new_local(String::new());
    let edit_priority = RwSignal::new_local("0".to_owned());
    let edit_calendar = RwSignal::new_local(String::new());
    let edit_percent = RwSignal::new_local("0".to_owned());
    let edit_description = RwSignal::new_local(String::new());

    let add_task = move || {
        let title = draft_title.get_untracked();
        if title.trim().is_empty() {
            return;
        }
        let raw_due = draft_due.get_untracked();
        let due = if raw_due.trim().is_empty() {
            None
        } else if let Some(date) = parse_date_input(&raw_due) {
            Some(TodoDue::Date(date))
        } else {
            notifications::warning(text("cal-goto-invalid"));
            return;
        };
        let prio = draft_priority.get_untracked().parse::<u8>().unwrap_or(5);
        let cal_raw = draft_calendar.get_untracked();
        let cal_id = CalendarId::from_str(&cal_raw)
            .unwrap_or_else(|_| controller.default_writable_calendar());
        controller.create_todo_full(title, cal_id, prio, due, String::new(), 0);
        draft_title.set(String::new());
        draft_due.set(String::new());
    };

    view! {
        ContentPage {
            PageHeader {
                PageTitle { {move || text("cal-tasks")} }
            }
            PageContent {
                scroll(class = "cal-tasks-scroll") {
                    column(class = "cal-tasks") {
                        column(class = "cal-tasks__compose") {
                            InputField(
                                class = "cal-tasks__input",
                                value = bind_signal(draft_title),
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
                            row(class = "cal-tasks__compose-meta") {
                                box(class = "cal-tasks__due-input") {
                                    InputField(
                                        value = bind_signal(draft_due),
                                        compact = true,
                                        clearable = true,
                                        placeholder = Signal::derive_local(|| text("cal-tasks-due-ph")),
                                        label = Signal::derive_local(|| text("cal-tasks-due-label")),
                                        on_clear = UnsyncCallback::new(move |()| draft_due.set(String::new())),
                                    )
                                }
                                box(class = "cal-tasks__prio") {
                                    SelectField(
                                        value = bind_signal(draft_priority),
                                        compact = true,
                                        options = Signal::derive_local(|| {
                                            vec![
                                                SelectOption::new("0", text("cal-prio-none")),
                                                SelectOption::new("1", text("cal-prio-high")),
                                                SelectOption::new("5", text("cal-prio-normal")),
                                                SelectOption::new("9", text("cal-prio-low")),
                                            ]
                                        }),
                                    )
                                }
                                box(class = "cal-tasks__cal-select") {
                                    SelectField(
                                        value = bind_signal(draft_calendar),
                                        compact = true,
                                        options = Signal::derive_local(move || {
                                            controller
                                                .collections()
                                                .into_iter()
                                                .filter(|c| !c.read_only)
                                                .map(|c| {
                                                    SelectOption::new(c.id.as_str(), c.display_name)
                                                        .swatch(accent_css(c.color.hex))
                                                })
                                                .collect::<Vec<_>>()
                                        }),
                                    )
                                }
                                box(class = "cal-tasks__compose-spacer") {}
                                Button(
                                    variant = ButtonVariant::Default,
                                    size = ButtonSize::Sm,
                                    icon = IconName::Plus,
                                    disabled = Signal::derive_local(move || draft_title.with(|t| t.trim().is_empty())),
                                    on:click = move |_| add_task(),
                                ) { {text("cal-add")} }
                            }
                        }

                        {move || {
                            let all = controller.todos.get();
                            if all.is_empty() {
                                return AnyView::new(view! {
                                    EmptyState(
                                        icon = IconName::CircleCheck,
                                        icon_size = 28.0,
                                        description = Signal::derive_local(|| text("cal-tasks-empty")),
                                    )
                                });
                            }
                            let now = controller.now_utc();
                            let zone = controller.display_zone();
                            let use_24h = controller.use_24h();
                            let active_edit = editing_uid.get();
                            let writable_cols: Vec<_> = controller
                                .collections()
                                .into_iter()
                                .filter(|c| !c.read_only)
                                .collect();
                            let (done, open): (Vec<TodoItem>, Vec<TodoItem>) = all
                                .into_iter()
                                .partition(|t| matches!(t.status, TodoStatus::Completed | TodoStatus::Cancelled));

                            let render_row = |item: TodoItem| {
                                let is_done = item.status == TodoStatus::Completed;
                                let is_editing = active_edit.as_ref() == Some(&item.uid);
                                let overdue = item.is_overdue(now, zone);
                                let uid_toggle = item.uid.clone();
                                let uid_del = item.uid.clone();
                                let uid_sched = item.uid.clone();
                                let uid_edit = item.uid.clone();
                                let seed_item = item.clone();
                                let save_base = item.clone();

                                let col = controller.collection_for(&item.calendar_id);
                                let accent = col
                                    .as_ref()
                                    .map(|c| accent_css(c.color.hex))
                                    .unwrap_or_else(|| "var(--gds-primary)".to_owned());
                                let cal_name = col
                                    .as_ref()
                                    .map(|c| c.display_name.clone())
                                    .unwrap_or_else(|| item.calendar_id.to_string());
                                let prio_badge = match item.priority {
                                    1..=3 => Some((text("cal-prio-high"), TagTone::Danger)),
                                    4..=6 => Some((text("cal-prio-normal"), TagTone::Default)),
                                    7..=9 => Some((text("cal-prio-low"), TagTone::Default)),
                                    _ => None,
                                };
                                let due_label = item.due.as_ref().map(|due| match due {
                                    TodoDue::Date(d) => format_month_day(*d),
                                    TodoDue::Floating(dt) => {
                                        format!("{} {}", format_month_day(dt.date()), format_time(dt.time(), use_24h))
                                    }
                                    TodoDue::Zoned { at, .. } => {
                                        let local = at.with_timezone(&zone).naive_local();
                                        format!("{} {}", format_month_day(local.date()), format_time(local.time(), use_24h))
                                    }
                                });
                                let pct_badge = (item.percent_complete > 0 && !is_done)
                                    .then(|| format!("{}%", item.percent_complete));
                                let summary = item.summary.clone();
                                let desc = item.description.clone();

                                let mut edit_cols = writable_cols.clone();
                                if !edit_cols.iter().any(|c| c.id == item.calendar_id)
                                    && let Some(cur_col) = col.clone()
                                {
                                    edit_cols.push(cur_col);
                                }
                                let edit_cal_options: Vec<SelectOption> = edit_cols
                                    .into_iter()
                                    .map(|c| {
                                        SelectOption::new(c.id.as_str(), c.display_name)
                                            .swatch(accent_css(c.color.hex))
                                    })
                                    .collect();
                                let checked_bind = bool_binding(
                                    Signal::stored_local(is_done),
                                    move |_| controller.toggle_todo(&uid_toggle),
                                );

                                AnyView::new(view! {
                                    column(
                                        class = "cal-task-card",
                                        class:cal-task-row-done = is_done && !is_editing,
                                    ) {
                                        row(class = "cal-task-row") {
                                            Checkbox(
                                                checked = checked_bind,
                                                size = CheckboxSize::Sm,
                                                a11y_label = Signal::stored_local(summary.clone()),
                                            )
                                            column(class = "cal-task-body") {
                                                row(class = "cal-task-head") {
                                                    text(
                                                        class = "cal-task-title cal-ellipsis",
                                                        class:cal-task-title-done = is_done,
                                                    ) { {summary} }
                                                    {prio_badge.map(|(label, tone)| AnyView::new(view! {
                                                        Tag(tone = tone, size = TagSize::Xs) { {label} }
                                                    }))}
                                                    {pct_badge.map(|pct| AnyView::new(view! {
                                                        Tag(size = TagSize::Xs, tabular = true) { {pct} }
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
                                            row(class = "cal-task-actions") {
                                                {(!is_done).then(|| AnyView::new(view! {
                                                    IconButton(
                                                        icon = IconName::Calendar,
                                                        size = ButtonSize::IconXs,
                                                        label = text("cal-tasks-schedule"),
                                                        on:click = move |_| {
                                                            let _ = controller.schedule_todo_time_block(&uid_sched, None, 60);
                                                        },
                                                    )
                                                }))}
                                                IconButton(
                                                    icon = IconName::Pencil,
                                                    size = ButtonSize::IconXs,
                                                    label = text("cal-edit"),
                                                    toggled = Signal::stored_local(is_editing),
                                                    on:click = move |_| {
                                                        if editing_uid.get_untracked().as_ref() == Some(&uid_edit) {
                                                            editing_uid.set(None);
                                                            return;
                                                        }
                                                        edit_title.set(seed_item.summary.clone());
                                                        let (d_str, t_str) = match &seed_item.due {
                                                            None => (String::new(), String::new()),
                                                            Some(TodoDue::Date(d)) => (format_date_input(*d), String::new()),
                                                            Some(TodoDue::Floating(dt)) => (
                                                                format_date_input(dt.date()),
                                                                format_time_input(dt.time()),
                                                            ),
                                                            Some(TodoDue::Zoned { at, .. }) => {
                                                                let local = at.with_timezone(&zone).naive_local();
                                                                (
                                                                    format_date_input(local.date()),
                                                                    format_time_input(local.time()),
                                                                )
                                                            }
                                                        };
                                                        edit_due_date.set(d_str);
                                                        edit_due_time.set(t_str);
                                                        edit_priority.set(seed_item.priority.to_string());
                                                        edit_calendar.set(seed_item.calendar_id.as_str().to_owned());
                                                        let snapped_pct = match seed_item.percent_complete {
                                                            0..=12 => "0",
                                                            13..=37 => "25",
                                                            38..=62 => "50",
                                                            63..=87 => "75",
                                                            _ => "100",
                                                        };
                                                        edit_percent.set(snapped_pct.to_owned());
                                                        edit_description.set(seed_item.description.clone());
                                                        editing_uid.set(Some(uid_edit.clone()));
                                                    },
                                                )
                                                IconButton(
                                                    icon = IconName::Trash,
                                                    size = ButtonSize::IconXs,
                                                    label = text("cal-delete"),
                                                    on:click = move |_| {
                                                        if editing_uid.get_untracked().as_ref() == Some(&uid_del) {
                                                            editing_uid.set(None);
                                                        }
                                                        controller.delete_todo(&uid_del);
                                                    },
                                                )
                                            }
                                        }

                                        {is_editing.then(|| AnyView::new(view! {
                                            column(class = "cal-task-editor") {
                                                InputField(
                                                    class = "cal-task-editor__full",
                                                    value = bind_signal(edit_title),
                                                    compact = true,
                                                    label = Signal::derive_local(|| text("cal-ed-title")),
                                                    placeholder = Signal::derive_local(|| text("cal-tasks-placeholder")),
                                                )
                                                row(class = "cal-task-editor__grid") {
                                                    box(class = "cal-task-editor__date") {
                                                        InputField(
                                                            value = bind_signal(edit_due_date),
                                                            compact = true,
                                                            clearable = true,
                                                            label = Signal::derive_local(|| text("cal-tasks-due-label")),
                                                            placeholder = Signal::derive_local(|| text("cal-tasks-due-ph")),
                                                            on_clear = UnsyncCallback::new(move |()| edit_due_date.set(String::new())),
                                                        )
                                                    }
                                                    box(class = "cal-task-editor__time") {
                                                        InputField(
                                                            value = bind_signal(edit_due_time),
                                                            compact = true,
                                                            clearable = true,
                                                            label = Signal::derive_local(|| text("cal-tasks-time-label")),
                                                            placeholder = Signal::derive_local(|| text("cal-tasks-time-ph")),
                                                            on_clear = UnsyncCallback::new(move |()| edit_due_time.set(String::new())),
                                                        )
                                                    }
                                                    box(class = "cal-task-editor__select") {
                                                        SelectField(
                                                            value = bind_signal(edit_priority),
                                                            compact = true,
                                                            options = Signal::derive_local(|| {
                                                                vec![
                                                                    SelectOption::new("0", text("cal-prio-none")),
                                                                    SelectOption::new("1", text("cal-prio-high")),
                                                                    SelectOption::new("5", text("cal-prio-normal")),
                                                                    SelectOption::new("9", text("cal-prio-low")),
                                                                ]
                                                            }),
                                                        )
                                                    }
                                                    box(class = "cal-task-editor__select") {
                                                        SelectField(
                                                            value = bind_signal(edit_percent),
                                                            compact = true,
                                                            options = Signal::stored_local(vec![
                                                                SelectOption::new("0", "0%"),
                                                                SelectOption::new("25", "25%"),
                                                                SelectOption::new("50", "50%"),
                                                                SelectOption::new("75", "75%"),
                                                                SelectOption::new("100", "100%"),
                                                            ]),
                                                        )
                                                    }
                                                    box(class = "cal-task-editor__cal") {
                                                        SelectField(
                                                            value = bind_signal(edit_calendar),
                                                            compact = true,
                                                            options = Signal::stored_local(edit_cal_options),
                                                        )
                                                    }
                                                }
                                                TextareaField(
                                                    value = bind_signal(edit_description),
                                                    label = text("cal-notes"),
                                                    placeholder = text("cal-tasks-notes-ph"),
                                                )
                                                row(class = "cal-task-editor__footer") {
                                                    Button(
                                                        variant = ButtonVariant::Outline,
                                                        size = ButtonSize::Sm,
                                                        on:click = move |_| editing_uid.set(None),
                                                    ) { {text("cal-cancel")} }
                                                    Button(
                                                        variant = ButtonVariant::Default,
                                                        size = ButtonSize::Sm,
                                                        icon = IconName::Check,
                                                        on:click = move |_| {
                                                            let title = edit_title.get_untracked();
                                                            if title.trim().is_empty() {
                                                                return;
                                                            }
                                                            let raw_d = edit_due_date.get_untracked();
                                                            let raw_t = edit_due_time.get_untracked();
                                                            let due = if raw_d.trim().is_empty() {
                                                                None
                                                            } else if let Some(d) = parse_date_input(&raw_d) {
                                                                if raw_t.trim().is_empty() {
                                                                    Some(TodoDue::Date(d))
                                                                } else if let Some(t) = parse_time_input(&raw_t) {
                                                                    let z = controller.prefs.snapshot().display_zone();
                                                                    let local = resolve_local(z, NaiveDateTime::new(d, t));
                                                                    Some(TodoDue::Zoned {
                                                                        at: local.fixed_offset(),
                                                                        tzid: z.name().to_owned(),
                                                                    })
                                                                } else {
                                                                    notifications::warning(text("cal-goto-invalid"));
                                                                    return;
                                                                }
                                                            } else {
                                                                notifications::warning(text("cal-goto-invalid"));
                                                                return;
                                                            };
                                                            let mut next = save_base.clone();
                                                            next.summary = title;
                                                            next.due = due;
                                                            next.priority = edit_priority.get_untracked().parse::<u8>().unwrap_or(0);
                                                            next.percent_complete = edit_percent.get_untracked().parse::<u8>().unwrap_or(0);
                                                            next.description = edit_description.get_untracked();
                                                            if let Ok(cid) = CalendarId::from_str(&edit_calendar.get_untracked()) {
                                                                next.calendar_id = cid;
                                                            }
                                                            controller.update_todo(next);
                                                            editing_uid.set(None);
                                                        },
                                                    ) { {text("cal-save")} }
                                                }
                                            }
                                        }))}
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
                                                Tag(size = TagSize::Xs, tabular = true) { {open_count.to_string()} }
                                            }
                                            column(class = "cal-tasks__list") { {open_rows} }
                                        }
                                    }))}
                                    {(!done_rows.is_empty()).then(|| AnyView::new(view! {
                                        column(class = "cal-tasks__group") {
                                            row(class = "cal-tasks__group-head") {
                                                text(class = "cal-tasks__group-title") { {text("cal-tasks-completed")} }
                                                Tag(size = TagSize::Xs, tabular = true) { {done_count.to_string()} }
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
