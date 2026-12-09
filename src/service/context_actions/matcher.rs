//! Pure zero-I/O context-menu predicate matching and ordered menu tree assembly.

use std::{collections::HashMap, ffi::OsStr, path::Path};

use crate::service::desktop::mime::MimeDatabase;

#[cfg(test)]
use super::model::ActionSpec;
use super::{
    loader::Catalog,
    model::{
        Capabilities, EntryKindFilter, IconSpec, MenuSpec, PatternList, Placement, Predicate,
        TargetSurface,
    },
};

/// In-memory summary of one selected file/folder passed to the zero-I/O matcher.
#[derive(Clone, Debug)]
pub struct TargetItem<'a> {
    pub path: Option<&'a Path>,
    pub uri: &'a str,
    pub scheme: &'a str,
    pub file_name: &'a OsStr,
    pub parent_dir: Option<&'a Path>,
    pub kind: EntryKindFilter,
    pub mime: &'a str,
    pub capabilities: Capabilities,
}

/// Snapshot of the current right-click target (either selected rows or directory background).
#[derive(Clone, Debug)]
pub struct SelectionContext<'a> {
    pub surface: TargetSurface,
    pub current_dir: Option<&'a Path>,
    pub current_dir_uri: Option<&'a str>,
    pub current_dir_scheme: &'a str,
    pub current_dir_capabilities: Capabilities,
    pub items: &'a [TargetItem<'a>],
    pub locales: &'a [String],
}

/// Resolved menu entry ready to project into `zgui` menu components.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MatchedNode {
    Action {
        id: String,
        label: String,
        tooltip: Option<String>,
        icon: Option<IconSpec>,
        destructive: bool,
        order: i32,
    },
    Submenu {
        id: String,
        label: String,
        icon: Option<IconSpec>,
        order: i32,
        children: Vec<MatchedNode>,
    },
}

impl MatchedNode {
    fn sort_key(&self) -> (i32, String, &str) {
        match self {
            Self::Action {
                id, label, order, ..
            }
            | Self::Submenu {
                id, label, order, ..
            } => (*order, label.to_lowercase(), id.as_str()),
        }
    }
}

/// Partitioned matched menu entries for clean injection into built-in context menus.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MatchedMenu {
    /// Items and submenus promoted directly onto the root context menu.
    pub top_level: Vec<MatchedNode>,
    /// Items and submenus grouped under the `Actions` submenu.
    pub actions_submenu: Vec<MatchedNode>,
    /// Drop-in scripts grouped under the `Scripts` submenu.
    pub scripts_submenu: Vec<MatchedNode>,
}

impl MatchedMenu {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.top_level.is_empty()
            && self.actions_submenu.is_empty()
            && self.scripts_submenu.is_empty()
    }
}

