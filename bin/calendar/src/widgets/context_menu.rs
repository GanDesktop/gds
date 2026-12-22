//! Canonical GDS `PointMenu` context menus for calendar events and empty date/hour cells.

use gds::{
    i18n::text_untracked as text,
    ui::{
        IconName, Shortcut,
        menu::{MenuEntry, MenuIcon, MenuModel, PointMenuProps, render_entries},
    },
};
use zgui::{
    component,
    geom::{Css, CssPx, Point},
    prelude::*,
    reactive::UnsyncCallback,
    view,
};
use zgui_ui_primitives::Binding;

use crate::{
    entities::{ItipMethod, PartStat},
    features::workspace_state::{CalendarController, ContextMenuTarget},
};

#[component]
pub fn CalendarContextMenu(controller: CalendarController) -> impl IntoView {
    let position = Binding::controlled(
        Signal::derive_local(move || {
            controller
                .context_menu
                .get()
                .map(|state| Point::new(CssPx(state.position.0), CssPx(state.position.1)))
        }),
        move |next: Option<Point<CssPx, Css>>| {
            if next.is_none() {
                controller.context_menu.set(None);
            }
        },
    );

    view! {
        PointMenu(
            position = position,
            generation = controller.context_menu_gen,
        ) {
            {build_entries(controller)}
        }
    }
}

