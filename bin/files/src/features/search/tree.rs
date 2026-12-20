//! Compact folder tree builder and flattened projection for recursive search hits.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashSet},
    ffi::OsString,
    path::{Component, Path, PathBuf},
};

use super::model::SearchHit;
use crate::entities::file::{
    directory::{self, Entry, EntryKind, MimeGeneration},
    sorting::{Direction, Key, Sort},
};

/// Classification of one flattened row in a recursive search result tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SearchTreeKind {
    /// Pure ancestor path container holding no direct match of its own.
    /// Consecutive single-child containers are compressed into a slash-joined `label`.
    Container {
        label: String,
        descendant_hits: usize,
    },
    /// Directory whose own name/path matched the search query.
    MatchedDir {
        descendant_hits: usize,
        has_children: bool,
    },
    /// Matched non-directory entry (file, symlink, etc.).
    File,
}

/// One visible flattened row in a recursive search tree.
#[derive(Clone, Debug)]
pub(crate) struct SearchTreeRow {
    pub entry: Entry,
    pub depth: usize,
    pub parent_index: Option<usize>,
    pub kind: SearchTreeKind,
    pub collapsed: bool,
}

/// Flattened compact tree projection derived from recursive search hits.
#[derive(Clone, Debug, Default)]
pub(crate) struct SearchTreeProjection {
    pub rows: Vec<SearchTreeRow>,
    /// Every foldable directory path present in the full tree (including collapsed subtrees).
    pub foldable_dirs: Vec<PathBuf>,
    /// Total number of real matched items (excluding pure ancestor container shells).
    pub matched_count: usize,
}

struct TreeNode {
    label: String,
    path: PathBuf,
    matched_entry: Option<Entry>,
    children: BTreeMap<OsString, TreeNode>,
    descendant_hits: usize,
    total_hits: usize,
}

impl TreeNode {
    fn new(label: String, path: PathBuf) -> Self {
        Self {
            label,
            path,
            matched_entry: None,
            children: BTreeMap::new(),
            descendant_hits: 0,
            total_hits: 0,
        }
    }

    fn insert_hit(&mut self, root: &Path, entry: Entry) {
        let Ok(rel) = entry.path.strip_prefix(root) else {
            return;
        };
        let parts: Vec<OsString> = rel
            .components()
            .filter_map(|comp| match comp {
                Component::Normal(seg) => Some(seg.to_owned()),
                _ => None,
            })
            .collect();
        if parts.is_empty() {
            return;
        }
        let mut cursor = self;
        let mut acc = root.to_path_buf();
        let last_idx = parts.len() - 1;
        for (idx, seg) in parts.into_iter().enumerate() {
            acc.push(&seg);
            let label = seg.to_string_lossy().into_owned();
            let next_path = acc.clone();
            cursor = cursor
                .children
                .entry(seg)
                .or_insert_with(|| TreeNode::new(label, next_path));
            if idx == last_idx {
                cursor.matched_entry = Some(entry);
                return;
            }
        }
    }

    fn is_pure_container(&self) -> bool {
        self.matched_entry.is_none()
    }

    /// Compress consecutive single-child pure ancestor containers (`a` -> `b` -> `c` becomes `a/b/c`),
    /// stopping at branches, files, and directories that matched the query themselves.
    fn compact(&mut self) {
        for child in self.children.values_mut() {
            child.compact();
        }
        while self.is_pure_container() && self.children.len() == 1 {
            let only_is_container = self
                .children
                .values()
                .next()
                .is_some_and(Self::is_pure_container);
            if !only_is_container {
                break;
            }
            let Some((_, child)) = self.children.pop_first() else {
                break;
            };
            self.label.push('/');
            self.label.push_str(&child.label);
            self.path = child.path;
            self.children = child.children;
        }
    }

    fn compute_counts(&mut self) -> usize {
        let mut descendants = 0usize;
        for child in self.children.values_mut() {
            descendants += child.compute_counts();
        }
        self.descendant_hits = descendants;
        self.total_hits = descendants + usize::from(self.matched_entry.is_some());
        self.total_hits
    }

    fn is_directory_node(&self) -> bool {
        match &self.matched_entry {
            None => true,
            Some(entry) => entry.kind == EntryKind::Directory || !self.children.is_empty(),
        }
    }

    fn sort_label(&self) -> &str {
        match &self.matched_entry {
            Some(entry) => entry.label(),
            None => self.label.as_str(),
        }
    }
}

