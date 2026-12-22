//! Unified 280px Right Side Pane hosting Event Details and Tasks (`VTODO`) behind one header.

use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName, TabsListProps, TabsProps, TabsSize, TabsTriggerProps,
        TabsVariant, button::ButtonSize,
    },
};
use zgui::{component, include_css, prelude::*, view, view::install_stylesheet, vocab::Role};
use zgui_ui_primitives::Binding;

use super::{inspector::EventInspectorBodyProps, tasks_dock::TasksDockBodyProps};
use crate::features::workspace_state::{CalendarController, RightPaneTab};

pub const WIDTH: f32 = 280.0;

const SHEET: &str = "gds-calendar-right-pane";
const CSS: &str = include_css!("right_pane.css");

#[component]
pub fn RightSidePane(controller: CalendarController, overlay: bool) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let tab_bind = Binding::controlled(
        Signal::derive_local(move || match controller.right_pane_tab.get() {
            RightPaneTab::Details => "details".to_owned(),
            RightPaneTab::Tasks => "tasks".to_owned(),
        }),
        move |val: String| {
            let tab = if val == "tasks" {
                RightPaneTab::Tasks
            } else {
                RightPaneTab::Details
            };
            controller.set_right_pane_tab(tab);
        },
    );
    let tasks_badge = Signal::derive_local(move || {
        let count = controller.open_todo_count();
        (count > 0).then(|| count.to_string())
    });

    view! {
        column(
            class = "cal-rpane",
            class:cal-rpane-overlay = overlay,
            style:width = if overlay { "100%".to_owned() } else { format!("{WIDTH:.0}px") },
            a11y:role = Role::Complementary,
            a11y:label = text("cal-inspector"),
        ) {
            row(class = "cal-rpane-head") {
                Tabs(
                    value = tab_bind,
                    label = text("cal-inspector"),
                    class = "cal-rpane-head__tabs",
                ) {
                    TabsList(variant = TabsVariant::Segmented, size = TabsSize::Sm) {
                        TabsTrigger(value = "details") { {move || text("cal-rpane-details")} }
                        TabsTrigger(value = "tasks", badge = tasks_badge) {
                            {move || text("cal-rpane-tasks")}
                        }
                    }
                }
                row(class = "cal-rpane-head__actions") {
                    IconButton(
                        icon = IconName::X,
                        size = ButtonSize::IconXs,
                        label = text("cal-close"),
                        on:click = move |_| controller.close_right_pane(),
                    )
                }
            }

            {move || match controller.right_pane_tab.get() {
                RightPaneTab::Details => AnyView::new(view! {
                    EventInspectorBody(controller = controller)
                }),
                RightPaneTab::Tasks => AnyView::new(view! {
                    TasksDockBody(controller = controller)
                }),
            }}
        }
    }
}
