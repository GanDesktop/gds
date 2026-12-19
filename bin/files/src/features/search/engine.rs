//! Parallel `ignore` walker with `nucleo-matcher` fuzzy scoring and `globset` wildcard fallback.

use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use globset::{GlobBuilder, GlobMatcher};
use ignore::{WalkBuilder, WalkState};
use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{CaseMatching, Normalization, Pattern},
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::model::{SearchHit, SearchQuery, SearchStats, SearchUpdate};
use crate::entities::file::directory::{self, BaseInspector, MimeGeneration};

const EMIT_BATCH_SIZE: usize = 256;
const EMIT_INTERVAL: Duration = Duration::from_millis(100);
const MAX_WALKER_THREADS: usize = 4;
const FILENAME_MATCH_BONUS: u32 = 100_000;

/// Sort matched hits deterministically by relevance, directories first on tie, then relative path.
pub(crate) fn sort_hits_by_relevance(hits: &mut [SearchHit]) {
    hits.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| {
                (b.entry.kind == directory::EntryKind::Directory)
                    .cmp(&(a.entry.kind == directory::EntryKind::Directory))
            })
            .then_with(|| a.relative_parent.cmp(&b.relative_parent))
            .then_with(|| a.entry.name.cmp(&b.entry.name))
            .then_with(|| a.entry.path.cmp(&b.entry.path))
    });
}

/// Drain immediately queued [`SearchUpdate::Partial`] messages so the UI only projects the newest
/// partial snapshot, promoting an already-queued terminal `Done` or `Failed` without dropping it.
pub(crate) fn coalesce_update(
    first: SearchUpdate,
    rx: &mut mpsc::UnboundedReceiver<SearchUpdate>,
) -> SearchUpdate {
    let SearchUpdate::Partial {
        mut hits,
        mut stats,
    } = first
    else {
        return first;
    };
    while let Ok(next) = rx.try_recv() {
        match next {
            SearchUpdate::Partial {
                hits: newer_hits,
                stats: newer_stats,
            } => {
                hits = newer_hits;
                stats = newer_stats;
            }
            terminal @ (SearchUpdate::Done { .. } | SearchUpdate::Failed(_)) => return terminal,
        }
    }
    SearchUpdate::Partial { hits, stats }
}

enum QueryMatcher {
    Glob {
        matcher: GlobMatcher,
        match_relative_path: bool,
    },
    Fuzzy {
        pattern: Pattern,
        match_relative_path: bool,
    },
}

impl QueryMatcher {
    fn compile(query: &str) -> Self {
        let trimmed = query.trim();
        if trimmed.contains('*') || trimmed.contains('?') {
            let case_insensitive = !trimmed.chars().any(char::is_uppercase);
            if let Ok(glob) = GlobBuilder::new(trimmed)
                .case_insensitive(case_insensitive)
                .literal_separator(false)
                .build()
            {
                return Self::Glob {
                    matcher: glob.compile_matcher(),
                    match_relative_path: trimmed.contains('/'),
                };
            }
        }
        let pattern = Pattern::parse(trimmed, CaseMatching::Smart, Normalization::Smart);
        let match_relative_path = trimmed.contains('/') || trimmed.chars().any(char::is_whitespace);
        Self::Fuzzy {
            pattern,
            match_relative_path,
        }
    }

