use zgui::vocab::{Key, Modifiers, NamedKey};

use super::{HeldModifier, KeyChord, Shortcut, ShortcutBadge};

#[test]
fn shortcut_parses_modifiers_named_keys_and_matches_space() {
    let copy = Shortcut::parse("Ctrl+Shift+C").expect("Ctrl+Shift+C");
    assert!(copy.matches(&Key::character("c"), Modifiers::CONTROL | Modifiers::SHIFT));
    assert!(!copy.matches(&Key::character("c"), Modifiers::CONTROL));
    assert_eq!(copy.display_tokens(), vec!["Ctrl", "Shift", "C"]);

    let dash = Shortcut::parse("alt-shift-x").expect("alt-shift-x");
    assert!(dash.matches(&Key::character("X"), Modifiers::ALT | Modifiers::SHIFT));
    assert_eq!(dash.display_tokens(), vec!["Alt", "Shift", "X"]);

    let space = Shortcut::parse("Space").expect("Space");
    assert!(space.matches(&Key::Named(NamedKey::Space), Modifiers::NONE));
    assert!(space.matches(&Key::character(" "), Modifiers::NONE));
}

#[test]
fn held_modifier_retains_shift_and_rejects_mixed_or_meta() {
    assert_eq!(
        HeldModifier::from_modifiers(Modifiers::CONTROL),
        Some(HeldModifier::Ctrl)
    );
    assert_eq!(
        HeldModifier::from_modifiers(Modifiers::ALT),
        Some(HeldModifier::Alt)
    );
    assert_eq!(
        HeldModifier::from_modifiers(Modifiers::CONTROL | Modifiers::SHIFT),
        Some(HeldModifier::Ctrl)
    );
    assert_eq!(
        HeldModifier::from_modifiers(Modifiers::ALT | Modifiers::SHIFT),
        Some(HeldModifier::Alt)
    );
    assert_eq!(
        HeldModifier::from_modifiers(Modifiers::CONTROL | Modifiers::ALT),
        None
    );
    assert_eq!(HeldModifier::from_modifiers(Modifiers::META), None);
    assert_eq!(HeldModifier::from_modifiers(Modifiers::SHIFT), None);
    assert_eq!(HeldModifier::from_modifiers(Modifiers::NONE), None);

    let chord = KeyChord::parse("Alt+N Esc").expect("two-stroke chord");
    assert_eq!(chord.strokes.len(), 2);
    assert_eq!(chord.label(), "Alt+N Esc");
    assert_eq!(chord.hint("Focus"), "Focus · Alt+N Esc");
}

#[test]
fn compact_labels_strip_held_modifier_and_gesture_badges_keep_tokens() {
    let ctrl_r = Shortcut::parse("Ctrl+R").expect("Ctrl+R");
    let ctrl_shift_tab = Shortcut::parse("Ctrl+Shift+Tab").expect("Ctrl+Shift+Tab");
    let alt_a = Shortcut::parse("Alt+A").expect("Alt+A");
    let alt_shift_x = Shortcut::parse("Alt+Shift+X").expect("Alt+Shift+X");
    let f2 = Shortcut::parse("F2").expect("F2");

    assert_eq!(
        ShortcutBadge::path_label(&ctrl_r, HeldModifier::Ctrl).as_deref(),
        Some("R")
    );
    assert_eq!(ShortcutBadge::path_label(&ctrl_r, HeldModifier::Alt), None);
    assert_eq!(
        ShortcutBadge::path_label(&ctrl_shift_tab, HeldModifier::Ctrl).as_deref(),
        Some("Shift+Tab")
    );
    assert_eq!(
        ShortcutBadge::path_label(&alt_a, HeldModifier::Alt).as_deref(),
        Some("A")
    );
    assert_eq!(
        ShortcutBadge::path_label(&alt_shift_x, HeldModifier::Alt).as_deref(),
        Some("Shift+X")
    );
    assert_eq!(ShortcutBadge::path_label(&f2, HeldModifier::Ctrl), None);

    let single_gesture = ShortcutBadge::gesture("Middle-click");
    assert_eq!(single_gesture.labels(), ["Middle-click"]);

    let chord_gesture = ShortcutBadge::gesture(["Ctrl", "Click"]);
    assert_eq!(chord_gesture.labels(), ["Ctrl", "Click"]);
}
