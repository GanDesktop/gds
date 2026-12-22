//! Window-level keyboard shortcuts respecting IME composition, modals, and text entry focus.

use gds::ui::keytips::has_active_modal_scope;
use zgui::{
    prelude::*,
    view::focus_is_text_entry,
    vocab::{Key, Modifiers, NamedKey},
};

use crate::features::workspace_state::{CalendarController, CalendarView, Subpage};

pub fn handle_key_down(
    controller: CalendarController,
    event: &mut EventCx<'_, events::KeyDown>,
    toggle_sidebar: impl Fn(),
    toggle_inspector: impl Fn(),
    composing: bool,
) {
    if composing || has_active_modal_scope() {
        return;
    }

    let mods = event.modifiers;
    let ctrl = mods.control();
    let alt = mods.alt();
    let shift = mods.shift();
    let plain = !ctrl && !alt && !mods.meta();
    let text_focused = focus_is_text_entry();

    if event.key == Key::Named(NamedKey::Escape) {
        if controller.context_menu.get_untracked().is_some() {
            controller.context_menu.set(None);
            event.prevent_default();
            return;
        }
        if controller.quick_peek.get_untracked().is_some() {
            controller.quick_peek.set(None);
            event.prevent_default();
            return;
        }
        if controller.subpage.get_untracked().is_some() {
            controller.subpage.set(None);
            event.prevent_default();
            return;
        }
        if controller.quick_add_open.get_untracked() {
            controller.quick_add_open.set(false);
            event.prevent_default();
            return;
        }
        if controller.search_open.get_untracked() {
            controller.search_query.set(String::new());
            controller.search_open.set(false);
            event.prevent_default();
            return;
        }
    }

    if event.key == Key::Named(NamedKey::F1) && plain {
        controller.subpage.update(|s| {
            *s = if *s == Some(Subpage::Shortcuts) {
                None
            } else {
                Some(Subpage::Shortcuts)
            };
        });
        event.prevent_default();
        return;
    }

    if event.key == Key::Named(NamedKey::F2) && plain && !text_focused {
        controller.open_edit_selected();
        event.prevent_default();
        return;
    }

    if event.key == Key::Named(NamedKey::Delete) && plain && !text_focused {
        controller.request_delete_selected();
        event.prevent_default();
        return;
    }

    if alt && !ctrl {
        match event.key {
            Key::Named(NamedKey::ArrowLeft) => {
                controller.navigate(false);
                event.prevent_default();
                return;
            }
            Key::Named(NamedKey::ArrowRight) => {
                controller.navigate(true);
                event.prevent_default();
                return;
            }
            _ => {}
        }
    }

    if ctrl
        && !alt
        && let Key::Character(ch) = &event.key
    {
        match ch.to_ascii_lowercase().as_str() {
            "b" => {
                toggle_sidebar();
                event.prevent_default();
                return;
            }
            "p" => {
                toggle_inspector();
                event.prevent_default();
                return;
            }
            "k" => {
                controller.toggle_command_palette();
                event.prevent_default();
                return;
            }
            "f" => {
                controller.subpage.set(None);
                controller.search_open.update(|v| *v = !*v);
                event.prevent_default();
                return;
            }
            "n" => {
                controller.subpage.set(None);
                controller.open_create_event();
                event.prevent_default();
                return;
            }
            "i" => {
                controller.open_import_file_picker();
                event.prevent_default();
                return;
            }
            "e" if shift => {
                controller.export_selected_ics();
                event.prevent_default();
                return;
            }
            "l" if shift && gds::ui::logs::is_enabled() => {
                gds::ui::logs::open();
                event.prevent_default();
                return;
            }
            "d" if !text_focused => {
                controller.duplicate_selected();
                event.prevent_default();
                return;
            }
            "c" if !text_focused => {
                controller.copy_selected();
                event.prevent_default();
                return;
            }
            "v" if !text_focused => {
                controller.paste_copied();
                event.prevent_default();
                return;
            }
            "," => {
                controller.subpage.update(|s| {
                    *s = if *s == Some(Subpage::Settings) {
                        None
                    } else {
                        Some(Subpage::Settings)
                    };
                });
                event.prevent_default();
                return;
            }
            "t" => {
                controller.subpage.update(|s| {
                    *s = if *s == Some(Subpage::Tasks) {
                        None
                    } else {
                        Some(Subpage::Tasks)
                    };
                });
                event.prevent_default();
                return;
            }
            "r" => {
                controller.start_caldav_sync();
                event.prevent_default();
                return;
            }
            "1" => {
                controller.set_view(CalendarView::Month);
                event.prevent_default();
                return;
            }
            "2" => {
                controller.set_view(CalendarView::Week);
                event.prevent_default();
                return;
            }
            "3" => {
                controller.set_view(CalendarView::Day);
                event.prevent_default();
                return;
            }
            "4" => {
                controller.set_view(CalendarView::Agenda);
                event.prevent_default();
                return;
            }
            "5" => {
                controller.set_view(CalendarView::Year);
                event.prevent_default();
                return;
            }
            "=" | "+" => {
                if matches!(
                    controller.view.get_untracked(),
                    CalendarView::Week | CalendarView::Day
                ) {
                    controller.zoom_timeline_in();
                    event.prevent_default();
                    return;
                }
            }
            "-" => {
                if matches!(
                    controller.view.get_untracked(),
                    CalendarView::Week | CalendarView::Day
                ) {
                    controller.zoom_timeline_out();
                    event.prevent_default();
                    return;
                }
            }
            "0" => {
                if matches!(
                    controller.view.get_untracked(),
                    CalendarView::Week | CalendarView::Day
                ) {
                    controller.reset_timeline_zoom();
                    event.prevent_default();
                    return;
                }
            }
            _ => {}
        }
    }

    if plain
        && !text_focused
        && controller.subpage.get_untracked().is_none()
        && event.key == Key::Named(NamedKey::Space)
    {
        controller.toggle_quick_peek();
        event.prevent_default();
        return;
    }

    if plain
        && !text_focused
        && controller.subpage.get_untracked().is_none()
        && let Key::Character(ch) = &event.key
    {
        match ch.to_ascii_lowercase().as_str() {
            "t" => {
                controller.go_today();
                event.prevent_default();
            }
            "g" => {
                controller.open_go_to_date();
                event.prevent_default();
            }
            "j" => {
                controller.navigate(true);
                event.prevent_default();
            }
            "k" => {
                controller.navigate(false);
                event.prevent_default();
            }
            "m" => {
                controller.set_view(CalendarView::Month);
                event.prevent_default();
            }
            "w" => {
                controller.set_view(CalendarView::Week);
                event.prevent_default();
            }
            "d" => {
                controller.set_view(CalendarView::Day);
                event.prevent_default();
            }
            "a" => {
                controller.set_view(CalendarView::Agenda);
                event.prevent_default();
            }
            "y" => {
                controller.set_view(CalendarView::Year);
                event.prevent_default();
            }
            "/" => {
                controller.quick_add_open.set(true);
                event.prevent_default();
            }
            _ => {}
        }
    }
}

#[allow(dead_code)]
fn _keep_modifiers(_: Modifiers) {}
