//! Pure tree flattening and WAI-ARIA keyboard navigation model modeled after GPUI Kit `Tree`.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use zgui::vocab::{Key, NamedKey};

use crate::ui::icon::IconName;

/// One node in a hierarchical [`super::TreeView`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeItem {
    pub id: String,
    pub label: String,
    pub icon: Option<IconName>,
    pub swatch_css: Option<String>,
    pub badge: Option<String>,
    pub disabled: bool,
    pub children: Vec<TreeItem>,
}

impl TreeItem {
    /// Creates a new leaf or branch [`TreeItem`].
    #[must_use]
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            swatch_css: None,
            badge: None,
            disabled: false,
            children: Vec::new(),
        }
    }

    #[must_use]
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    #[must_use]
    pub fn swatch(mut self, css_color: impl Into<String>) -> Self {
        self.swatch_css = Some(css_color.into());
        self
    }

    #[must_use]
    pub fn badge(mut self, badge: impl Into<String>) -> Self {
        self.badge = Some(badge.into());
        self
    }

    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub fn children(mut self, children: impl IntoIterator<Item = TreeItem>) -> Self {
        self.children = children.into_iter().collect();
        self
    }

    #[must_use]
    pub fn is_folder(&self) -> bool {
        !self.children.is_empty()
    }
}

/// Flattened visible tree row emitted by [`flatten_tree`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeEntry {
    pub id: String,
    pub parent_id: Option<String>,
    pub label: String,
    pub icon: Option<IconName>,
    pub swatch_css: Option<String>,
    pub badge: Option<String>,
    pub depth: usize,
    pub is_folder: bool,
    pub is_expanded: bool,
    pub disabled: bool,
}

fn push_entries(
    items: &[TreeItem],
    parent_id: Option<&str>,
    depth: usize,
    expanded: &HashSet<String>,
    out: &mut Vec<TreeEntry>,
) {
    for item in items {
        let is_folder = item.is_folder();
        let is_expanded = is_folder && expanded.contains(&item.id);
        out.push(TreeEntry {
            id: item.id.clone(),
            parent_id: parent_id.map(str::to_owned),
            label: item.label.clone(),
            icon: item.icon,
            swatch_css: item.swatch_css.clone(),
            badge: item.badge.clone(),
            depth,
            is_folder,
            is_expanded,
            disabled: item.disabled,
        });
        if is_expanded {
            push_entries(&item.children, Some(&item.id), depth + 1, expanded, out);
        }
    }
}

/// Projects hierarchical [`TreeItem`]s into visible [`TreeEntry`] rows according to `expanded`.
#[must_use]
pub fn flatten_tree(items: &[TreeItem], expanded: &HashSet<String>) -> Vec<TreeEntry> {
    let mut out = Vec::new();
    push_entries(items, None, 0, expanded, &mut out);
    out
}

/// Cascading tri-state check status computed for a node in [`super::TreeView`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TreeCheckState {
    #[default]
    Unchecked,
    Indeterminate,
    Checked,
}

impl TreeCheckState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unchecked => "unchecked",
            Self::Indeterminate => "indeterminate",
            Self::Checked => "checked",
        }
    }
}

fn eval_check_state(
    item: &TreeItem,
    checked: &HashSet<String>,
    out: &mut HashMap<String, TreeCheckState>,
) -> TreeCheckState {
    if item.children.is_empty() {
        let state = if checked.contains(&item.id) {
            TreeCheckState::Checked
        } else {
            TreeCheckState::Unchecked
        };
        out.insert(item.id.clone(), state);
        return state;
    }

    let mut any_checked = false;
    let mut any_unchecked = false;
    let mut considered = 0usize;
    for child in &item.children {
        let child_state = eval_check_state(child, checked, out);
        if child.disabled {
            continue;
        }
        considered += 1;
        match child_state {
            TreeCheckState::Checked => any_checked = true,
            TreeCheckState::Unchecked => any_unchecked = true,
            TreeCheckState::Indeterminate => {
                any_checked = true;
                any_unchecked = true;
            }
        }
    }

    let state = if considered == 0 {
        if checked.contains(&item.id) {
            TreeCheckState::Checked
        } else {
            TreeCheckState::Unchecked
        }
    } else if any_checked && any_unchecked {
        TreeCheckState::Indeterminate
    } else if any_checked {
        TreeCheckState::Checked
    } else {
        TreeCheckState::Unchecked
    };
    out.insert(item.id.clone(), state);
    state
}

/// Computes the tri-state check status for every node in `roots` from the checked leaf ID set.
#[must_use]
pub fn compute_check_states(
    roots: &[TreeItem],
    checked: &HashSet<String>,
) -> HashMap<String, TreeCheckState> {
    let mut out = HashMap::new();
    for item in roots {
        let _ = eval_check_state(item, checked, &mut out);
    }
    out
}

fn find_item<'a>(items: &'a [TreeItem], target_id: &str) -> Option<&'a TreeItem> {
    for item in items {
        if item.id == target_id {
            return Some(item);
        }
        if let Some(found) = find_item(&item.children, target_id) {
            return Some(found);
        }
    }
    None
}

fn collect_enabled_leaf_ids(item: &TreeItem, out: &mut Vec<String>) {
    if item.disabled {
        return;
    }
    if item.children.is_empty() {
        out.push(item.id.clone());
        return;
    }
    for child in &item.children {
        collect_enabled_leaf_ids(child, out);
    }
}

