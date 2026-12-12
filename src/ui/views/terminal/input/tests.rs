use super::*;
use zgui::vocab::{KeyCode, PhysicalKey};

fn key_event(key: Key, unmodified: Key) -> KeyEvent {
    let mut event = KeyEvent::character("");
    event.key = key;
    event.key_without_modifiers = unmodified;
    event.physical = PhysicalKey::Code(KeyCode::KeyA);
    event
}

fn encode(key: Key, modifiers: Modifiers) -> Option<Vec<u8>> {
    let event = key_event(key.clone(), key);
    key_bytes(&event, modifiers, TermMode::empty(), true)
}

#[test]
fn encodes_named_keys_and_modifiers() {
    assert_eq!(
        encode(Key::Named(NamedKey::Enter), Modifiers::NONE),
        Some(b"\r".to_vec())
    );
    assert_eq!(
        encode(Key::Named(NamedKey::Tab), Modifiers::NONE),
        Some(b"\t".to_vec())
    );
    assert_eq!(
        encode(Key::Named(NamedKey::Tab), Modifiers::SHIFT),
        Some(b"\x1b[Z".to_vec())
    );
    assert_eq!(
        encode(Key::Character("c".into()), Modifiers::CONTROL),
        Some(vec![0x03])
    );
    assert_eq!(
        encode(Key::Character(" ".into()), Modifiers::CONTROL),
        Some(vec![0x00])
    );
    assert_eq!(
        encode(Key::Character("x".into()), Modifiers::ALT),
        Some(b"\x1bx".to_vec())
    );
    assert_eq!(
        encode(Key::Character("a".into()), Modifiers::NONE),
        Some(b"a".to_vec())
    );
    assert_eq!(
        encode(Key::Character("A".into()), Modifiers::SHIFT),
        Some(b"A".to_vec())
    );
    assert_eq!(
        encode(Key::Named(NamedKey::Space), Modifiers::NONE),
        Some(b" ".to_vec())
    );
}

#[test]
fn respects_app_cursor_and_control_fallback() {
    let up = key_event(Key::Named(NamedKey::ArrowUp), Key::Named(NamedKey::ArrowUp));
    assert_eq!(
        key_bytes(&up, Modifiers::NONE, TermMode::empty(), true),
        Some(b"\x1b[A".to_vec())
    );
    assert_eq!(
        key_bytes(&up, Modifiers::NONE, TermMode::APP_CURSOR, true),
        Some(b"\x1bOA".to_vec())
    );

    let ctrl_c_raw = key_event(Key::Character("\x03".into()), Key::Character("c".into()));
    assert_eq!(
        key_bytes(&ctrl_c_raw, Modifiers::CONTROL, TermMode::empty(), true),
        Some(vec![0x03])
    );
}

#[test]
fn encodes_mouse_reports_in_sgr_mode() {
    let mode = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
    assert_eq!(
        mouse_bytes(0, 4, 2, false, Modifiers::NONE, mode),
        Some(b"\x1b[<0;5;3M".to_vec())
    );
    assert_eq!(
        mouse_bytes(0, 4, 2, true, Modifiers::NONE, mode),
        Some(b"\x1b[<0;5;3m".to_vec())
    );
}
