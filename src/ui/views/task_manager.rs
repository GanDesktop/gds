//! Live, read-only view of the application's registered task scopes and tasks.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Memo, RwSignal, Signal, StoredValue, on_cleanup_local};
use zgui::view::time::{IntervalHandle, set_interval};
use zgui::view::{Either, events, install_stylesheet};
use zgui::vocab::{Key, Modifiers, NamedKey, Role};
use zgui::{component, css, view};
use zgui_ui::prelude::*;

use crate::app::Gds;
use crate::i18n;
use crate::service::task_manager::{
    Execution, Snapshot as TaskSnapshot, TaskSnapshot as TaskRecord,
};
use crate::ui::icon::{IconName, IconProps};
use crate::ui::tooltip::wrap_tokens;

pub(crate) const REFRESH: Duration = Duration::from_millis(250);
const ROW_HEIGHT: f32 = 30.0;
const SHEET: &str = "gds-task-manager";

const TASK_MANAGER_CSS: &str = css!(
    r#"
.gds-tasks-root {
    display: flex;
    flex-direction: column;
    flex: 1 1 0;
    width: 100%;
    height: 100%;
    min-width: 0;
    min-height: 0;
    background: transparent;
}
.gds-tasks-header {
    display: flex;
    flex-direction: row;
    align-items: center;
    gap: 8px;
    padding: 12px 12px 8px 12px;
    background: transparent;
    color: var(--gds-muted-foreground);
    font-size: var(--gds-text-xs, 12px);
}
.gds-tasks-col-name {
    flex: 1 1 0;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}
.gds-tasks-col-exec {
    width: 130px;
    flex-shrink: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--gds-muted-foreground);
}
.gds-tasks-col-age {
    width: 75px;
    flex-shrink: 0;
    white-space: nowrap;
    color: var(--gds-muted-foreground);
}
.gds-tasks-row[data-selected="true"] .gds-tasks-col-exec,
.gds-tasks-row[data-selected="true"] .gds-tasks-col-age,
.gds-tasks-row[data-selected="true"] .gds-tasks-row-id {
    color: inherit;
}
.gds-tasks-body {
    flex: 1 1 0;
    min-height: 0;
    width: 100%;
    overflow: hidden;
    display: flex;
    flex-direction: column;
}
.gds-tasks-list {
    flex: 1 1 0;
    min-height: 0;
    width: 100%;
    height: 100%;
    overflow-x: hidden;
}
.gds-list-row.gds-tasks-row {
    min-height: 0;
    padding: 0 12px;
    display: flex;
    flex-direction: row;
    align-items: center;
    gap: 8px;
    width: 100%;
    height: 30px;
    font-size: var(--gds-text-xs, 12px);
    cursor: pointer;
    box-sizing: border-box;
}
.gds-tasks-chevron {
    width: 20px;
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
}
.gds-tasks-row-status {
    color: var(--gds-muted-foreground);
}
.gds-tasks-row-status[data-cancelling] {
    color: var(--gds-error);
}
.gds-tasks-row[data-selected="true"] .gds-tasks-row-status {
    color: inherit;
}
.gds-tasks-row-name {
    flex: 1 1 0;
    min-width: 0;
    display: flex;
    flex-direction: row;
    align-items: center;
    gap: 4px;
}
.gds-tasks-row-title {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}
.gds-tasks-row-id {
    color: var(--gds-muted-foreground);
    font-family: var(--gds-font-mono);
    font-size: var(--gds-text-2xs, 10px);
    flex-shrink: 0;
}
.gds-tasks-empty {
    padding: 12px;
    flex-shrink: 0;
    font-size: var(--gds-text-sm, 14px);
    color: var(--gds-muted-foreground);
}
.gds-tasks-detail {
    max-height: 180px;
    flex-shrink: 0;
    border-top: 1px solid var(--gds-border);
    background: transparent;
    padding: 12px;
    overflow-y: auto;
    font-family: var(--gds-font-mono);
    font-size: var(--gds-text-xs, 12px);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    user-select: text;
}
"#
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Scope {
        id: u64,
        index: usize,
        depth: usize,
        has_children: bool,
    },
    Task {
        id: u64,
        index: usize,
        depth: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowKind {
    Empty,
    Scope,
    Task,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ScopeRowData {
    id: u64,
    depth: usize,
    has_children: bool,
    name: String,
    cancelling: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TaskRowMeta {
    id: u64,
    depth: usize,
    name: String,
    cancelling: bool,
    execution: Execution,
}

fn build_rows(snapshot: &TaskSnapshot, collapsed: &HashSet<u64>) -> Vec<Row> {
    fn visit(
        snapshot: &TaskSnapshot,
        collapsed: &HashSet<u64>,
        parents: &HashSet<u64>,
        parent: Option<u64>,
        depth: usize,
        out: &mut Vec<Row>,
    ) {
        for (index, scope) in snapshot.scopes.iter().enumerate() {
            if scope.parent != parent {
                continue;
            }
            let has_children = parents.contains(&scope.id);
            out.push(Row::Scope {
                id: scope.id,
                index,
                depth,
                has_children,
            });
            if !has_children || collapsed.contains(&scope.id) {
                continue;
            }
            for (task_index, task) in snapshot.tasks.iter().enumerate() {
                if task.scope == scope.id {
                    out.push(Row::Task {
                        id: task.id,
                        index: task_index,
                        depth: depth + 1,
                    });
                }
            }
            visit(snapshot, collapsed, parents, Some(scope.id), depth + 1, out);
        }
    }

    let mut rows = Vec::new();
    let parents = snapshot
        .scopes
        .iter()
        .filter_map(|scope| scope.parent)
        .chain(snapshot.tasks.iter().map(|task| task.scope))
        .collect();
    visit(snapshot, collapsed, &parents, None, 0, &mut rows);
    rows
}

fn execution_label(execution: Execution) -> String {
    match execution {
        Execution::Supervisor => i18n::text("logs-tasks-supervisor"),
        Execution::Tokio => i18n::text("logs-tasks-tokio"),
        Execution::Blocking => i18n::text("logs-tasks-blocking"),
        Execution::Thread => i18n::text("logs-tasks-thread"),
    }
}

#[must_use]
pub(crate) fn task_name(task: &TaskRecord) -> String {
    if task.name.is_empty() {
        Path::new(task.source.file())
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    } else {
        task.name.clone()
    }
}

#[must_use]
pub(crate) fn toggle_selected_id(current: Option<u64>, clicked: u64) -> Option<u64> {
    (current != Some(clicked)).then_some(clicked)
}

fn select_with_keyboard(
    ev: &mut EventCx<'_, events::KeyDown>,
    selected: RwSignal<Option<u64>, LocalStorage>,
    id: u64,
) {
    if ev.modifiers == Modifiers::NONE
        && !ev.repeat
        && (matches!(ev.key, Key::Named(NamedKey::Enter | NamedKey::Space))
            || ev.key == Key::character(" "))
    {
        selected.update(|sel| *sel = toggle_selected_id(*sel, id));
        ev.prevent_default();
        ev.stop_propagation();
    }
}

fn render_scope_row(
    row_entry: Memo<Option<Row>>,
    snapshot: RwSignal<TaskSnapshot, LocalStorage>,
    collapsed: RwSignal<HashSet<u64>, LocalStorage>,
    selected: RwSignal<Option<u64>, LocalStorage>,
) -> impl IntoView {
    let scope_data = Memo::new(move |_| {
        let Some(Row::Scope {
            id,
            index,
            depth,
            has_children,
        }) = row_entry.get()
        else {
            return None;
        };
        snapshot.with(|snap| {
            let scope = snap
                .scopes
                .get(index)
                .filter(|s| s.id == id)
                .or_else(|| snap.scopes.iter().find(|s| s.id == id))?;
            Some(ScopeRowData {
                id,
                depth,
                has_children,
                name: scope.name.clone(),
                cancelling: scope.cancelling,
            })
        })
    });
    let has_children = Memo::new(move |_| {
        scope_data.with(|data| data.as_ref().is_some_and(|scope| scope.has_children))
    });
    let chevron = Signal::derive_local(move || {
        let is_collapsed = scope_data.with(|data| {
            data.as_ref()
                .is_some_and(|scope| collapsed.with(|hidden| hidden.contains(&scope.id)))
        });
        if is_collapsed {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        }
    });
    let is_selected = Memo::new(move |_| {
        let sel = selected.get();
        scope_data.with(|data| data.as_ref().is_some_and(|scope| sel == Some(scope.id)))
    });
    let badge_label = Signal::derive_local(move || {
        scope_data.with(|data| {
            let Some(scope) = data.as_ref() else {
                return String::new();
            };
            if scope.cancelling {
                i18n::text("logs-tasks-scope-closing")
            } else if !scope.has_children {
                i18n::text("logs-tasks-scope-idle")
            } else {
                i18n::text("logs-tasks-scope-open")
            }
        })
    });

    view! {
        box(
            class = "gds-list-row gds-tasks-row",
            attr:data-selected = move || is_selected.get().then(|| "true".to_owned()),
            style:padding-left = move || {
                let depth = scope_data
                    .with(|data| data.as_ref().map_or(0, |scope| scope.depth));
                Some(format!("{}px", 12.0 + depth as f32 * 16.0))
            },
            tabindex = Focus::Sequential,
            a11y:role = Role::Button,
            a11y:label = move || {
                let name = scope_data
                    .with(|data| data.as_ref().map_or_else(String::new, |scope| scope.name.clone()));
                let badge = badge_label.get();
                format!("{name}, {badge}")
            },
            attr:data-task-scope = move || {
                scope_data.with(|data| data.as_ref().map(|scope| scope.id.to_string()))
            },
            on:click = move |_| {
                if let Some(Row::Scope { id, .. }) = row_entry.get_untracked() {
                    selected.update(|sel| *sel = toggle_selected_id(*sel, id));
                }
            },
            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                let Some(Row::Scope { id, has_children, .. }) = row_entry.get_untracked() else {
                    return;
                };
                if has_children
                    && ev.modifiers == Modifiers::NONE
                    && matches!(ev.key, Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowRight))
                {
                    collapsed.update(|hidden| {
                        if ev.key == Key::Named(NamedKey::ArrowLeft) {
                            hidden.insert(id);
                        } else {
                            hidden.remove(&id);
                        }
                    });
                    ev.prevent_default();
                    ev.stop_propagation();
                } else {
                    select_with_keyboard(ev, selected, id);
                }
            },
        ) {
            box(class = "gds-tasks-row-name") {
                {move || {
                    if has_children.get() {
                        Either::Left(view! {
                            box(
                                class = "gds-tasks-chevron",
                                on:click = move |ev: &mut EventCx<'_, events::Click>| {
                                    ev.stop_propagation();
                                    if let Some(Row::Scope { id, .. }) = row_entry.get_untracked() {
                                        collapsed.update(|hidden| {
                                            if !hidden.remove(&id) {
                                                hidden.insert(id);
                                            }
                                        });
                                    }
                                },
                            ) {
                                Icon(name = chevron, size = 12.0)
                            }
                        })
                    } else {
                        Either::Right(view! { box(class = "gds-tasks-chevron") {} })
                    }
                }}
                text(class = "gds-tasks-row-title") {{move || {
                    scope_data.with(|data| {
                        data.as_ref()
                            .map_or_else(String::new, |scope| scope.name.clone())
                    })
                }}}
                text(class = "gds-tasks-row-id") {{move || {
                    scope_data.with(|data| {
                        data.as_ref()
                            .map_or_else(String::new, |scope| format!("#{}", scope.id))
                    })
                }}}
                text(
                    class = "gds-tasks-row-status",
                    attr:data-cancelling = move || {
                        scope_data
                            .with(|data| data.as_ref().is_some_and(|scope| scope.cancelling))
                            .then(|| "true".to_owned())
                    },
                ) {{move || badge_label.get()}}
            }
        }
    }
}