/// Toggles check state for `target_id` with parent-to-child cascading over enabled leaves.
///
/// Checking a folder selects all enabled leaf descendants; unchecking a fully-checked folder
/// clears them while leaving disabled nodes untouched.
pub fn toggle_tree_check(roots: &[TreeItem], checked: &mut HashSet<String>, target_id: &str) {
    let Some(target) = find_item(roots, target_id) else {
        return;
    };
    if target.disabled {
        return;
    }
    if target.children.is_empty() {
        if !checked.remove(&target.id) {
            checked.insert(target.id.clone());
        }
        return;
    }

    let states = compute_check_states(roots, checked);
    let current = states
        .get(&target.id)
        .copied()
        .unwrap_or(TreeCheckState::Unchecked);
    let mut leaves = Vec::new();
    collect_enabled_leaf_ids(target, &mut leaves);
    if leaves.is_empty() {
        if !checked.remove(&target.id) {
            checked.insert(target.id.clone());
        }
        return;
    }

    checked.remove(&target.id);
    if current == TreeCheckState::Checked {
        for id in leaves {
            checked.remove(&id);
        }
    } else {
        for id in leaves {
            checked.insert(id);
        }
    }
}

/// Computes the visible row index window for virtualized tree rendering given scroll geometry.
#[must_use]
pub fn visible_tree_window(
    total: usize,
    scroll_top: f32,
    viewport_height: f32,
    row_height: f32,
    overscan: usize,
) -> Range<usize> {
    if total == 0 || row_height <= 0.0 || viewport_height <= 0.0 {
        return 0..0;
    }
    let clamped_top = scroll_top.max(0.0);
    let first = (clamped_top / row_height).floor() as usize;
    let visible_count = (viewport_height / row_height).ceil() as usize + 1;
    let start = first.saturating_sub(overscan).min(total);
    let end = first
        .saturating_add(visible_count)
        .saturating_add(overscan)
        .min(total);
    start..end
}

/// Semantic action produced by WAI-ARIA tree keyboard navigation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeKeyAction {
    Select(String),
    Expand(String),
    Collapse(String),
    Activate(String),
}

fn next_enabled(entries: &[TreeEntry], start: usize, step: isize) -> Option<usize> {
    let len = entries.len();
    if len == 0 {
        return None;
    }
    let mut idx = start as isize + step;
    while idx >= 0 && (idx as usize) < len {
        let i = idx as usize;
        if !entries[i].disabled {
            return Some(i);
        }
        idx += step;
    }
    None
}

/// Resolves WAI-ARIA TreeView keyboard interactions (`Up`/`Down`/`Left`/`Right`/`Home`/`End`/`Enter`/`Space`).
#[must_use]
pub fn resolve_tree_key(
    entries: &[TreeEntry],
    selected_id: Option<&str>,
    key: &Key,
) -> Option<TreeKeyAction> {
    if entries.is_empty() {
        return None;
    }
    let current_idx = selected_id.and_then(|id| entries.iter().position(|e| e.id == id));

    match key {
        Key::Named(NamedKey::ArrowDown) => {
            let next = match current_idx {
                Some(idx) => next_enabled(entries, idx, 1),
                None => entries.iter().position(|e| !e.disabled),
            }?;
            Some(TreeKeyAction::Select(entries[next].id.clone()))
        }
        Key::Named(NamedKey::ArrowUp) => {
            let prev = match current_idx {
                Some(idx) => next_enabled(entries, idx, -1),
                None => entries.iter().rposition(|e| !e.disabled),
            }?;
            Some(TreeKeyAction::Select(entries[prev].id.clone()))
        }
        Key::Named(NamedKey::Home) => {
            let first = entries.iter().position(|e| !e.disabled)?;
            Some(TreeKeyAction::Select(entries[first].id.clone()))
        }
        Key::Named(NamedKey::End) => {
            let last = entries.iter().rposition(|e| !e.disabled)?;
            Some(TreeKeyAction::Select(entries[last].id.clone()))
        }
        Key::Named(NamedKey::ArrowRight) => {
            let idx = current_idx?;
            let entry = &entries[idx];
            if entry.is_folder {
                if !entry.is_expanded {
                    return Some(TreeKeyAction::Expand(entry.id.clone()));
                }
                if let Some(child) = entries.get(idx + 1)
                    && child.parent_id.as_deref() == Some(entry.id.as_str())
                    && !child.disabled
                {
                    return Some(TreeKeyAction::Select(child.id.clone()));
                }
            }
            None
        }
        Key::Named(NamedKey::ArrowLeft) => {
            let idx = current_idx?;
            let entry = &entries[idx];
            if entry.is_folder && entry.is_expanded {
                return Some(TreeKeyAction::Collapse(entry.id.clone()));
            }
            let parent = entry.parent_id.as_ref()?;
            Some(TreeKeyAction::Select(parent.clone()))
        }
        Key::Named(NamedKey::Enter | NamedKey::Space) => {
            let idx = current_idx?;
            let entry = &entries[idx];
            if entry.disabled {
                return None;
            }
            Some(TreeKeyAction::Activate(entry.id.clone()))
        }
        _ => None,
    }
}
