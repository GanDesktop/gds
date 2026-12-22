use zgui::vocab::{Key, NamedKey};

use crate::ui::IconName;

use super::{CommandPaletteItem, next_palette_index};

#[test]
fn palette_index_navigation_wraps_and_handles_empty() {
    assert_eq!(
        next_palette_index(0, 0, &Key::Named(NamedKey::ArrowDown)),
        None
    );
    assert_eq!(
        next_palette_index(0, 3, &Key::Named(NamedKey::ArrowDown)),
        Some(1)
    );
    assert_eq!(
        next_palette_index(2, 3, &Key::Named(NamedKey::ArrowDown)),
        Some(0)
    );
    assert_eq!(
        next_palette_index(0, 3, &Key::Named(NamedKey::ArrowUp)),
        Some(2)
    );
    assert_eq!(
        next_palette_index(1, 3, &Key::Named(NamedKey::Home)),
        Some(0)
    );
    assert_eq!(
        next_palette_index(0, 3, &Key::Named(NamedKey::End)),
        Some(2)
    );
}

#[test]
fn palette_item_builder_sets_optional_slots() {
    let item = CommandPaletteItem::new("sync", "Sync all")
        .subtitle("CalDAV accounts")
        .category("Action")
        .icon(IconName::RefreshCw)
        .shortcut(["Ctrl", "R"]);
    assert_eq!(item.id, "sync");
    assert_eq!(item.subtitle.as_deref(), Some("CalDAV accounts"));
    assert_eq!(item.category.as_deref(), Some("Action"));
    assert_eq!(item.icon, Some(IconName::RefreshCw));
    assert_eq!(item.shortcut, vec!["Ctrl", "R"]);
}