/// Build and flatten a compact folder tree rooted at `root` from `hits`.
pub(crate) fn build_tree(
    root: &Path,
    hits: &[SearchHit],
    collapsed: &HashSet<PathBuf>,
    sort: Sort,
    mime: &MimeGeneration,
    detailed_type_key: impl Fn(&Entry) -> Option<String>,
) -> SearchTreeProjection {
    let mut virtual_root = TreeNode::new(String::new(), root.to_path_buf());
    for hit in hits {
        virtual_root.insert_hit(root, hit.entry.clone());
    }
    for child in virtual_root.children.values_mut() {
        child.compact();
    }
    let matched_count = virtual_root
        .children
        .values_mut()
        .map(TreeNode::compute_counts)
        .sum();

    let mut projection = SearchTreeProjection {
        rows: Vec::with_capacity(hits.len()),
        foldable_dirs: Vec::new(),
        matched_count,
    };

    flatten_children(
        virtual_root.children,
        0,
        None,
        collapsed,
        sort,
        mime,
        &detailed_type_key,
        &mut projection,
    );
    projection
}

#[allow(clippy::too_many_arguments)]
fn flatten_children(
    children: BTreeMap<OsString, TreeNode>,
    depth: usize,
    parent_index: Option<usize>,
    collapsed: &HashSet<PathBuf>,
    sort: Sort,
    mime: &MimeGeneration,
    detailed_type_key: &impl Fn(&Entry) -> Option<String>,
    out: &mut SearchTreeProjection,
) {
    if children.is_empty() {
        return;
    }

    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for node in children.into_values() {
        if node.is_directory_node() {
            dirs.push(node);
        } else {
            files.push(node);
        }
    }

    dirs.sort_by(|left, right| compare_dir_nodes(left, right, sort));
    let sorted_files = sort_file_nodes(files, sort, detailed_type_key);

    for node in dirs.into_iter().chain(sorted_files) {
        let has_children = !node.children.is_empty();
        let is_foldable = node.is_pure_container() || has_children;
        let is_collapsed = is_foldable && collapsed.contains(&node.path);
        if is_foldable {
            out.foldable_dirs.push(node.path.clone());
        }

        let (entry, kind) = match node.matched_entry {
            None => (
                directory::Entry::synthetic_directory(mime, node.path.clone()),
                SearchTreeKind::Container {
                    label: node.label,
                    descendant_hits: node.descendant_hits,
                },
            ),
            Some(entry) if entry.kind == EntryKind::Directory || has_children => (
                entry,
                SearchTreeKind::MatchedDir {
                    descendant_hits: node.descendant_hits,
                    has_children,
                },
            ),
            Some(entry) => (entry, SearchTreeKind::File),
        };

        let my_index = out.rows.len();
        out.rows.push(SearchTreeRow {
            entry,
            depth,
            parent_index,
            kind,
            collapsed: is_collapsed,
        });

        if has_children && !is_collapsed {
            flatten_children(
                node.children,
                depth + 1,
                Some(my_index),
                collapsed,
                sort,
                mime,
                detailed_type_key,
                out,
            );
        } else if has_children {
            // Still record nested foldable directories so Expand All / Collapse All see the full tree.
            collect_hidden_foldable_dirs(&node.children, &mut out.foldable_dirs);
        }
    }
}

fn collect_hidden_foldable_dirs(
    children: &BTreeMap<OsString, TreeNode>,
    foldable_dirs: &mut Vec<PathBuf>,
) {
    for node in children.values() {
        if node.is_pure_container() || !node.children.is_empty() {
            foldable_dirs.push(node.path.clone());
        }
        if !node.children.is_empty() {
            collect_hidden_foldable_dirs(&node.children, foldable_dirs);
        }
    }
}

fn compare_dir_nodes(left: &TreeNode, right: &TreeNode, sort: Sort) -> Ordering {
    let base = left
        .sort_label()
        .to_lowercase()
        .cmp(&right.sort_label().to_lowercase())
        .then_with(|| left.sort_label().cmp(right.sort_label()))
        .then_with(|| left.path.cmp(&right.path));
    if sort.key == Key::Name && sort.direction == Direction::Descending {
        base.reverse()
    } else {
        base
    }
}

fn sort_file_nodes(
    mut files: Vec<TreeNode>,
    sort: Sort,
    detailed_type_key: &impl Fn(&Entry) -> Option<String>,
) -> Vec<TreeNode> {
    if files.len() <= 1 {
        return files;
    }
    let entries: Vec<Entry> = files
        .iter()
        .filter_map(|node| node.matched_entry.clone())
        .collect();
    if entries.len() != files.len() {
        files.sort_by(|a, b| compare_dir_nodes(a, b, sort));
        return files;
    }
    let mut indices: Vec<usize> = (0..entries.len()).collect();
    sort.sort_indices_with_key(&entries, &mut indices, detailed_type_key);
    let mut slots: Vec<Option<TreeNode>> = files.into_iter().map(Some).collect();
    indices
        .into_iter()
        .filter_map(|idx| slots[idx].take())
        .collect()
}
