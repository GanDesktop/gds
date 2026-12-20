//! Transient per-tab recursive search session isolated from folder navigation history.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use gds::service::task_manager::Owner as TaskOwner;

use crate::{entities::file::sorting, features::search};

static NEXT_SEARCH_GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pages::workspace) enum SearchStatus {
    Idle,
    Searching,
    Done,
    Failed,
}

/// Flattened compact-tree metadata aligned 1-to-1 with `Tab::rows` during recursive search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::pages::workspace) struct SearchTreeRowMeta {
    pub path: PathBuf,
    pub depth: usize,
    pub parent_index: Option<usize>,
    pub kind: search::SearchTreeKind,
    pub collapsed: bool,
}

impl SearchTreeRowMeta {
    pub(in crate::pages::workspace) const fn is_container(&self) -> bool {
        matches!(self.kind, search::SearchTreeKind::Container { .. })
    }

    pub(in crate::pages::workspace) const fn is_foldable(&self) -> bool {
        matches!(
            self.kind,
            search::SearchTreeKind::Container { .. }
                | search::SearchTreeKind::MatchedDir {
                    has_children: true,
                    ..
                }
        )
    }

    pub(in crate::pages::workspace) const fn descendant_hits(&self) -> usize {
        match self.kind {
            search::SearchTreeKind::Container {
                descendant_hits, ..
            }
            | search::SearchTreeKind::MatchedDir {
                descendant_hits, ..
            } => descendant_hits,
            search::SearchTreeKind::File => 0,
        }
    }

    pub(in crate::pages::workspace) fn container_label(&self) -> Option<&str> {
        match &self.kind {
            search::SearchTreeKind::Container { label, .. } => Some(label.as_str()),
            search::SearchTreeKind::MatchedDir { .. } | search::SearchTreeKind::File => None,
        }
    }
}

/// Active or paused-cached recursive search state attached transiently to a local directory [`super::model::Tab`].
pub(in crate::pages::workspace) struct SearchSession {
    pub active: bool,
    pub generation: u64,
    pub root: PathBuf,
    pub query: String,
    pub status: SearchStatus,
    pub stats: search::SearchStats,
    pub error: Option<String>,
    pub hits: Vec<search::SearchHit>,
    relative_parents: HashMap<PathBuf, String>,
    pub collapsed_dirs: HashSet<PathBuf>,
    pub tree_rows: Vec<SearchTreeRowMeta>,
    pub foldable_dirs: Vec<PathBuf>,
    pub matched_count: usize,
    pub custom_sort: Option<sorting::Sort>,
    work: Option<TaskOwner>,
}

impl SearchSession {
    pub(in crate::pages::workspace) fn new(root: PathBuf, query: String) -> Self {
        Self {
            active: true,
            generation: NEXT_SEARCH_GENERATION.fetch_add(1, Ordering::Relaxed),
            root,
            query,
            status: SearchStatus::Idle,
            stats: search::SearchStats::default(),
            error: None,
            hits: Vec::new(),
            relative_parents: HashMap::new(),
            collapsed_dirs: HashSet::new(),
            tree_rows: Vec::new(),
            foldable_dirs: Vec::new(),
            matched_count: 0,
            custom_sort: None,
            work: None,
        }
    }

    pub(in crate::pages::workspace) const fn is_active(&self) -> bool {
        self.active
    }