fn render_task_row(
    row_entry: Memo<Option<Row>>,
    snapshot: RwSignal<TaskSnapshot, LocalStorage>,
    selected: RwSignal<Option<u64>, LocalStorage>,
) -> impl IntoView {
    let task_meta = Memo::new(move |_| {
        let Some(Row::Task { id, index, depth }) = row_entry.get() else {
            return None;
        };
        snapshot.with(|snap| {
            let task = snap
                .tasks
                .get(index)
                .filter(|t| t.id == id)
                .or_else(|| snap.tasks.iter().find(|t| t.id == id))?;
            Some(TaskRowMeta {
                id,
                depth,
                name: task_name(task),
                cancelling: task.cancelling,
                execution: task.execution,
            })
        })
    });
    let age_text = Memo::new(move |_| {
        let Some(Row::Task { id, index, .. }) = row_entry.get() else {
            return String::new();
        };
        snapshot.with(|snap| {
            snap.tasks
                .get(index)
                .filter(|t| t.id == id)
                .or_else(|| snap.tasks.iter().find(|t| t.id == id))
                .map_or_else(String::new, |task| {
                    format!("{:.1} s", task.age.as_secs_f64())
                })
        })
    });
    let is_selected = Memo::new(move |_| {
        let sel = selected.get();
        task_meta.with(|data| data.as_ref().is_some_and(|task| sel == Some(task.id)))
    });
    let status_label = Signal::derive_local(move || {
        task_meta.with(|data| {
            let Some(task) = data.as_ref() else {
                return String::new();
            };
            if task.cancelling {
                i18n::text("logs-tasks-cancelling")
            } else {
                i18n::text("logs-tasks-active")
            }
        })
    });
    let exec_text = Signal::derive_local(move || {
        task_meta.with(|data| {
            data.as_ref()
                .map_or_else(String::new, |task| execution_label(task.execution))
        })
    });

    view! {
        box(
            class = "gds-list-row gds-tasks-row",
            attr:data-selected = move || is_selected.get().then(|| "true".to_owned()),
            style:padding-left = move || {
                let depth = task_meta
                    .with(|data| data.as_ref().map_or(0, |task| task.depth));
                Some(format!("{}px", 12.0 + depth as f32 * 16.0))
            },
            tabindex = Focus::Sequential,
            a11y:role = Role::Button,
            a11y:label = move || {
                let name = task_meta
                    .with(|data| data.as_ref().map_or_else(String::new, |task| task.name.clone()));
                let exec = exec_text.get();
                let status = status_label.get();
                format!("{name}, {exec}, {status}")
            },
            attr:data-task-entry = move || {
                task_meta.with(|data| data.as_ref().map(|task| task.id.to_string()))
            },
            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                if let Some(Row::Task { id, .. }) = row_entry.get_untracked() {
                    select_with_keyboard(ev, selected, id);
                }
            },
            on:click = move |_| {
                if let Some(Row::Task { id, .. }) = row_entry.get_untracked() {
                    selected.update(|current| {
                        *current = toggle_selected_id(*current, id);
                    });
                }
            },
        ) {
            box(class = "gds-tasks-row-name") {
                text(class = "gds-tasks-row-title") {{move || {
                    task_meta.with(|data| {
                        data.as_ref()
                            .map_or_else(String::new, |task| task.name.clone())
                    })
                }}}
                text(class = "gds-tasks-row-id") {{move || {
                    task_meta.with(|data| {
                        data.as_ref()
                            .map_or_else(String::new, |task| format!("#{}", task.id))
                    })
                }}}
                text(
                    class = "gds-tasks-row-status",
                    attr:data-cancelling = move || {
                        task_meta
                            .with(|data| data.as_ref().is_some_and(|task| task.cancelling))
                            .then(|| "true".to_owned())
                    },
                ) {{move || status_label.get()}}
            }
            text(class = "gds-tasks-col-exec") {{move || exec_text.get()}}
            text(class = "gds-tasks-col-age") {{move || age_text.get()}}
        }
    }
}

