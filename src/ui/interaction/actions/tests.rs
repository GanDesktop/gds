use zgui::vocab::{KeyEvent, Modifiers, NamedKey, PhysicalKey};

use super::{ActionDispatcher, Command};
use crate::ui::shortcut::Shortcut;

#[test]
fn core_command_labels_and_notification_shortcuts_match_spec() {
    assert_eq!(Command::Cancel.label_id(), "close");
    assert_eq!(
        Command::FocusNotifications.label_id(),
        "focus-notifications"
    );
    assert_eq!(Command::CloseNotification.label_id(), "notification-close");
    assert_eq!(
        Command::CloseAllNotifications.label_id(),
        "notifications-close-all"
    );

    let dispatcher = ActionDispatcher::commands();
    assert_eq!(
        dispatcher.match_event_with_guard(&KeyEvent::character("x"), Modifiers::ALT, false),
        Some(Command::CloseNotification)
    );
    assert_eq!(
        dispatcher.match_event_with_guard(
            &KeyEvent::character("X"),
            Modifiers::ALT | Modifiers::SHIFT,
            false
        ),
        Some(Command::CloseAllNotifications)
    );
    // Alt+C belongs to Dialog Cancel and Recent Clear, never CloseNotification.
    assert_eq!(
        dispatcher.match_event_with_guard(&KeyEvent::character("c"), Modifiers::ALT, false),
        None
    );
    assert_eq!(
        dispatcher.match_event_with_guard(
            &KeyEvent::character("C"),
            Modifiers::ALT | Modifiers::SHIFT,
            false
        ),
        None
    );
}

#[test]
fn dispatcher_guards_unmodified_and_shift_bindings_when_text_entry_is_focused() {
    let dispatcher = ActionDispatcher::commands().with_binding(
        Shortcut::parse("Shift+A").expect("Shift+A"),
        Command::Cancel,
    );

    let esc = KeyEvent::named(NamedKey::Escape, PhysicalKey::Unidentified(0));
    assert_eq!(
        dispatcher.match_event_with_guard(&esc, Modifiers::NONE, false),
        Some(Command::Cancel)
    );
    assert_eq!(
        dispatcher.match_event_with_guard(&esc, Modifiers::NONE, true),
        None
    );

    let shift_a = KeyEvent::character("A");
    assert_eq!(
        dispatcher.match_event_with_guard(&shift_a, Modifiers::SHIFT, true),
        None
    );

    // Alt/Ctrl/Meta shortcuts continue firing even inside text inputs.
    let alt_n = KeyEvent::character("n");
    assert_eq!(
        dispatcher.match_event_with_guard(&alt_n, Modifiers::ALT, true),
        Some(Command::FocusNotifications)
    );
}
