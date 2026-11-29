use std::cell::RefCell;
use std::collections::HashMap;

use zgui::prelude::NodeRef;

use super::super::details::format_two_line_title;

thread_local! {
    static TILE_THUMB_NODES: RefCell<HashMap<String, NodeRef>> = RefCell::new(HashMap::new());
    static TILE_FALLBACK_NODES: RefCell<HashMap<String, NodeRef>> = RefCell::new(HashMap::new());
    static DETAILS_THUMB_NODE: RefCell<Option<NodeRef>> = const { RefCell::new(None) };
    static DETAILS_FALLBACK_NODE: RefCell<Option<NodeRef>> = const { RefCell::new(None) };
    static DETAILS_TITLE_SLOT_NODE: RefCell<Option<NodeRef>> = const { RefCell::new(None) };
    static DETAILS_BODY_NODE: RefCell<Option<NodeRef>> = const { RefCell::new(None) };
}

pub(super) fn record_tile_thumb_node(name: &str, node: NodeRef) {
    TILE_THUMB_NODES.with(|slot| {
        slot.borrow_mut().insert(name.to_owned(), node);
    });
}

pub(super) fn record_tile_fallback_node(name: &str, node: NodeRef) {
    TILE_FALLBACK_NODES.with(|slot| {
        slot.borrow_mut().insert(name.to_owned(), node);
    });
}

pub(in crate::pages::workspace::panes::inspection) fn record_details_thumb_node(node: NodeRef) {
    DETAILS_THUMB_NODE.with(|slot| {
        *slot.borrow_mut() = Some(node);
    });
    DETAILS_FALLBACK_NODE.with(|slot| {
        *slot.borrow_mut() = None;
    });
}

pub(in crate::pages::workspace::panes::inspection) fn record_details_fallback_node(node: NodeRef) {
    DETAILS_FALLBACK_NODE.with(|slot| {
        *slot.borrow_mut() = Some(node);
    });
}

pub(in crate::pages::workspace::panes::inspection) fn record_details_title_slot_node(
    node: NodeRef,
) {
    DETAILS_TITLE_SLOT_NODE.with(|slot| {
        *slot.borrow_mut() = Some(node);
    });
}

pub(in crate::pages::workspace::panes::inspection) fn record_details_body_node(node: NodeRef) {
    DETAILS_BODY_NODE.with(|slot| {
        *slot.borrow_mut() = Some(node);
    });
}

pub(in crate::pages::workspace) fn clear_recorded_artwork_nodes() {
    TILE_THUMB_NODES.with(|slot| slot.borrow_mut().clear());
    TILE_FALLBACK_NODES.with(|slot| slot.borrow_mut().clear());
    DETAILS_THUMB_NODE.with(|slot| *slot.borrow_mut() = None);
    DETAILS_FALLBACK_NODE.with(|slot| *slot.borrow_mut() = None);
    DETAILS_TITLE_SLOT_NODE.with(|slot| *slot.borrow_mut() = None);
    DETAILS_BODY_NODE.with(|slot| *slot.borrow_mut() = None);
}

pub(in crate::pages::workspace) fn tile_thumb_node(name: &str) -> Option<NodeRef> {
    TILE_THUMB_NODES.with(|slot| slot.borrow().get(name).copied())
}

pub(in crate::pages::workspace) fn tile_fallback_node(name: &str) -> Option<NodeRef> {
    TILE_FALLBACK_NODES.with(|slot| slot.borrow().get(name).copied())
}

pub(in crate::pages::workspace) fn details_thumb_node() -> Option<NodeRef> {
    DETAILS_THUMB_NODE.with(|slot| *slot.borrow())
}

pub(in crate::pages::workspace) fn details_fallback_node() -> Option<NodeRef> {
    DETAILS_FALLBACK_NODE.with(|slot| *slot.borrow())
}

pub(in crate::pages::workspace) fn details_title_slot_node() -> Option<NodeRef> {
    DETAILS_TITLE_SLOT_NODE.with(|slot| *slot.borrow())
}

pub(in crate::pages::workspace) fn details_body_node() -> Option<NodeRef> {
    DETAILS_BODY_NODE.with(|slot| *slot.borrow())
}

#[test]
fn two_line_title_preserves_full_two_line_names_and_middle_truncates_longer_names_keeping_extension()
 {
    let (short, tip_short) = format_two_line_title("notes.txt", 48);
    assert_eq!(short, "notes.txt");
    assert!(!tip_short);

    let hash_name = "eb72d0c7423da74ca3d41fb9e570ce33470697977.png";
    let (two_line, tip_two_line) = format_two_line_title(hash_name, 48);
    assert_eq!(two_line, hash_name, "45-char 2-line filename stays intact");
    assert!(tip_two_line);

    let very_long = "release_artifact_2026_11_21_x86_64_unknown_linux_gnu_symbols_bundle.tar.zst";
    let (clamped, tip_long) = format_two_line_title(very_long, 48);
    assert!(tip_long);
    assert!(clamped.contains('…'));
    assert!(
        clamped.ends_with(".tar.zst"),
        "middle truncation must preserve trailing compound extension, got {clamped:?}"
    );
    assert!(unicode_width::UnicodeWidthStr::width(clamped.as_str()) <= 48);
}