/// Match `catalog` against `ctx` using `mime_db` without touching disk.
#[must_use]
pub fn match_catalog(
    catalog: &Catalog,
    ctx: &SelectionContext<'_>,
    mime_db: &MimeDatabase,
) -> MatchedMenu {
    let menu_by_id: HashMap<&str, &MenuSpec> = catalog
        .menus
        .iter()
        .map(|menu| (menu.id.as_str(), menu))
        .collect();

    let mut children_by_menu: HashMap<&str, Vec<MatchedNode>> = HashMap::new();
    let mut top_level = Vec::new();
    let mut actions_submenu = Vec::new();
    let mut scripts_submenu = Vec::new();

    for action in &catalog.actions {
        if !matches_predicate(&action.predicate, ctx, mime_db) {
            continue;
        }
        let Some(label) = action.label.resolve(ctx.locales) else {
            continue;
        };
        let tooltip = action
            .tooltip
            .as_ref()
            .and_then(|tip| tip.resolve(ctx.locales));
        let node = MatchedNode::Action {
            id: action.id.clone(),
            label,
            tooltip,
            icon: action.icon.clone(),
            destructive: action.destructive,
            order: action.order,
        };

        if let Some(submenu_id) = action.submenu.as_deref()
            && menu_by_id.contains_key(submenu_id)
        {
            children_by_menu.entry(submenu_id).or_default().push(node);
        } else if action.is_script {
            scripts_submenu.push(node);
        } else {
            match action.placement {
                Placement::TopLevel => top_level.push(node),
                Placement::Actions => actions_submenu.push(node),
            }
        }
    }

    // Fold submenus bottom-up by nesting depth so nested folders/submenus assemble cleanly
    // and empty branches are automatically pruned.
    let mut menu_depths: Vec<(usize, &MenuSpec)> = catalog
        .menus
        .iter()
        .map(|menu| (menu_depth(menu, &menu_by_id), menu))
        .collect();
    menu_depths.sort_by_key(|a| std::cmp::Reverse(a.0));

    for (_, menu) in menu_depths {
        let Some(mut children) = children_by_menu.remove(menu.id.as_str()) else {
            continue;
        };
        if children.is_empty() {
            continue;
        }
        sort_nodes(&mut children);
        let Some(label) = menu.label.resolve(ctx.locales) else {
            continue;
        };
        let node = MatchedNode::Submenu {
            id: menu.id.clone(),
            label,
            icon: menu.icon.clone(),
            order: menu.order,
            children,
        };
        if let Some(parent_id) = menu.parent.as_deref()
            && menu_by_id.contains_key(parent_id)
        {
            children_by_menu.entry(parent_id).or_default().push(node);
        } else if menu.is_script_folder {
            scripts_submenu.push(node);
        } else {
            match menu.placement {
                Placement::TopLevel => top_level.push(node),
                Placement::Actions => actions_submenu.push(node),
            }
        }
    }

    sort_nodes(&mut top_level);
    sort_nodes(&mut actions_submenu);
    sort_nodes(&mut scripts_submenu);

    MatchedMenu {
        top_level,
        actions_submenu,
        scripts_submenu,
    }
}

fn menu_depth(menu: &MenuSpec, menus: &HashMap<&str, &MenuSpec>) -> usize {
    let mut depth = 0usize;
    let mut cursor = menu.parent.as_deref();
    while let Some(parent_id) = cursor {
        depth += 1;
        if depth > menus.len() {
            break;
        }
        cursor = menus
            .get(parent_id)
            .and_then(|parent| parent.parent.as_deref());
    }
    depth
}

fn sort_nodes(nodes: &mut [MatchedNode]) {
    nodes.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
}

pub(super) fn matches_predicate(
    pred: &Predicate,
    ctx: &SelectionContext<'_>,
    mime_db: &MimeDatabase,
) -> bool {
    let surface_ok = matches!(
        (pred.surface, ctx.surface),
        (TargetSurface::Both, _)
            | (TargetSurface::Selection, TargetSurface::Selection)
            | (TargetSurface::Background, TargetSurface::Background)
    );
    if !surface_ok {
        return false;
    }

    if ctx.surface == TargetSurface::Selection && !pred.selection.matches(ctx.items.len()) {
        return false;
    }

    if ctx.surface == TargetSurface::Background {
        if !matches_scheme_list(&pred.schemes, ctx.current_dir_scheme) {
            return false;
        }
        if !pred.folders.is_empty() {
            let Some(dir) = ctx.current_dir else {
                return false;
            };
            if !pred.folders.matches_path(dir) {
                return false;
            }
        }
        if !ctx.current_dir_capabilities.matches_all(&pred.capabilities) {
            return false;
        }
        if !pred.mime_types.is_empty()
            && !matches_mime_list(
                &pred.mime_types,
                "inode/directory",
                EntryKindFilter::Directory,
                mime_db,
            )
        {
            return false;
        }
        if !pred.kinds.is_empty()
            && !pred
                .kinds
                .iter()
                .any(|k| matches!(k, EntryKindFilter::Any | EntryKindFilter::Directory))
        {
            return false;
        }
        if !pred.extensions.is_empty() || !pred.basenames.is_empty() {
            return false;
        }
        return true;
    }

    // Selection surface: every selected item must pass every declared constraint.
    if ctx.items.is_empty() {
        return pred.schemes.is_empty()
            && pred.kinds.is_empty()
            && pred.mime_types.is_empty()
            && pred.extensions.is_empty()
            && pred.basenames.is_empty()
            && pred.folders.is_empty()
            && pred.capabilities.is_empty();
    }

    ctx.items
        .iter()
        .all(|item| item_matches_predicate(item, pred, mime_db))
}

