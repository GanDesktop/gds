use std::collections::HashSet;

use gds::ui::Shortcut;
use strum::IntoEnumIterator as _;
use zgui::vocab::NamedKey;

use super::{
    Command, navigation_command_for_arrow, tool_for_key, tool_shortcut, tool_shortcut_key,
};
use crate::features::edit_canvas::ToolMode;

#[test]
fn tool_shortcuts_are_unique_parseable_and_round_trip() {
    let modes: Vec<ToolMode> = ToolMode::iter().collect();
    let lower_keys: Vec<String> = modes
        .iter()
        .map(|&mode| tool_shortcut_key(mode).to_ascii_lowercase())
        .collect();
    let unique: HashSet<&str> = lower_keys.iter().map(String::as_str).collect();
    let round_trip: Vec<Option<ToolMode>> = lower_keys.iter().map(|k| tool_for_key(k)).collect();
    let expected: Vec<Option<ToolMode>> = modes.iter().copied().map(Some).collect();

    assert_eq!(modes.len(), 15);
    assert_eq!(unique.len(), modes.len());
    assert!(modes.iter().all(|&mode| tool_shortcut(mode).is_some()));
    assert_eq!(round_trip, expected);
    assert!(
        !unique.contains("f"),
        "Fit ('F') must not collide with tools"
    );
    assert!(!unique.contains("i"), "bare 'I' must remain unbound");
}

#[test]
fn panel_and_transform_shortcuts_match_suite_bindings() {
    assert_eq!(Command::Filmstrip.shortcut(), Shortcut::parse("Ctrl+B"));
    assert_eq!(Command::Inspector.shortcut(), Shortcut::parse("Ctrl+P"));
    assert_eq!(Command::Cw.shortcut(), Shortcut::parse("Ctrl+R"));
    assert_eq!(Command::Ccw.shortcut(), Shortcut::parse("Ctrl+Shift+R"));
    assert_eq!(Command::FlipH.shortcut(), Shortcut::parse("Ctrl+M"));
    assert_eq!(Command::FlipV.shortcut(), Shortcut::parse("Ctrl+Shift+M"));
    assert_eq!(Command::Prev.shortcut(), Shortcut::parse("Up"));
    assert_eq!(Command::Next.shortcut(), Shortcut::parse("Down"));
    assert_eq!(Command::TogglePlay.shortcut(), Shortcut::parse("Space"));
    assert_eq!(Command::PrevFrame.shortcut(), Shortcut::parse(","));
    assert_eq!(Command::NextFrame.shortcut(), Shortcut::parse("."));
    assert_eq!(Command::Help.shortcut(), Shortcut::parse("F1"));
    assert_eq!(Command::Fullscreen.shortcut(), Shortcut::parse("F11"));
    assert_eq!(Command::EditMetadata.shortcut(), Shortcut::parse("Ctrl+I"));
}

#[test]
fn vertical_and_horizontal_arrows_step_gallery_files() {
    assert_eq!(
        navigation_command_for_arrow(NamedKey::ArrowUp),
        Some(Command::Prev)
    );
    assert_eq!(
        navigation_command_for_arrow(NamedKey::ArrowLeft),
        Some(Command::Prev)
    );
    assert_eq!(
        navigation_command_for_arrow(NamedKey::ArrowDown),
        Some(Command::Next)
    );
    assert_eq!(
        navigation_command_for_arrow(NamedKey::ArrowRight),
        Some(Command::Next)
    );
    assert_eq!(navigation_command_for_arrow(NamedKey::Enter), None);
}
