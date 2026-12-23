use zgui::vocab::ImeEvent;

use super::ImeComposition;

#[test]
fn ime_composition_tracks_preedit_commit_disabled_and_reset() {
    let ime = ImeComposition::new();
    let flag = ime.flag();
    assert!(!ime.is_active());
    assert!(!flag.get());

    // Wayland emits `Enabled` on focus before any preedit begins; it must not lock shortcuts.
    ime.update(&ImeEvent::Enabled);
    assert!(!ime.is_active());

    // Non-empty preedit activates composition and shares state with `flag()`.
    ime.update(&ImeEvent::Preedit {
        text: "ni".into(),
        cursor: Some(0..2),
    });
    assert!(ime.is_active());
    assert!(flag.get());

    // Clearing preedit text deactivates composition.
    ime.update(&ImeEvent::Preedit {
        text: "".into(),
        cursor: None,
    });
    assert!(!ime.is_active());

    // Commit and Disabled both clear an active composition.
    ime.update(&ImeEvent::Preedit {
        text: "你好".into(),
        cursor: None,
    });
    assert!(ime.is_active());
    ime.update(&ImeEvent::Commit("你好".into()));
    assert!(!ime.is_active());

    ime.update(&ImeEvent::Preedit {
        text: "abc".into(),
        cursor: None,
    });
    assert!(ime.is_active());
    ime.update(&ImeEvent::Disabled);
    assert!(!ime.is_active());

    // Explicit reset (focus_out / dialog open / close) clears active composition.
    ime.update(&ImeEvent::Preedit {
        text: "wip".into(),
        cursor: None,
    });
    assert!(ime.is_active());
    ime.reset();
    assert!(!ime.is_active());
    assert!(!flag.get());
}