fn item_matches_predicate(item: &TargetItem<'_>, pred: &Predicate, mime_db: &MimeDatabase) -> bool {
    if !matches_scheme_list(&pred.schemes, item.scheme) {
        return false;
    }
    if !pred.kinds.is_empty()
        && !pred
            .kinds
            .iter()
            .any(|wanted| *wanted == EntryKindFilter::Any || *wanted == item.kind)
    {
        return false;
    }
    if !pred.mime_types.is_empty()
        && !matches_mime_list(&pred.mime_types, item.mime, item.kind, mime_db)
    {
        return false;
    }
    if !pred.extensions.is_empty() {
        let ext = Path::new(item.file_name)
            .extension()
            .and_then(OsStr::to_str)
            .map(str::to_ascii_lowercase);
        if !matches_extension_list(&pred.extensions, ext.as_deref()) {
            return false;
        }
    }
    if !pred.basenames.is_empty() && !pred.basenames.matches_path(Path::new(item.file_name)) {
        return false;
    }
    if !pred.folders.is_empty() {
        let Some(parent) = item.parent_dir else {
            return false;
        };
        if !pred.folders.matches_path(parent) {
            return false;
        }
    }
    item.capabilities.matches_all(&pred.capabilities)
}

fn matches_scheme_list(list: &PatternList, scheme: &str) -> bool {
    let lower = scheme.to_ascii_lowercase();
    if list
        .exclude
        .iter()
        .any(|rule| rule == "*" || rule == &lower)
    {
        return false;
    }
    if list.include.is_empty() {
        return true;
    }
    list.include
        .iter()
        .any(|rule| rule == "*" || rule == &lower)
}

fn matches_extension_list(list: &PatternList, ext: Option<&str>) -> bool {
    if let Some(ext) = ext
        && list.exclude.iter().any(|rule| rule == "*" || rule == ext)
    {
        return false;
    }
    if list.include.is_empty() {
        return true;
    }
    let Some(ext) = ext else {
        return false;
    };
    list.include.iter().any(|rule| rule == "*" || rule == ext)
}

fn matches_mime_list(
    list: &PatternList,
    item_mime: &str,
    kind: EntryKindFilter,
    mime_db: &MimeDatabase,
) -> bool {
    if list
        .exclude
        .iter()
        .any(|rule| matches_single_mime(rule, item_mime, kind, mime_db))
    {
        return false;
    }
    if list.include.is_empty() {
        return true;
    }
    list.include
        .iter()
        .any(|rule| matches_single_mime(rule, item_mime, kind, mime_db))
}

fn matches_single_mime(
    rule: &str,
    item_mime: &str,
    kind: EntryKindFilter,
    mime_db: &MimeDatabase,
) -> bool {
    match rule {
        "*" | "*/*" | "all/all" => true,
        "all/allfiles" => kind != EntryKindFilter::Directory && item_mime != "inode/directory",
        other => mime_db.is_subclass(item_mime, other),
    }
}

/// Convenience helper for testing action predicate matching directly.
#[cfg(test)]
pub(super) fn action_matches(
    action: &ActionSpec,
    ctx: &SelectionContext<'_>,
    mime_db: &MimeDatabase,
) -> bool {
    matches_predicate(&action.predicate, ctx, mime_db)
}
