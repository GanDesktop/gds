use std::collections::HashSet;

use zgui::vocab::{Key, NamedKey};

use super::{
    TreeCheckState, TreeItem, TreeKeyAction, compute_check_states, flatten_tree, resolve_tree_key,
    toggle_tree_check, visible_tree_window,
};

fn sample_tree() -> Vec<TreeItem> {
    vec![
        TreeItem::new("work", "Work").children([
            TreeItem::new("work-eng", "Engineering"),
            TreeItem::new("work-ops", "Ops").disabled(true),
            TreeItem::new("work-design", "Design"),
        ]),
        TreeItem::new("personal", "Personal"),
    ]
}

#[test]
fn flatten_tree_respects_expanded_folders_and_depths() {
    let items = sample_tree();
    let collapsed = flatten_tree(&items, &HashSet::new());
    assert_eq!(collapsed.len(), 2);
    assert!(collapsed[0].is_folder);
    assert!(!collapsed[0].is_expanded);
    assert_eq!(collapsed[0].depth, 0);

    let expanded: HashSet<String> = ["work".to_owned()].into_iter().collect();
    let rows = flatten_tree(&items, &expanded);
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[1].id, "work-eng");
    assert_eq!(rows[1].depth, 1);
    assert_eq!(rows[1].parent_id.as_deref(), Some("work"));
}

#[test]
fn keyboard_navigation_skips_disabled_and_handles_expand_collapse() {
    let items = sample_tree();
    let mut expanded = HashSet::new();
    let rows = flatten_tree(&items, &expanded);

    assert_eq!(
        resolve_tree_key(&rows, Some("work"), &Key::Named(NamedKey::ArrowRight)),
        Some(TreeKeyAction::Expand("work".to_owned()))
    );

    expanded.insert("work".to_owned());
    let rows = flatten_tree(&items, &expanded);
    assert_eq!(
        resolve_tree_key(&rows, Some("work"), &Key::Named(NamedKey::ArrowRight)),
        Some(TreeKeyAction::Select("work-eng".to_owned()))
    );
    assert_eq!(
        resolve_tree_key(&rows, Some("work-eng"), &Key::Named(NamedKey::ArrowDown)),
        Some(TreeKeyAction::Select("work-design".to_owned()))
    );
    assert_eq!(
        resolve_tree_key(&rows, Some("work-design"), &Key::Named(NamedKey::ArrowLeft)),
        Some(TreeKeyAction::Select("work".to_owned()))
    );
    assert_eq!(
        resolve_tree_key(&rows, Some("work"), &Key::Named(NamedKey::ArrowLeft)),
        Some(TreeKeyAction::Collapse("work".to_owned()))
    );
    assert_eq!(
        resolve_tree_key(&rows, Some("work"), &Key::Named(NamedKey::End)),
        Some(TreeKeyAction::Select("personal".to_owned()))
    );
}

#[test]
fn cascading_checkboxes_compute_indeterminate_and_skip_disabled() {
    let items = sample_tree();
    let mut checked = HashSet::new();

    toggle_tree_check(&items, &mut checked, "work-eng");
    let states = compute_check_states(&items, &checked);
    assert_eq!(states.get("work-eng"), Some(&TreeCheckState::Checked));
    assert_eq!(states.get("work-design"), Some(&TreeCheckState::Unchecked));
    assert_eq!(states.get("work"), Some(&TreeCheckState::Indeterminate));
    assert_eq!(states.get("personal"), Some(&TreeCheckState::Unchecked));

    // Checking the folder selects all enabled leaves and ignores disabled work-ops.
    toggle_tree_check(&items, &mut checked, "work");
    assert!(checked.contains("work-eng"));
    assert!(checked.contains("work-design"));
    assert!(!checked.contains("work-ops"));
    let states = compute_check_states(&items, &checked);
    assert_eq!(states.get("work"), Some(&TreeCheckState::Checked));

    // Toggling a fully-checked folder clears its enabled leaves.
    toggle_tree_check(&items, &mut checked, "work");
    assert!(!checked.contains("work-eng"));
    assert!(!checked.contains("work-design"));
    let states = compute_check_states(&items, &checked);
    assert_eq!(states.get("work"), Some(&TreeCheckState::Unchecked));
}

#[test]
fn visible_tree_window_clamps_to_total_and_overscans() {
    assert_eq!(visible_tree_window(0, 0.0, 300.0, 30.0, 4), 0..0);
    assert_eq!(visible_tree_window(100, 0.0, 300.0, 30.0, 4), 0..15);
    assert_eq!(visible_tree_window(100, 300.0, 300.0, 30.0, 4), 6..25);
    assert_eq!(visible_tree_window(20, 450.0, 300.0, 30.0, 4), 11..20);
}