    fn score(
        &self,
        file_name: &str,
        relative_path: &str,
        depth: usize,
        fuzzy: &mut Matcher,
        utf32_buf: &mut Vec<char>,
    ) -> Option<u32> {
        match self {
            Self::Glob {
                matcher,
                match_relative_path,
            } => {
                let target = if *match_relative_path {
                    relative_path
                } else {
                    file_name
                };
                if !matcher.is_match(target) {
                    return None;
                }
                let depth_penalty = u32::try_from(depth).unwrap_or(u32::MAX).saturating_mul(256);
                let len_penalty = u32::try_from(relative_path.len())
                    .unwrap_or(60_000)
                    .min(60_000);
                Some(
                    FILENAME_MATCH_BONUS
                        .saturating_sub(depth_penalty)
                        .saturating_sub(len_penalty),
                )
            }
            Self::Fuzzy {
                pattern,
                match_relative_path,
            } => {
                if !*match_relative_path {
                    utf32_buf.clear();
                    let haystack = Utf32Str::new(file_name, utf32_buf);
                    return pattern
                        .score(haystack, fuzzy)
                        .map(|score| score.saturating_add(FILENAME_MATCH_BONUS));
                }
                utf32_buf.clear();
                let path_haystack = Utf32Str::new(relative_path, utf32_buf);
                let path_score = pattern.score(path_haystack, fuzzy)?;
                utf32_buf.clear();
                let name_haystack = Utf32Str::new(file_name, utf32_buf);
                let bonus = if pattern.score(name_haystack, fuzzy).is_some() {
                    FILENAME_MATCH_BONUS / 2
                } else {
                    0
                };
                Some(path_score.saturating_add(bonus))
            }
        }
    }
}

struct Collector {
    hits: Vec<SearchHit>,
    last_emit: Instant,
    hits_since_emit: usize,
}

impl Collector {
    fn new() -> Self {
        Self {
            hits: Vec::new(),
            last_emit: Instant::now(),
            hits_since_emit: 0,
        }
    }
}

struct SharedState {
    query: SearchQuery,
    matcher: QueryMatcher,
    mime: MimeGeneration,
    cancel: CancellationToken,
    tx: mpsc::UnboundedSender<SearchUpdate>,
    scanned: AtomicUsize,
    matched: AtomicUsize,
    truncated: AtomicBool,
    collector: Mutex<Collector>,
}

impl SharedState {
    fn stats(&self) -> SearchStats {
        SearchStats {
            scanned: self.scanned.load(Ordering::Relaxed),
            matched: self.matched.load(Ordering::Relaxed),
            truncated: self.truncated.load(Ordering::Relaxed),
        }
    }

    fn record_hit(&self, hit: SearchHit) -> bool {
        let mut guard = self
            .collector
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.hits.len() >= self.query.max_results {
            self.truncated.store(true, Ordering::Relaxed);
            return false;
        }
        guard.hits.push(hit);
        let matched_len = guard.hits.len();
        self.matched.store(matched_len, Ordering::Relaxed);
        guard.hits_since_emit += 1;

        let reached_cap = matched_len >= self.query.max_results;
        let now = Instant::now();
        let should_emit = !reached_cap
            && (guard.hits_since_emit >= EMIT_BATCH_SIZE
                || now.duration_since(guard.last_emit) >= EMIT_INTERVAL);
        if should_emit {
            let mut snapshot = guard.hits.clone();
            guard.last_emit = now;
            guard.hits_since_emit = 0;
            drop(guard);
            sort_hits_by_relevance(&mut snapshot);
            let _ = self.tx.send(SearchUpdate::Partial {
                hits: snapshot,
                stats: self.stats(),
            });
        }
        true
    }
}

fn format_relative_paths(root: &Path, entry_path: &Path) -> Option<(String, String, String)> {
    let rel = entry_path.strip_prefix(root).ok()?;
    let file_name = entry_path.file_name()?.to_string_lossy().into_owned();
    let rel_path = path_to_slash_string(rel);
    let rel_parent = rel
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(path_to_slash_string)
        .unwrap_or_default();
    Some((file_name, rel_path, rel_parent))
}

fn path_to_slash_string(path: &Path) -> String {
    let mut out = String::new();
    for component in path.components() {
        let part = component.as_os_str().to_string_lossy();
        if part.is_empty() || part == "/" {
            continue;
        }
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(&part);
    }
    out
}