#[cfg(test)]
pub(crate) mod test_probe {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    pub(crate) struct TaskProbe {
        pub list_ref: NodeRef,
        pub snapshot: RwSignal<TaskSnapshot, LocalStorage>,
        pub collapsed: RwSignal<HashSet<u64>, LocalStorage>,
        pub selected: RwSignal<Option<u64>, LocalStorage>,
        pub row_count: Signal<usize, LocalStorage>,
        pub tasks_empty: Signal<bool, LocalStorage>,
        pub active: Rc<Cell<bool>>,
    }

    thread_local! {
        pub(crate) static PROBE: RefCell<Option<TaskProbe>> = const { RefCell::new(None) };
    }
}

/// Live task and scope hierarchy inspector bound to the application task supervisor.
#[component]
pub fn TaskManagerView() -> impl IntoView {
    crate::ui::styles::install_ui_stylesheets();
    crate::ui::list::install_list_stylesheets();
    install_stylesheet(SHEET, TASK_MANAGER_CSS);

    let inspector = Gds::try_current().and_then(|gds| gds.tasks().inspector());
    let initial = inspector
        .as_ref()
        .map(crate::service::task_manager::Inspector::snapshot)
        .unwrap_or_default();

    let list_ref = NodeRef::new();
    let snapshot = RwSignal::new_local(initial);
    let collapsed = RwSignal::new_local(HashSet::<u64>::new());
    let selected = RwSignal::new_local(None::<u64>);

    let rows: Memo<Vec<Row>> =
        Memo::new(move |_| snapshot.with(|snap| collapsed.with(|hidden| build_rows(snap, hidden))));
    let row_count: Signal<usize, LocalStorage> = Signal::derive_local(move || rows.with(Vec::len));
    let has_rows: Memo<bool> = Memo::new(move |_| row_count.get() > 0);
    let tasks_empty: Signal<bool, LocalStorage> =
        Signal::derive_local(move || snapshot.with(|snap| snap.tasks.is_empty()));

    let refresh_handle: Option<IntervalHandle> = inspector.as_ref().map(|insp| {
        let inspector = insp.clone();
        set_interval(REFRESH, move || {
            let next = inspector.snapshot();
            let has_stale_collapsed = collapsed.with_untracked(|hidden| {
                hidden
                    .iter()
                    .any(|id| !next.scopes.iter().any(|scope| scope.id == *id))
            });
            if has_stale_collapsed {
                collapsed.update(|hidden| {
                    hidden.retain(|id| next.scopes.iter().any(|scope| scope.id == *id));
                });
            }
            if let Some(current_selected) = selected.get_untracked()
                && !next.tasks.iter().any(|task| task.id == current_selected)
                && !next.scopes.iter().any(|scope| scope.id == current_selected)
            {
                selected.set(None);
            }
            snapshot.set(next);
        })
    });
    let handle_store = StoredValue::new_local(refresh_handle);
    #[cfg(test)]
    let probe_active = std::rc::Rc::new(std::cell::Cell::new(true));
    #[cfg(test)]
    {
        let active_flag = std::rc::Rc::clone(&probe_active);
        test_probe::PROBE.with(|slot| {
            *slot.borrow_mut() = Some(test_probe::TaskProbe {
                list_ref,
                snapshot,
                collapsed,
                selected,
                row_count,
                tasks_empty,
                active: active_flag,
            });
        });
    }
    on_cleanup_local(move || {
        handle_store.update_value(|slot| {
            *slot = None;
        });
        #[cfg(test)]
        probe_active.set(false);
    });

    let list_view = move || {
        if !has_rows.get() {
            return Either::Left(());
        }

        Either::Right(
            view! {
                VirtualList(
                    node_ref = list_ref,
                    count = row_count,
                    row_size = ROW_HEIGHT,
                    overscan = 4,
                    label = "Tasks",
                    class = "gds-tasks-list",
                    row = move |index| {
                        let row_entry =
                            Memo::new(move |_| rows.with(|items| items.get(index).copied()));
                        let row_kind = Memo::new(move |_| match row_entry.get() {
                            Some(Row::Scope { .. }) => RowKind::Scope,
                            Some(Row::Task { .. }) => RowKind::Task,
                            None => RowKind::Empty,
                        });
                        move || match row_kind.get() {
                            RowKind::Empty => Either::Left(()),
                            RowKind::Scope => Either::Right(Either::Left(
                                render_scope_row(row_entry, snapshot, collapsed, selected)
                                    .into_view(),
                            )),
                            RowKind::Task => Either::Right(Either::Right(
                                render_task_row(row_entry, snapshot, selected).into_view(),
                            )),
                        }
                    },
                )
            }
            .into_view(),
        )
    };

    let empty_view = move || {
        tasks_empty.get().then(|| {
            view! {
                box(class = "gds-tasks-empty", attr:data-testid = "logs-tasks-empty") {
                    text {{move || i18n::text("logs-tasks-empty")}}
                }
            }
        })
    };

    let detail_view = move || {
        let sel = selected.get()?;
        let detail_text = snapshot.with(|snap| {
            if let Some(task) = snap.tasks.iter().find(|task| task.id == sel) {
                return Some(wrap_tokens(&format!(
                    "{} · #{}\n{}",
                    task_name(task),
                    task.id,
                    task.source
                )));
            }
            let scope = snap.scopes.iter().find(|scope| scope.id == sel)?;
            let mut lines = vec![format!("{} · #{}", scope.name, scope.id)];
            if let Some(parent) = snap
                .scopes
                .iter()
                .find(|parent| Some(parent.id) == scope.parent)
            {
                lines.push(format!(
                    "{} · {} #{}",
                    i18n::text("logs-tasks-parent"),
                    parent.name,
                    parent.id
                ));
            }
            let children = snap
                .scopes
                .iter()
                .filter(|child| child.parent == Some(sel))
                .count();
            let tasks = snap.tasks.iter().filter(|task| task.scope == sel).count();
            lines.push(i18n::count("logs-tasks-child-count", children));
            lines.push(i18n::count("logs-tasks-direct-count", tasks));
            if let Some(source) = scope.source {
                lines.push(wrap_tokens(&source.to_string()));
            }
            Some(lines.join("\n"))
        })?;
        Some(view! {
            box(class = "gds-tasks-detail", attr:data-testid = "tasks-detail") {
                text {{detail_text}}
            }
        })
    };

    view! {
        box(class = "gds-tasks-root", attr:data-testid = "tasks-panel") {
            box(class = "gds-tasks-header") {
                text(class = "gds-tasks-col-name") {{move || i18n::text("logs-tasks-name")}}
                text(class = "gds-tasks-col-exec") {{move || i18n::text("logs-tasks-execution")}}
                text(class = "gds-tasks-col-age") {{move || i18n::text("logs-tasks-age")}}
            }
            box(class = "gds-tasks-body") {
                {list_view}
                {empty_view}
            }
            {detail_view}
        }
    }
}
