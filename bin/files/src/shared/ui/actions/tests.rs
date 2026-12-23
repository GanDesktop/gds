use zgui::vocab::{Key, KeyCode, KeyEvent, Modifiers, NamedKey, PhysicalKey};

use super::{Command, ordinal_shortcut};

#[test]
fn notification_shortcuts_dispatch_without_conflicting_with_clear_recent() {
    assert_eq!(
        Command::FocusNotifications.shortcut(),
        gds::ui::Shortcut::new(Key::character("n"), Modifiers::ALT)
    );
    assert_eq!(
        Command::CloseNotification.shortcut(),
        gds::ui::Shortcut::new(Key::character("x"), Modifiers::ALT)
    );
    assert_eq!(
        Command::CloseAllNotifications.shortcut(),
        gds::ui::Shortcut::new(Key::character("x"), Modifiers::ALT | Modifiers::SHIFT)
    );

    assert_eq!(
        Command::from_key_event(&KeyEvent::character("x"), Modifiers::ALT),
        Some(Command::CloseNotification)
    );
    assert_eq!(
        Command::from_key_event(&KeyEvent::character("X"), Modifiers::ALT | Modifiers::SHIFT),
        Some(Command::CloseAllNotifications)
    );
    assert_eq!(
        Command::from_key_event(&KeyEvent::character("c"), Modifiers::ALT),
        Some(Command::ClearRecent)
    );
    assert_eq!(
        Command::from_key_event(&KeyEvent::character("C"), Modifiers::ALT | Modifiers::SHIFT),
        None
    );
    assert_eq!(
        Command::from_key_event(
            &KeyEvent::character(" "),
            Modifiers::ALT | Modifiers::CAPS_LOCK
        ),
        Some(Command::FocusContent)
    );
}

#[test]
fn ordinal_tab_shortcuts_cover_one_through_nine_only() {
    assert_eq!(
        ordinal_shortcut(0),
        Some(gds::ui::Shortcut::new(
            Key::character("1"),
            Modifiers::CONTROL
        ))
    );
    assert_eq!(
        ordinal_shortcut(8),
        Some(gds::ui::Shortcut::new(
            Key::character("9"),
            Modifiers::CONTROL
        ))
    );
    assert_eq!(ordinal_shortcut(9), None);
    assert_eq!(Command::Help.shortcut().key, Key::Named(NamedKey::F1));
}

#[test]
fn recursive_search_shortcut_is_distinct_from_filter() {
    assert_eq!(
        Command::from_key_event(&KeyEvent::character("f"), Modifiers::CONTROL),
        Some(Command::Filter)
    );
    assert_eq!(
        Command::from_key_event(
            &KeyEvent::character("F"),
            Modifiers::CONTROL | Modifiers::SHIFT
        ),
        Some(Command::RecursiveSearch)
    );
}

#[test]
fn command_matching_rejects_repeated_key_events() {
    let mut repeated_filter = KeyEvent::character("f");
    assert!(Command::Filter.matches(&repeated_filter, Modifiers::CONTROL));
    repeated_filter.repeat = true;
    assert!(!Command::Filter.matches(&repeated_filter, Modifiers::CONTROL));
    assert_eq!(
        Command::from_key_event(&repeated_filter, Modifiers::CONTROL),
        None
    );

    let mut repeated_refresh = KeyEvent::named(NamedKey::F5, PhysicalKey::Code(KeyCode::F5));
    assert!(Command::Refresh.matches(&repeated_refresh, Modifiers::NONE));
    repeated_refresh.repeat = true;
    assert!(!Command::Refresh.matches(&repeated_refresh, Modifiers::NONE));
    assert_eq!(
        Command::from_key_event(&repeated_refresh, Modifiers::NONE),
        None
    );
}