/// Execute a blocking recursive search rooted at [`SearchQuery::root`] and stream updates to `tx`.
///
/// Always run on a background blocking pool via `task_manager::Scope::spawn_blocking_named`.
pub(crate) fn run_search(
    query: SearchQuery,
    mime: MimeGeneration,
    cancel: CancellationToken,
    tx: mpsc::UnboundedSender<SearchUpdate>,
) {
    if cancel.is_cancelled() {
        return;
    }
    if query.text.trim().is_empty() {
        let _ = tx.send(SearchUpdate::Done {
            hits: Vec::new(),
            stats: SearchStats::default(),
        });
        return;
    }
    match std::fs::metadata(&query.root) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            let _ = tx.send(SearchUpdate::Failed(format!(
                "Not a directory: {}",
                query.root.display()
            )));
            return;
        }
        Err(error) => {
            let _ = tx.send(SearchUpdate::Failed(error.to_string()));
            return;
        }
    }

    let matcher = QueryMatcher::compile(&query.text);
    let threads = std::thread::available_parallelism()
        .map(|count| count.get().clamp(1, MAX_WALKER_THREADS))
        .unwrap_or(2);

    let mut builder = WalkBuilder::new(&query.root);
    builder
        .follow_links(false)
        .same_file_system(true)
        .max_depth(query.max_depth)
        .hidden(!query.include_hidden)
        .git_ignore(query.respect_gitignore)
        .git_global(query.respect_gitignore)
        .git_exclude(query.respect_gitignore)
        .ignore(query.respect_gitignore)
        .parents(query.respect_gitignore)
        .require_git(false)
        .threads(threads);

    let shared = Arc::new(SharedState {
        query,
        matcher,
        mime,
        cancel: cancel.clone(),
        tx: tx.clone(),
        scanned: AtomicUsize::new(0),
        matched: AtomicUsize::new(0),
        truncated: AtomicBool::new(false),
        collector: Mutex::new(Collector::new()),
    });

    builder.build_parallel().run(|| {
        let shared = Arc::clone(&shared);
        let mut fuzzy = Matcher::new(Config::DEFAULT.match_paths());
        let mut utf32_buf = Vec::with_capacity(128);
        let mut inspector = BaseInspector::new(shared.mime.clone());
        Box::new(move |entry_result| {
            if shared.cancel.is_cancelled() || shared.truncated.load(Ordering::Relaxed) {
                return WalkState::Quit;
            }
            let Ok(dir_entry) = entry_result else {
                return WalkState::Continue;
            };
            if dir_entry.depth() == 0 {
                return WalkState::Continue;
            }
            shared.scanned.fetch_add(1, Ordering::Relaxed);

            let path = dir_entry.path();
            let Some((file_name, rel_path, rel_parent)) =
                format_relative_paths(&shared.query.root, path)
            else {
                return WalkState::Continue;
            };
            let Some(score) = shared.matcher.score(
                &file_name,
                &rel_path,
                dir_entry.depth(),
                &mut fuzzy,
                &mut utf32_buf,
            ) else {
                return WalkState::Continue;
            };
            if shared.cancel.is_cancelled() {
                return WalkState::Quit;
            }
            let Ok(entry) = inspector.inspect(path) else {
                return WalkState::Continue;
            };
            let hit = SearchHit {
                entry,
                relative_parent: rel_parent,
                score,
            };
            if !shared.record_hit(hit) {
                return WalkState::Quit;
            }
            WalkState::Continue
        })
    });

    if cancel.is_cancelled() {
        return;
    }
    let mut hits = {
        let mut guard = shared
            .collector
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut guard.hits)
    };
    sort_hits_by_relevance(&mut hits);
    let stats = SearchStats {
        scanned: shared.scanned.load(Ordering::Relaxed),
        matched: hits.len(),
        truncated: shared.truncated.load(Ordering::Relaxed),
    };
    let _ = tx.send(SearchUpdate::Done { hits, stats });
}
