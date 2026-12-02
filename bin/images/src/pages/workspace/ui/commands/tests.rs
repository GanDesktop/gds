use std::collections::HashSet;

use gds::ui::Shortcut;
use strum::IntoEnumIterator as _;

use super::{Command, tool_for_key, tool_shortcut, tool_shortcut_key};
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

    assert_eq!(modes.len(), 12);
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
}