fn build_entries(controller: CalendarController) -> Vec<AnyView> {
    let Some(state) = controller.context_menu.get_untracked() else {
        return Vec::new();
    };
    let mut model = MenuModel::new();
    let close = move || controller.context_menu.set(None);

    match state.target {
        ContextMenuTarget::Event(occ) => {
            let read_only = controller
                .collection_for_untracked(&occ.event.calendar_id)
                .is_some_and(|c| c.read_only);
            let pos = state.position;

            // Quick Peek (Space)
            let peek_occ = occ.clone();
            model.item(
                text("cal-ctx-quick-peek"),
                Some(IconName::Eye),
                Shortcut::parse("Space"),
                false,
                false,
                UnsyncCallback::new(move |()| {
                    close();
                    controller.select_occurrence(&peek_occ, false);
                    controller.open_quick_peek_at(Some(pos));
                }),
            );

            // Edit (F2)
            let edit_occ = occ.clone();
            model.item(
                text("cal-edit"),
                Some(IconName::Pencil),
                Shortcut::parse("F2"),
                read_only,
                false,
                UnsyncCallback::new(move |()| {
                    close();
                    controller.select_occurrence(&edit_occ, false);
                    controller.open_edit_selected();
                }),
            );

            // Join Meeting (when conference URL is present)
            if let Some(url) = occ.event.conference_url.clone() {
                model.item(
                    text("cal-join"),
                    Some(IconName::Video),
                    None,
                    false,
                    false,
                    UnsyncCallback::new(move |()| {
                        close();
                        controller.join_conference(&url);
                    }),
                );
            }

            // RSVP Submenu (when invitation / attendee)
            let user_email = controller.prefs.snapshot().user_email;
            let is_invite = occ.event.itip_method == Some(ItipMethod::Request)
                || occ.event.attendee(&user_email).is_some();
            if is_invite {
                let rsvp_item = |label_key: &'static str, icon: IconName, stat: PartStat| {
                    let target_occ = occ.clone();
                    MenuEntry::Item {
                        label: text(label_key),
                        icon: Some(MenuIcon::Builtin(icon)),
                        tooltip: None,
                        shortcut: None,
                        disabled: false,
                        destructive: stat == PartStat::Declined,
                        on_select: UnsyncCallback::new(move |()| {
                            close();
                            controller.select_occurrence(&target_occ, false);
                            controller.respond_selected(stat);
                        }),
                    }
                };
                model.push(MenuEntry::Submenu {
                    label: text("cal-ctx-rsvp"),
                    icon: Some(MenuIcon::Builtin(IconName::Bell)),
                    entries: vec![
                        rsvp_item("cal-accept", IconName::Check, PartStat::Accepted),
                        rsvp_item("cal-tentative", IconName::Clock, PartStat::Tentative),
                        rsvp_item("cal-decline", IconName::X, PartStat::Declined),
                    ],
                });
            }

            // Move to Calendar Submenu (writable collections other than current)
            if !read_only {
                let move_targets: Vec<MenuEntry> = controller
                    .collections()
                    .into_iter()
                    .filter(|c| !c.read_only && c.id != occ.event.calendar_id)
                    .map(|col| {
                        let uid = occ.event.uid.clone();
                        let target_id = col.id.clone();
                        MenuEntry::Item {
                            label: col.display_name,
                            icon: Some(MenuIcon::Builtin(IconName::Calendar)),
                            tooltip: None,
                            shortcut: None,
                            disabled: false,
                            destructive: false,
                            on_select: UnsyncCallback::new(move |()| {
                                close();
                                controller.move_event_to_calendar(&uid, target_id.clone());
                            }),
                        }
                    })
                    .collect();
                if !move_targets.is_empty() {
                    model.push(MenuEntry::Submenu {
                        label: text("cal-ctx-move-to"),
                        icon: Some(MenuIcon::Builtin(IconName::FolderInput)),
                        entries: move_targets,
                    });
                }
            }

            model.separator();

            // Duplicate (Ctrl+D)
            let dup_occ = occ.clone();
            model.item(
                text("cal-duplicate"),
                Some(IconName::Copy),
                Shortcut::parse("Ctrl+D"),
                false,
                false,
                UnsyncCallback::new(move |()| {
                    close();
                    controller.select_occurrence(&dup_occ, false);
                    controller.duplicate_selected();
                }),
            );

            // Copy .ics (Ctrl+C)
            let copy_occ = occ.clone();
            model.item(
                text("cal-ctx-copy-ics"),
                Some(IconName::ClipboardCopy),
                Shortcut::parse("Ctrl+C"),
                false,
                false,
                UnsyncCallback::new(move |()| {
                    close();
                    controller.select_occurrence(&copy_occ, false);
                    controller.copy_selected();
                }),
            );

            // Export .ics
            let exp_occ = occ.clone();
            model.item(
                text("cal-export-ics"),
                Some(IconName::Download),
                Shortcut::parse("Ctrl+Shift+E"),
                false,
                false,
                UnsyncCallback::new(move |()| {
                    close();
                    controller.select_occurrence(&exp_occ, false);
                    controller.export_selected_ics();
                }),
            );

            model.separator();

            // Delete (destructive)
            let del_occ = occ.clone();
            model.item(
                text("cal-delete"),
                Some(IconName::Trash),
                Shortcut::parse("Delete"),
                read_only,
                true,
                UnsyncCallback::new(move |()| {
                    close();
                    controller.select_occurrence(&del_occ, false);
                    controller.request_delete_selected();
                }),
            );
        }
        ContextMenuTarget::Cell { date, hour } => {
            model.item(
                text("cal-ctx-new-here"),
                Some(IconName::Plus),
                Shortcut::parse("Ctrl+N"),
                false,
                false,
                UnsyncCallback::new(move |()| {
                    close();
                    controller.open_create_at(date, hour.unwrap_or(10));
                }),
            );
            model.item(
                text("cal-quick-add"),
                Some(IconName::Sparkles),
                Shortcut::parse("Ctrl+K"),
                false,
                false,
                UnsyncCallback::new(move |()| {
                    close();
                    controller.select_date(date);
                    controller.quick_add_open.set(true);
                }),
            );
            model.item(
                text("cal-ctx-paste-event"),
                Some(IconName::ClipboardPaste),
                Shortcut::parse("Ctrl+V"),
                false,
                false,
                UnsyncCallback::new(move |()| {
                    close();
                    controller.select_date(date);
                    controller.paste_copied();
                }),
            );
            model.separator();
            model.item(
                text("cal-ctx-open-day"),
                Some(IconName::Calendar),
                Shortcut::parse("Ctrl+3"),
                false,
                false,
                UnsyncCallback::new(move |()| {
                    close();
                    controller.drill_to_day(date);
                }),
            );
        }
    }

    render_entries(model.entries)
}
