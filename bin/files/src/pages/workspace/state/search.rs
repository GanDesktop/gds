//! Transient per-tab recursive search session isolated from folder navigation history.

use std::{
    collections::HashMap,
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

/// Active recursive search state attached transiently to a single local directory [`super::model::Tab`].
pub(in crate::pages::workspace) struct SearchSession {
    pub generation: u64,
    pub root: PathBuf,
    pub query: String,
    pub respect_gitignore: bool,
    pub status: SearchStatus,
    pub stats: search::SearchStats,
    pub error: Option<String>,
    pub hits: Vec<search::SearchHit>,
    relative_parents: HashMap<PathBuf, String>,
    pub custom_sort: Option<sorting::Sort>,
    work: Option<TaskOwner>,
}

impl SearchSession {
    pub(in crate::pages::workspace) fn new(root: PathBuf, query: String) -> Self {
        Self {
            generation: NEXT_SEARCH_GENERATION.fetch_add(1, Ordering::Relaxed),
            root,
            query,
            respect_gitignore: false,
            status: SearchStatus::Idle,
            stats: search::SearchStats::default(),
            error: None,
            hits: Vec::new(),
            relative_parents: HashMap::new(),
            custom_sort: None,
            work: None,
        }
    }

    pub(in crate::pages::workspace) fn has_active_query(&self) -> bool {
        !self.query.trim().is_empty()
    }

    pub(in crate::pages::workspace) fn relative_parent(&self, path: &Path) -> Option<&str> {
        self.relative_parents.get(path).map(String::as_str)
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