    pub(in crate::pages::workspace) fn has_active_query(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// Return the matched hit count when this session matches `(root, query)` and has valid
    /// active or cached results (so switching back to current-folder scope retains the badge count).
    pub(in crate::pages::workspace) fn count_for(&self, root: &Path, query: &str) -> Option<usize> {
        if self.root != root || self.query != query || !self.has_active_query() {
            return None;
        }
        match self.status {
            SearchStatus::Done => Some(self.matched_count),
            SearchStatus::Searching if self.active => Some(self.matched_count),
            SearchStatus::Idle | SearchStatus::Searching | SearchStatus::Failed => None,
        }
    }

    pub(in crate::pages::workspace) fn can_reuse_completed(
        &self,
        root: &Path,
        query: &str,
    ) -> bool {
        self.root == root
            && self.query == query
            && self.has_active_query()
            && self.status == SearchStatus::Done
    }

    pub(in crate::pages::workspace) fn relative_parent(&self, path: &Path) -> Option<&str> {
        self.relative_parents.get(path).map(String::as_str)
    }

    pub(in crate::pages::workspace) fn tree_row(&self, index: usize) -> Option<&SearchTreeRowMeta> {
        self.tree_rows.get(index)
    }

    pub(in crate::pages::workspace) fn has_foldable_dirs(&self) -> bool {
        !self.foldable_dirs.is_empty()
    }

    pub(in crate::pages::workspace) fn all_collapsed(&self) -> bool {
        !self.foldable_dirs.is_empty()
            && self
                .foldable_dirs
                .iter()
                .all(|path| self.collapsed_dirs.contains(path))
    }

    pub(in crate::pages::workspace) fn any_collapsed(&self) -> bool {
        self.foldable_dirs
            .iter()
            .any(|path| self.collapsed_dirs.contains(path))
    }

    pub(in crate::pages::workspace) fn toggle_dir(&mut self, path: &Path) -> bool {
        if self.collapsed_dirs.contains(path) {
            self.collapsed_dirs.remove(path);
            true
        } else if self.foldable_dirs.iter().any(|dir| dir == path) {
            self.collapsed_dirs.insert(path.to_path_buf());
            true
        } else {
            false
        }
    }

    pub(in crate::pages::workspace) fn set_dir_collapsed(
        &mut self,
        path: &Path,
        collapsed: bool,
    ) -> bool {
        if collapsed {
            self.foldable_dirs.iter().any(|dir| dir == path)
                && self.collapsed_dirs.insert(path.to_path_buf())
        } else {
            self.collapsed_dirs.remove(path)
        }
    }

    pub(in crate::pages::workspace) fn expand_all(&mut self) -> bool {
        if self.collapsed_dirs.is_empty() {
            return false;
        }
        self.collapsed_dirs.clear();
        true
    }

    pub(in crate::pages::workspace) fn collapse_all(&mut self) -> bool {
        let mut changed = false;
        for dir in &self.foldable_dirs {
            if self.collapsed_dirs.insert(dir.clone()) {
                changed = true;
            }
        }
        changed
    }

    pub(in crate::pages::workspace) fn apply_tree_projection(
        &mut self,
        tree_rows: Vec<SearchTreeRowMeta>,
        foldable_dirs: Vec<PathBuf>,
        matched_count: usize,
    ) {
        self.tree_rows = tree_rows;
        self.foldable_dirs = foldable_dirs;
        self.matched_count = matched_count;
        let valid: HashSet<&Path> = self.foldable_dirs.iter().map(PathBuf::as_path).collect();
        self.collapsed_dirs
            .retain(|path| valid.contains(path.as_path()));
    }

    pub(in crate::pages::workspace) fn clear_tree_projection(&mut self) {
        self.tree_rows.clear();
        self.foldable_dirs.clear();
        self.matched_count = 0;
    }

    pub(in crate::pages::workspace) fn begin_run(&mut self, work: TaskOwner) -> u64 {
        self.cancel_work_only();
        self.generation = NEXT_SEARCH_GENERATION.fetch_add(1, Ordering::Relaxed);
        self.status = SearchStatus::Searching;
        self.error = None;
        self.work = Some(work);
        self.generation
    }

    pub(in crate::pages::workspace) fn cancel_run(&mut self) {
        self.cancel_work_only();
        if self.status == SearchStatus::Searching {
            self.status = if self.hits.is_empty() {
                SearchStatus::Idle
            } else {
                SearchStatus::Done
            };
        }
    }

    pub(in crate::pages::workspace) fn reset_idle(&mut self) {
        self.cancel_work_only();
        self.generation = NEXT_SEARCH_GENERATION.fetch_add(1, Ordering::Relaxed);
        self.status = SearchStatus::Idle;
        self.stats = search::SearchStats::default();
        self.error = None;
        self.hits.clear();
        self.relative_parents.clear();
        self.collapsed_dirs.clear();
        self.clear_tree_projection();
    }

    pub(in crate::pages::workspace) fn apply_partial(
        &mut self,
        generation: u64,
        hits: Vec<search::SearchHit>,
        stats: search::SearchStats,
    ) -> bool {
        if self.generation != generation {
            return false;
        }
        self.set_hits(hits);
        self.stats = stats;
        self.status = SearchStatus::Searching;
        self.error = None;
        true
    }

    pub(in crate::pages::workspace) fn apply_done(
        &mut self,
        generation: u64,
        hits: Vec<search::SearchHit>,
        stats: search::SearchStats,
    ) -> bool {
        if self.generation != generation {
            return false;
        }
        self.cancel_work_only();
        self.set_hits(hits);
        self.stats = stats;
        self.status = SearchStatus::Done;
        self.error = None;
        true
    }

    pub(in crate::pages::workspace) fn apply_failed(
        &mut self,
        generation: u64,
        error: String,
    ) -> bool {
        if self.generation != generation {
            return false;
        }
        self.cancel_work_only();
        self.hits.clear();
        self.relative_parents.clear();
        self.collapsed_dirs.clear();
        self.clear_tree_projection();
        self.stats = search::SearchStats::default();
        self.status = SearchStatus::Failed;
        self.error = Some(error);
        true
    }

    pub(in crate::pages::workspace) fn clear_aborted(&mut self, generation: u64) -> bool {
        if self.generation != generation {
            return false;
        }
        self.cancel_run();
        true
    }

    fn cancel_work_only(&mut self) {
        if let Some(work) = self.work.take() {
            work.cancel();
        }
    }

    fn set_hits(&mut self, hits: Vec<search::SearchHit>) {
        self.relative_parents.clear();
        self.relative_parents.reserve(hits.len());
        for hit in &hits {
            if !hit.relative_parent.is_empty() {
                self.relative_parents
                    .insert(hit.entry.path.clone(), hit.relative_parent.clone());
            }
        }
        self.hits = hits;
    }
}
