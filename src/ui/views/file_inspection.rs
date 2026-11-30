//! Shared asynchronous inspection cache for file previews and details.

#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

use image::ImageEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use tokio_util::sync::CancellationToken;
use zgui::reactive::{ArcTrigger, Owner, Task, is_ui_thread, prelude::*, spawn_local};
use zgui_image::ImageBytes;

use crate::app::Gds;
use crate::service::file_inspection::{Error, Field, Metadata, Request, Source, Thumbnail};
use crate::service::task_manager::{self, Owner as TaskOwner, Scope};

pub const DEFAULT_CACHE_ENTRIES: usize = 256;
pub const DEFAULT_CACHE_MIB: usize = 128;
pub const DEFAULT_WORKERS: usize = 2;

const MAX_TRANSIENT_RETRIES: u8 = 1;
const TRANSIENT_RETRY_COOLDOWN: Duration = Duration::from_secs(30);
const COMPACT_MIN_LEN: usize = 64;
const COMPACT_FACTOR: usize = 4;

/// Configurable cache bounds and worker options for [`Cache`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Options {
    pub capacity: usize,
    pub byte_budget: usize,
    pub workers: usize,
    pub inspection: crate::service::file_inspection::Options,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            capacity: DEFAULT_CACHE_ENTRIES,
            byte_budget: DEFAULT_CACHE_MIB * 1024 * 1024,
            workers: DEFAULT_WORKERS,
            inspection: crate::service::file_inspection::Options::default(),
        }
    }
}

/// Asynchronous lookup state for file metadata or thumbnail previews.
#[derive(Clone, Default)]
pub enum State<T> {
    #[default]
    NotRequested,
    Loading,
    Ready(Arc<T>),
    Unavailable,
    TooLarge,
    Failed(Arc<str>),
}

/// Cached inspection snapshot for one file source.
#[derive(Clone, Default)]
pub struct Snapshot {
    pub metadata: State<Metadata>,
    pub thumbnail: State<ImageBytes>,
}

#[derive(Clone, Default)]
struct CacheEntry {
    snapshot: Snapshot,
    bytes: usize,
    lru_seq: u64,
    unwatched_thumb_requested: bool,
    transient_meta_retries: u8,
    transient_thumb_retries: u8,
    meta_retry_after: Option<Instant>,
    thumb_retry_after: Option<Instant>,
}

impl CacheEntry {
    fn is_empty(&self) -> bool {
        matches!(self.snapshot.metadata, State::NotRequested)
            && matches!(self.snapshot.thumbnail, State::NotRequested)
    }
}

struct PendingJob {
    source: Source,
    request: Request,
}

#[derive(Clone, Copy)]
struct PendingEntry {
    request: Request,
    generation: u64,
    low_priority: bool,
}

/// Amortized O(1) prioritized pending queue with O(1) lookup, deduplication, and removal.
///
/// Pure `Request::Metadata` jobs run in a dedicated high-priority lane so Details inspection
/// is never starved behind slow external thumbnailers. Active thumbnail requests pop LIFO so
/// newly scrolled-into-view tiles run before older ones, while transient retries wait FIFO
/// at the lowest priority.
#[derive(Default)]
struct PendingQueue {
    jobs: HashMap<Source, PendingEntry>,
    metadata_only: Vec<(u64, Source)>,
    high: Vec<(u64, Source)>,
    low: VecDeque<(u64, Source)>,
    next_gen: u64,
}

impl PendingQueue {
    fn len(&self) -> usize {
        self.jobs.len()
    }

    fn contains(&self, source: &Source) -> bool {
        self.jobs.contains_key(source)
    }

    fn clear(&mut self) {
        self.jobs.clear();
        self.metadata_only.clear();
        self.high.clear();
        self.low.clear();
    }

    fn remove(&mut self, source: &Source) -> Option<Request> {
        let removed = self.jobs.remove(source).map(|entry| entry.request);
        self.maybe_compact();
        removed
    }

    fn strip_thumbnail(&mut self, source: &Source) {
        let Some(existing) = self.jobs.get(source).copied() else {
            return;
        };
        if !existing.request.thumbnail() {
            return;
        }
        self.jobs.remove(source);
        if existing.request.metadata() {
            self.enqueue_lifo(source.clone(), Request::Metadata);
        } else {
            self.maybe_compact();
        }
    }

    fn retain_path_ne(&mut self, path: &Path) {
        self.jobs.retain(|source, _| source.path != path);
        self.maybe_compact();
    }

    fn enqueue_lifo(&mut self, source: Source, request: Request) {
        let merged = match self.jobs.get(&source) {
            Some(existing) => combine_requests(existing.request, request),
            None => request,
        };
        self.next_gen = self.next_gen.wrapping_add(1);
        let generation = self.next_gen;
        self.jobs.insert(
            source.clone(),
            PendingEntry {
                request: merged,
                generation,
                low_priority: false,
            },
        );
        if is_metadata_only(merged) {
            self.metadata_only.push((generation, source));
        } else {
            self.high.push((generation, source));
        }
        self.maybe_compact();
    }

    fn enqueue_low_priority(&mut self, source: Source, request: Request) {
        if let Some(existing) = self.jobs.get(&source).copied() {
            let merged = combine_requests(existing.request, request);
            if !existing.low_priority {
                self.enqueue_lifo(source, merged);
                return;
            }
            self.next_gen = self.next_gen.wrapping_add(1);
            let generation = self.next_gen;
            self.jobs.insert(
                source.clone(),
                PendingEntry {
                    request: merged,
                    generation,
                    low_priority: true,
                },
            );
            self.low.push_back((generation, source));
            self.maybe_compact();
            return;
        }
        self.next_gen = self.next_gen.wrapping_add(1);
        let generation = self.next_gen;
        self.jobs.insert(
            source.clone(),
            PendingEntry {
                request,
                generation,
                low_priority: true,
            },
        );
        self.low.push_back((generation, source));
        self.maybe_compact();
    }

    fn pop_metadata_only(&mut self) -> Option<PendingJob> {
        while let Some((generation, source)) = self.metadata_only.pop() {
            if self
                .jobs
                .get(&source)
                .is_some_and(|entry| entry.generation == generation)
            {
                let entry = self
                    .jobs
                    .remove(&source)
                    .expect("generation match guarantees pending job presence");
                return Some(PendingJob {
                    source,
                    request: entry.request,
                });
            }
        }
        None
    }

    fn pop_any(&mut self) -> Option<PendingJob> {
        if let Some(job) = self.pop_metadata_only() {
            return Some(job);
        }
        while let Some((generation, source)) = self.high.pop() {
            if self
                .jobs
                .get(&source)
                .is_some_and(|entry| entry.generation == generation)
            {
                let entry = self
                    .jobs
                    .remove(&source)
                    .expect("generation match guarantees pending job presence");
                return Some(PendingJob {
                    source,
                    request: entry.request,
                });
            }
        }
        while let Some((generation, source)) = self.low.pop_front() {
            if self
                .jobs
                .get(&source)
                .is_some_and(|entry| entry.generation == generation)
            {
                let entry = self
                    .jobs
                    .remove(&source)
                    .expect("generation match guarantees pending job presence");
                return Some(PendingJob {
                    source,
                    request: entry.request,
                });
            }
        }
        None
    }

    fn maybe_compact(&mut self) {
        let limit = self.jobs.len().max(COMPACT_MIN_LEN) * COMPACT_FACTOR;
        if self.metadata_only.len() > limit {
            self.metadata_only.retain(|(generation, source)| {
                self.jobs
                    .get(source)
                    .is_some_and(|entry| entry.generation == *generation)
            });
        }
        if self.high.len() > limit {
            self.high.retain(|(generation, source)| {
                self.jobs
                    .get(source)
                    .is_some_and(|entry| entry.generation == *generation)
            });
        }
        if self.low.len() > limit {
            self.low.retain(|(generation, source)| {
                self.jobs
                    .get(source)
                    .is_some_and(|entry| entry.generation == *generation)
            });
        }
    }
}

struct RunningJob {
    id: u64,
    request: Request,
    cancel: CancellationToken,
}

#[derive(Clone)]
struct Subscriber {
    id: u64,
    request: Request,
    trigger: ArcTrigger,
}

enum MetadataOutcome {
    State(State<Metadata>),
    TransientFailure(Arc<str>),
}

enum EncodedThumbnail {
    NotRequested,
    Available(Vec<u8>),
    Unavailable,
    TooLarge,
    Failed { message: Arc<str>, transient: bool },
}

struct WorkerOutcome {
    metadata: MetadataOutcome,
    thumbnail: EncodedThumbnail,
}

enum DispatchOutcome {
    Completed(WorkerOutcome),
    Cancelled,
    Unavailable(task_manager::Error),
}

struct OutcomeFollowUp {
    retry_metadata: bool,
    retry_thumbnail: bool,
}

struct Contents {
    fonts: Arc<crate::service::fonts::SystemFonts>,
    options: Options,
    parent_scope: Option<Scope>,
    task_owner: Option<TaskOwner>,
    owner: Option<Owner>,
    meta_trigger: ArcTrigger,
    thumb_trigger: ArcTrigger,
    subscribers: HashMap<Source, Vec<Subscriber>>,
    entries: HashMap<Source, CacheEntry>,
    lru: VecDeque<(u64, Source)>,
    lru_clock: u64,
    pending: PendingQueue,
    running: HashMap<Source, RunningJob>,
    tasks: HashMap<Source, Task>,
    bytes: usize,
    generation: u64,
    next_run_id: u64,
    next_sub_id: u64,
    retired: bool,
}

impl Contents {
    fn new(options: Options, scope: Option<Scope>, owner: Option<Owner>) -> Self {
        let task_owner = scope.as_ref().map(|s| s.named_child("File previews"));
        Self {
            fonts: Gds::try_current()
                .map(|gds| gds.fonts())
                .unwrap_or_default(),
            options,
            parent_scope: scope,
            task_owner,
            owner,
            meta_trigger: ArcTrigger::new(),
            thumb_trigger: ArcTrigger::new(),
            subscribers: HashMap::new(),
            entries: HashMap::new(),
            lru: VecDeque::new(),
            lru_clock: 0,
            pending: PendingQueue::default(),
            running: HashMap::new(),
            tasks: HashMap::new(),
            bytes: 0,
            generation: 0,
            next_run_id: 0,
            next_sub_id: 0,
            retired: false,
        }
    }

    fn reset_entries_and_tasks(
        &mut self,
        recreate_owner: bool,
    ) -> (Vec<ArcTrigger>, Vec<Task>, Option<TaskOwner>) {
        self.generation = self.generation.saturating_add(1);
        self.pending.clear();
        self.entries.clear();
        self.lru.clear();
        self.bytes = 0;

        for (_, job) in self.running.drain() {
            job.cancel.cancel();
        }
        let tasks: Vec<Task> = self.tasks.drain().map(|(_, task)| task).collect();
        let next_owner = recreate_owner
            .then(|| {
                self.parent_scope
                    .as_ref()
                    .map(|scope| scope.named_child("File previews"))
            })
            .flatten();
        let previous_owner = std::mem::replace(&mut self.task_owner, next_owner);
        (self.all_triggers(), tasks, previous_owner)
    }

    fn is_pinned(&self, source: &Source) -> bool {
        self.running.contains_key(source) || self.subscribers.contains_key(source)
    }

    fn has_thumbnail_watcher(&self, source: &Source) -> bool {
        self.subscribers
            .get(source)
            .is_some_and(|subs| subs.iter().any(|sub| sub.request.thumbnail()))
    }

    fn touch_lru(&mut self, source: &Source) {
        let Some(entry) = self.entries.get_mut(source) else {
            return;
        };
        self.lru_clock = self.lru_clock.wrapping_add(1);
        let seq = self.lru_clock;
        entry.lru_seq = seq;
        self.lru.push_back((seq, source.clone()));
        let limit = self.entries.len().max(COMPACT_MIN_LEN) * COMPACT_FACTOR;
        if self.lru.len() > limit {
            self.lru.retain(|(recorded, key)| {
                self.entries
                    .get(key)
                    .is_some_and(|existing| existing.lru_seq == *recorded)
            });
        }
    }

    /// Evicts oldest unpinned entries (including unstarted unwatched pending jobs)
    /// in amortized O(1) time per insertion so rapid scrolling never exceeds `capacity`.
    ///
    /// Pinned tokens (currently running jobs or actively subscribed on-screen views)
    /// are dropped from the eviction queue while pinned and re-inserted via `touch_lru`
    /// as soon as they finish running or unmount.
    fn trim(&mut self, protect: Option<&Source>) {
        let mut protected_token: Option<(u64, Source)> = None;
        while self.entries.len() > self.options.capacity || self.bytes > self.options.byte_budget {
            let Some((seq, key)) = self.lru.pop_front() else {
                break;
            };
            let is_current = self
                .entries
                .get(&key)
                .is_some_and(|entry| entry.lru_seq == seq);
            if !is_current {
                continue;
            }
            if protect.is_some_and(|p| p == &key) {
                protected_token = Some((seq, key));
                continue;
            }
            if self.is_pinned(&key) {
                continue;
            }
            if let Some(removed) = self.entries.remove(&key) {
                self.bytes = self.bytes.saturating_sub(removed.bytes);
            }
            let _ = self.pending.remove(&key);
        }
        if let Some(token) = protected_token {
            self.lru.push_back(token);
        }
    }

    fn triggers_for_source(
        &self,
        source: &Source,
        metadata: bool,
        thumbnail: bool,
    ) -> Vec<ArcTrigger> {
        let mut out = Vec::new();
        if let Some(subs) = self.subscribers.get(source) {
            for sub in subs {
                if (metadata && sub.request.metadata()) || (thumbnail && sub.request.thumbnail()) {
                    out.push(sub.trigger.clone());
                }
            }
        }
        if metadata {
            out.push(self.meta_trigger.clone());
        }
        if thumbnail {
            out.push(self.thumb_trigger.clone());
        }
        out
    }

    fn all_triggers(&self) -> Vec<ArcTrigger> {
        let mut out = Vec::with_capacity(self.subscribers.len() + 2);
        for subs in self.subscribers.values() {
            for sub in subs {
                out.push(sub.trigger.clone());
            }
        }
        out.push(self.meta_trigger.clone());
        out.push(self.thumb_trigger.clone());
        out
    }

    fn triggers_for_path(&self, path: &Path) -> Vec<ArcTrigger> {
        let mut out = Vec::new();
        for (source, subs) in &self.subscribers {
            if source.path == path {
                for sub in subs {
                    out.push(sub.trigger.clone());
                }
            }
        }
        out.push(self.meta_trigger.clone());
        out.push(self.thumb_trigger.clone());
        out
    }
}

impl Drop for Contents {
    fn drop(&mut self) {
        self.retired = true;
        let (_, tasks, previous_owner) = self.reset_entries_and_tasks(false);
        self.subscribers.clear();
        for task in tasks {
            task.cancel();
        }
        drop(previous_owner);
    }
}

/// Active reactive subscription for one [`Source`] in [`Cache`].
///
/// Subscribes only to updates for its bound source via a reference-counted [`ArcTrigger`]
/// (zero reactive-arena footprint) and cancels or prunes off-screen thumbnail work when
/// the last live subscriber for that source drops on unmount.
pub struct Subscription {
    inner: Weak<RefCell<Contents>>,
    source: Source,
    request: Request,
    id: u64,
    trigger: ArcTrigger,
}

impl Subscription {
    /// Returns the source bound to this subscription.
    #[must_use]
    pub fn source(&self) -> &Source {
        &self.source
    }

    /// Reads the current [`Snapshot`] for this subscription's source, subscribing the active
    /// reactive observer only to updates for this source and scheduling background work when needed.
    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        self.trigger.track();
        let Some(inner) = self.inner.upgrade() else {
            return Snapshot::default();
        };
        let cache = Cache { inner };
        cache.request_inner(&self.source, self.request, false)
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        let cancel = {
            let Ok(mut contents) = inner.try_borrow_mut() else {
                return;
            };
            if let Some(subs) = contents.subscribers.get_mut(&self.source) {
                subs.retain(|sub| sub.id != self.id);
                if subs.is_empty() {
                    contents.subscribers.remove(&self.source);
                }
            }

            let mut cancel_running: Option<CancellationToken> = None;
            if self.request.thumbnail() && !contents.has_thumbnail_watcher(&self.source) {
                let can_cancel_thumb = contents
                    .entries
                    .get(&self.source)
                    .is_some_and(|entry| !entry.unwatched_thumb_requested);
                if can_cancel_thumb {
                    contents.pending.strip_thumbnail(&self.source);
                    if let Some(job) = contents.running.get(&self.source)
                        && !job.request.metadata()
                    {
                        // Keep the running slot occupied until the worker finishes reaping its
                        // child process so rapid scrolling never over-spawns external helpers.
                        cancel_running = Some(job.cancel.clone());
                    }
                    let is_running = contents.running.contains_key(&self.source);
                    let is_pending = contents.pending.contains(&self.source);
                    let should_remove = if let Some(entry) = contents.entries.get_mut(&self.source)
                    {
                        if matches!(entry.snapshot.thumbnail, State::Loading) && !is_running {
                            entry.snapshot.thumbnail = State::NotRequested;
                        }
                        entry.is_empty() && !is_running && !is_pending
                    } else {
                        false
                    };
                    if should_remove && let Some(removed) = contents.entries.remove(&self.source) {
                        contents.bytes = contents.bytes.saturating_sub(removed.bytes);
                    }
                }
            }

            if !contents.is_pinned(&self.source) && contents.entries.contains_key(&self.source) {
                contents.touch_lru(&self.source);
                contents.trim(None);
            }
            cancel_running
        };
        if let Some(token) = cancel {
            token.cancel();
        }
    }
}

/// Reactive inspection and thumbnail cache backed by a bounded off-thread worker pool.
#[derive(Clone)]
pub struct Cache {
    inner: Rc<RefCell<Contents>>,
}

impl Default for Cache {
    fn default() -> Self {
        let owner = is_ui_thread().then(Owner::current).flatten();
        Self {
            inner: Rc::new(RefCell::new(Contents::new(Options::default(), None, owner))),
        }
    }
}

impl Cache {
    /// Creates a cache configured with `options`.
    #[must_use]
    pub fn new(options: Options) -> Self {
        let owner = is_ui_thread().then(Owner::current).flatten();
        Self {
            inner: Rc::new(RefCell::new(Contents::new(options, None, owner))),
        }
    }

    /// Creates a cache reporting active blocking jobs into task-manager `scope`.
    #[must_use]
    pub fn with_scope(scope: Scope, options: Options) -> Self {
        let owner = is_ui_thread().then(Owner::current).flatten();
        Self {
            inner: Rc::new(RefCell::new(Contents::new(options, Some(scope), owner))),
        }
    }

    /// Returns the currently active cache options.
    #[must_use]
    pub fn options(&self) -> Options {
        self.inner.borrow().options.clone()
    }

    /// Returns whether external FreeDesktop thumbnailers are active on this cache.
    #[must_use]
    pub fn has_external_thumbnailers(&self) -> bool {
        self.inner
            .borrow()
            .options
            .inspection
            .external_thumbnailers
            .is_some()
    }

    /// Updates cache options, trims excess cached entries, and schedules queued jobs if needed.
    pub fn set_options(&self, options: Options) {
        let (triggers, retired) = {
            let mut contents = self.inner.borrow_mut();
            if contents.retired {
                return;
            }
            contents.options = options;
            contents.trim(None);
            (contents.all_triggers(), contents.retired)
        };
        Self::notify_all(triggers);
        if !retired {
            Self::pump_inner(&self.inner);
        }
    }

    /// Replaces cache options in-place, cancelling in-flight work, clearing stale entries and
    /// queued jobs, and notifying active subscriptions/triggers without replacing the cache.
    pub fn reconfigure(&self, options: Options) {
        let (triggers, cancelled_tasks, previous_owner) = {
            let mut contents = self.inner.borrow_mut();
            if contents.retired {
                return;
            }
            contents.options = options;
            contents.reset_entries_and_tasks(true)
        };
        for task in cancelled_tasks {
            task.cancel();
        }
        drop(previous_owner);
        Self::notify_all(triggers);
    }

    /// Permanently retires this cache instance, cancelling all active work, invalidating active
    /// subscriptions, and preventing future scheduling even if handles remain alive during teardown.
    pub fn retire(&self) {
        let (triggers, cancelled_tasks, previous_owner) = {
            let mut contents = self.inner.borrow_mut();
            if contents.retired {
                return;
            }
            contents.retired = true;
            let result = contents.reset_entries_and_tasks(false);
            contents.subscribers.clear();
            result
        };
        for task in cancelled_tasks {
            task.cancel();
        }
        drop(previous_owner);
        Self::notify_all(triggers);
    }

    /// Creates a per-source reactive [`Subscription`] that notifies only when `source` updates
    /// and cancels/prunes off-screen thumbnail work when dropped.
    #[must_use]
    pub fn subscribe(&self, source: Source, request: Request) -> Subscription {
        let trigger = ArcTrigger::new();
        let id = {
            let mut contents = self.inner.borrow_mut();
            let id = contents.next_sub_id;
            contents.next_sub_id = id.wrapping_add(1);
            if !contents.retired {
                contents
                    .subscribers
                    .entry(source.clone())
                    .or_default()
                    .push(Subscriber {
                        id,
                        request,
                        trigger: trigger.clone(),
                    });
            }
            id
        };
        Subscription {
            inner: Rc::downgrade(&self.inner),
            source,
            request,
            id,
            trigger,
        }
    }

    /// Returns a cached snapshot for `source` without enqueueing new inspection work.
    #[must_use]
    pub fn peek(&self, source: &Source) -> Option<Snapshot> {
        let (meta_trigger, thumb_trigger, snap) = {
            let mut contents = self.inner.borrow_mut();
            let snap = contents
                .entries
                .get(source)
                .map(|entry| entry.snapshot.clone());
            if snap.is_some() {
                contents.touch_lru(source);
            }
            (
                contents.meta_trigger.clone(),
                contents.thumb_trigger.clone(),
                snap,
            )
        };
        meta_trigger.track();
        thumb_trigger.track();
        snap
    }

    /// Returns whether `source` can produce a thumbnail via built-in decoders or active external
    /// thumbnailers configured on this cache.
    #[must_use]
    pub fn supports_thumbnail(&self, source: &Source) -> bool {
        source.supports_thumbnail(&self.inner.borrow().options.inspection)
    }

    /// Returns the reactive snapshot for `(source, request)`, scheduling background inspection when
    /// any requested field has not yet been fetched.
    #[must_use]
    pub fn snapshot(&self, source: &Source, request: Request) -> Snapshot {
        self.request(source, request)
    }

    /// Requests inspection/thumbnail fields for `source` and returns its reactive [`Snapshot`].
    #[must_use]
    pub fn request(&self, source: &Source, request: Request) -> Snapshot {
        let (meta_trigger, thumb_trigger) = {
            let contents = self.inner.borrow();
            (
                request.metadata().then(|| contents.meta_trigger.clone()),
                request.thumbnail().then(|| contents.thumb_trigger.clone()),
            )
        };
        if let Some(trigger) = meta_trigger {
            trigger.track();
        }
        if let Some(trigger) = thumb_trigger {
            trigger.track();
        }
        self.request_inner(source, request, true)
    }

    fn request_inner(&self, source: &Source, request: Request, mark_unwatched: bool) -> Snapshot {
        let (snapshot, need_pump) = {
            let mut contents = self.inner.borrow_mut();
            if contents.retired {
                return Snapshot::default();
            }
            if contents.options.capacity == 0 || contents.options.workers == 0 {
                let existing = contents
                    .entries
                    .get(source)
                    .map(|entry| entry.snapshot.clone())
                    .unwrap_or_default();
                return existing;
            }

            let now = Instant::now();
            let existing = contents.entries.get(source);
            let mut next_snapshot = existing
                .map(|entry| entry.snapshot.clone())
                .unwrap_or_default();
            let retry_meta = request.metadata()
                && matches!(next_snapshot.metadata, State::Failed(_))
                && existing
                    .and_then(|entry| entry.meta_retry_after)
                    .is_some_and(|after| now >= after);
            let retry_thumb = request.thumbnail()
                && matches!(next_snapshot.thumbnail, State::Failed(_))
                && existing
                    .and_then(|entry| entry.thumb_retry_after)
                    .is_some_and(|after| now >= after);
            let missing_meta = (request.metadata()
                && matches!(next_snapshot.metadata, State::NotRequested))
                || retry_meta;
            let mut missing_thumb = (request.thumbnail()
                && matches!(next_snapshot.thumbnail, State::NotRequested))
                || retry_thumb;

            if !source.supports_thumbnail(&contents.options.inspection) && missing_thumb {
                next_snapshot.thumbnail = State::Unavailable;
                missing_thumb = false;
            }

            let pending_request = combine_missing_request(missing_meta, missing_thumb);
            if let Some(needed) = pending_request {
                if missing_meta {
                    next_snapshot.metadata = State::Loading;
                }
                if missing_thumb {
                    next_snapshot.thumbnail = State::Loading;
                }
                let entry = contents.entries.entry(source.clone()).or_default();
                entry.snapshot = next_snapshot.clone();
                if mark_unwatched && missing_thumb {
                    entry.unwatched_thumb_requested = true;
                }
                if retry_meta {
                    entry.meta_retry_after = None;
                }
                if retry_thumb {
                    entry.thumb_retry_after = None;
                }
                contents.touch_lru(source);
                contents.trim(Some(source));

                if !contents.running.contains_key(source) {
                    contents.pending.enqueue_lifo(source.clone(), needed);
                }
                (next_snapshot, true)
            } else {
                if mark_unwatched
                    && request.thumbnail()
                    && let Some(entry) = contents.entries.get_mut(source)
                {
                    entry.unwatched_thumb_requested = true;
                }
                if contents.entries.contains_key(source) {
                    contents.touch_lru(source);
                }
                (next_snapshot, false)
            }
        };

        if need_pump {
            Self::pump_inner(&self.inner);
        }
        snapshot
    }

    /// Invalidates all cached entries for `path`.
    pub fn invalidate(&self, path: &Path) {
        let (triggers, cancelled_tasks, retired) = {
            let mut contents = self.inner.borrow_mut();
            contents.pending.retain_path_ne(path);

            let matching_keys: Vec<Source> = contents
                .entries
                .keys()
                .filter(|key| key.path == path)
                .cloned()
                .collect();
            for key in &matching_keys {
                if let Some(entry) = contents.entries.remove(key) {
                    contents.bytes = contents.bytes.saturating_sub(entry.bytes);
                }
            }

            let mut tasks = Vec::new();
            let running_keys: Vec<Source> = contents
                .running
                .keys()
                .filter(|key| key.path == path)
                .cloned()
                .collect();
            for key in running_keys {
                if let Some(job) = contents.running.remove(&key) {
                    job.cancel.cancel();
                }
                if let Some(task) = contents.tasks.remove(&key) {
                    tasks.push(task);
                }
            }

            (contents.triggers_for_path(path), tasks, contents.retired)
        };
        let had_cancelled = !cancelled_tasks.is_empty();
        for task in cancelled_tasks {
            task.cancel();
        }
        Self::notify_all(triggers);
        if had_cancelled && !retired {
            Self::pump_inner(&self.inner);
        }
    }

    /// Resets all cached failed snapshots so visible consumers retry them on next read.
    pub fn retry_failed(&self) {
        self.retry_failed_matching(|_| true);
    }

    /// Resets cached failed snapshots for direct children of `dir` so visible consumers retry them.
    pub fn retry_failed_in(&self, dir: &Path) {
        self.retry_failed_matching(|source| source.path.parent() == Some(dir));
    }

    fn retry_failed_matching(&self, predicate: impl Fn(&Source) -> bool) {
        let triggers = {
            let mut contents = self.inner.borrow_mut();
            let mut changed_meta = false;
            let mut changed_thumb = false;
            let mut empty_keys = Vec::new();
            let mut changed_sources = Vec::new();

            let candidates: Vec<Source> = contents
                .entries
                .keys()
                .filter(|source| predicate(source) && !contents.running.contains_key(*source))
                .cloned()
                .collect();

            for source in candidates {
                let is_pending = contents.pending.contains(&source);
                let Some(entry) = contents.entries.get_mut(&source) else {
                    continue;
                };
                let mut entry_meta = false;
                let mut entry_thumb = false;
                if matches!(entry.snapshot.thumbnail, State::Failed(_)) {
                    entry.snapshot.thumbnail = State::NotRequested;
                    entry.transient_thumb_retries = 0;
                    entry.thumb_retry_after = None;
                    entry_thumb = true;
                }
                if matches!(entry.snapshot.metadata, State::Failed(_)) {
                    entry.snapshot.metadata = State::NotRequested;
                    entry.transient_meta_retries = 0;
                    entry.meta_retry_after = None;
                    entry_meta = true;
                }
                if entry_meta || entry_thumb {
                    changed_meta |= entry_meta;
                    changed_thumb |= entry_thumb;
                    changed_sources.push((source.clone(), entry_meta, entry_thumb));
                    if entry.is_empty() && !is_pending {
                        empty_keys.push(source);
                    }
                }
            }

            for key in &empty_keys {
                if let Some(removed) = contents.entries.remove(key) {
                    contents.bytes = contents.bytes.saturating_sub(removed.bytes);
                }
            }

            if changed_meta || changed_thumb {
                let mut out = Vec::new();
                for (source, meta, thumb) in &changed_sources {
                    if let Some(subs) = contents.subscribers.get(source) {
                        for sub in subs {
                            if (*meta && sub.request.metadata())
                                || (*thumb && sub.request.thumbnail())
                            {
                                out.push(sub.trigger.clone());
                            }
                        }
                    }
                }
                if changed_meta {
                    out.push(contents.meta_trigger.clone());
                }
                if changed_thumb {
                    out.push(contents.thumb_trigger.clone());
                }
                out
            } else {
                Vec::new()
            }
        };
        Self::notify_all(triggers);
    }

    /// Clears all cached entries and cancels in-flight background work.
    pub fn clear(&self) {
        let (triggers, cancelled_tasks, previous_owner) = {
            let mut contents = self.inner.borrow_mut();
            let recreate_owner = !contents.retired;
            contents.reset_entries_and_tasks(recreate_owner)
        };
        for task in cancelled_tasks {
            task.cancel();
        }
        drop(previous_owner);
        Self::notify_all(triggers);
    }

    /// Number of entries currently resident in the cache.
    #[must_use]
    pub fn entry_count(&self) -> usize {
        self.inner.borrow().entries.len()
    }

    /// Total encoded thumbnail byte footprint held in the cache.
    #[must_use]
    pub fn byte_usage(&self) -> usize {
        self.inner.borrow().bytes
    }

    /// Number of queued jobs waiting for a worker slot.
    #[must_use]
    pub fn pending_count(&self) -> usize {
        self.inner.borrow().pending.len()
    }

    /// Number of jobs currently executing on worker threads.
    #[must_use]
    pub fn running_count(&self) -> usize {
        self.inner.borrow().running.len()
    }

    fn notify_all(triggers: Vec<ArcTrigger>) {
        for trigger in triggers {
            trigger.notify();
        }
    }

    fn pump_inner(inner: &Rc<RefCell<Contents>>) {
        struct RunningGuard {
            inner: Weak<RefCell<Contents>>,
            key: Option<Source>,
            run_id: u64,
            cancel: CancellationToken,
        }
        impl Drop for RunningGuard {
            fn drop(&mut self) {
                let Some(key) = self.key.take() else {
                    return;
                };
                self.cancel.cancel();
                if let Some(inner) = self.inner.upgrade()
                    && let Ok(mut contents) = inner.try_borrow_mut()
                    && contents
                        .running
                        .get(&key)
                        .is_some_and(|job| job.id == self.run_id)
                {
                    contents.running.remove(&key);
                    let _ = contents.tasks.remove(&key);
                    if let Some(entry) = contents.entries.get_mut(&key) {
                        if matches!(entry.snapshot.metadata, State::Loading) {
                            entry.snapshot.metadata = State::NotRequested;
                        }
                        if matches!(entry.snapshot.thumbnail, State::Loading) {
                            entry.snapshot.thumbnail = State::NotRequested;
                        }
                    }
                    if !contents.is_pinned(&key) && contents.entries.contains_key(&key) {
                        contents.touch_lru(&key);
                    }
                }
            }
        }

        loop {
            let next = {
                let mut contents = inner.borrow_mut();
                if contents.owner.is_none() && is_ui_thread() {
                    contents.owner = Owner::current();
                }
                if contents.retired
                    || contents.options.workers == 0
                    || contents.options.capacity == 0
                {
                    None
                } else {
                    let running_meta_only = contents
                        .running
                        .values()
                        .filter(|job| is_metadata_only(job.request))
                        .count();
                    let next_job = if contents.running.len() < contents.options.workers {
                        contents.pending.pop_any()
                    } else if running_meta_only == 0 {
                        // Reserve one fast header-probe slot for pure metadata inspection so the
                        // Details panel stays responsive even when external thumbnailers saturate
                        // all preview workers.
                        contents.pending.pop_metadata_only()
                    } else {
                        None
                    };
                    if let Some(job) = next_job {
                        let scope = if let Some(task_owner) = contents.task_owner.as_ref() {
                            Some((**task_owner).clone())
                        } else {
                            let parent = contents.parent_scope.clone().or_else(|| {
                                let make_scope = || {
                                    Gds::try_current()
                                        .map(|gds| gds.tasks().owner_scope("File previews"))
                                };
                                match &contents.owner {
                                    Some(owner) => owner.with(make_scope),
                                    None => make_scope(),
                                }
                            });
                            if let Some(parent) = parent {
                                let child = parent.named_child("File previews");
                                let child_scope = (*child).clone();
                                contents.parent_scope = Some(parent);
                                contents.task_owner = Some(child);
                                Some(child_scope)
                            } else {
                                None
                            }
                        };

                        let run_id = contents.next_run_id;
                        contents.next_run_id = contents.next_run_id.wrapping_add(1);
                        let token = scope
                            .as_ref()
                            .map_or_else(CancellationToken::new, |s| s.token().child_token());
                        contents.running.insert(
                            job.source.clone(),
                            RunningJob {
                                id: run_id,
                                request: job.request,
                                cancel: token.clone(),
                            },
                        );
                        Some((
                            job,
                            run_id,
                            token,
                            contents.options.inspection.clone(),
                            scope,
                            contents.owner.clone(),
                            contents.generation,
                        ))
                    } else {
                        None
                    }
                }
            };

            let Some((job, run_id, cancel, inspection_opts, scope, owner_opt, job_gen)) = next
            else {
                break;
            };

            let key = job.source.clone();
            let running_key = job.source.clone();
            let worker_source = job.source;
            let worker_request = job.request;
            let worker_cancel = cancel.clone();
            let weak_inner: Weak<RefCell<Contents>> = Rc::downgrade(inner);

            let fonts = inner.borrow().fonts.clone();
            let spawn_job = move || {
                spawn_local(async move {
                    let mut guard = RunningGuard {
                        inner: Weak::clone(&weak_inner),
                        key: Some(key.clone()),
                        run_id,
                        cancel: worker_cancel.clone(),
                    };

                    let outcome = run_blocking_inspection(
                        fonts,
                        scope,
                        worker_source,
                        worker_request,
                        inspection_opts,
                        worker_cancel,
                    )
                    .await;

                    guard.key = None;

                    let Some(inner) = weak_inner.upgrade() else {
                        return;
                    };

                    let (triggers, should_pump) = {
                        let mut contents = inner.borrow_mut();
                        let is_current = contents
                            .running
                            .get(&key)
                            .is_some_and(|job| job.id == run_id);
                        if is_current {
                            contents.running.remove(&key);
                            let removed_task = contents.tasks.remove(&key);
                            drop(removed_task);
                        }

                        let cancelled_or_stale = !is_current
                            || cancel.is_cancelled()
                            || contents.retired
                            || contents.generation != job_gen
                            || contents.options.capacity == 0
                            || matches!(outcome, DispatchOutcome::Cancelled);

                        if cancelled_or_stale {
                            let mut wake_subscribers = Vec::new();
                            let active_gen = !contents.retired
                                && contents.generation == job_gen
                                && contents.options.capacity > 0;
                            if is_current && active_gen {
                                let sub_wants_meta =
                                    contents.subscribers.get(&key).is_some_and(|subs| {
                                        subs.iter().any(|sub| sub.request.metadata())
                                    });
                                let sub_wants_thumb = contents.has_thumbnail_watcher(&key);
                                let is_pending = contents.pending.contains(&key);
                                let mut follow_up: Option<Request> = None;
                                let mut had_entry = false;
                                let should_remove = if let Some(entry) =
                                    contents.entries.get_mut(&key)
                                {
                                    had_entry = true;
                                    let mut still_meta = false;
                                    if matches!(entry.snapshot.metadata, State::Loading) {
                                        if !worker_request.metadata() || sub_wants_meta {
                                            still_meta = true;
                                        } else {
                                            entry.snapshot.metadata = State::NotRequested;
                                        }
                                    }
                                    let mut still_thumb = false;
                                    if matches!(entry.snapshot.thumbnail, State::Loading) {
                                        if !worker_request.thumbnail()
                                            || sub_wants_thumb
                                            || entry.unwatched_thumb_requested
                                        {
                                            still_thumb = true;
                                        } else {
                                            entry.snapshot.thumbnail = State::NotRequested;
                                        }
                                    }
                                    follow_up = combine_missing_request(still_meta, still_thumb);
                                    follow_up.is_none() && entry.is_empty() && !is_pending
                                } else {
                                    false
                                };
                                if let Some(req) = follow_up {
                                    // A live subscriber scrolled back or another field (e.g. Details
                                    // metadata) arrived while this cancelled job was reaping; re-enqueue
                                    // immediately without tearing down Loading state.
                                    contents.pending.enqueue_lifo(key.clone(), req);
                                } else if should_remove
                                    && let Some(removed) = contents.entries.remove(&key)
                                {
                                    contents.bytes = contents.bytes.saturating_sub(removed.bytes);
                                } else if !contents.is_pinned(&key)
                                    && contents.entries.contains_key(&key)
                                {
                                    contents.touch_lru(&key);
                                    contents.trim(None);
                                }
                                if !had_entry && let Some(subs) = contents.subscribers.get(&key) {
                                    for sub in subs {
                                        wake_subscribers.push(sub.trigger.clone());
                                    }
                                }
                            }
                            (wake_subscribers, active_gen)
                        } else {
                            match outcome {
                                DispatchOutcome::Completed(outcome) => {
                                    let retries =
                                        apply_outcome(&mut contents, &key, worker_request, outcome);
                                    if let Some(retry_req) = combine_missing_request(
                                        retries.retry_metadata,
                                        retries.retry_thumbnail,
                                    ) {
                                        contents
                                            .pending
                                            .enqueue_low_priority(key.clone(), retry_req);
                                    }
                                    if let Some(entry) = contents.entries.get(&key) {
                                        let still_meta =
                                            matches!(entry.snapshot.metadata, State::Loading)
                                                && !retries.retry_metadata;
                                        let still_thumb =
                                            matches!(entry.snapshot.thumbnail, State::Loading)
                                                && !retries.retry_thumbnail;
                                        if let Some(follow_up) =
                                            combine_missing_request(still_meta, still_thumb)
                                        {
                                            contents.pending.enqueue_lifo(key.clone(), follow_up);
                                        }
                                    }
                                    contents.trim(Some(&key));
                                    let triggers = contents.triggers_for_source(
                                        &key,
                                        worker_request.metadata(),
                                        worker_request.thumbnail(),
                                    );
                                    (triggers, !contents.retired)
                                }
                                DispatchOutcome::Unavailable(error) => {
                                    tracing::warn!(
                                        %error,
                                        path = %key.path.display(),
                                        "failed to schedule file inspection job"
                                    );
                                    let message: Arc<str> = Arc::from(error.to_string());
                                    let mut released_bytes = 0usize;
                                    if let Some(entry) = contents.entries.get_mut(&key) {
                                        if worker_request.metadata()
                                            && matches!(entry.snapshot.metadata, State::Loading)
                                        {
                                            entry.snapshot.metadata =
                                                State::Failed(Arc::clone(&message));
                                        }
                                        if worker_request.thumbnail()
                                            && matches!(entry.snapshot.thumbnail, State::Loading)
                                        {
                                            entry.snapshot.thumbnail = State::Failed(message);
                                            entry.unwatched_thumb_requested = false;
                                            released_bytes = std::mem::take(&mut entry.bytes);
                                        }
                                    }
                                    contents.bytes = contents.bytes.saturating_sub(released_bytes);
                                    if !contents.is_pinned(&key)
                                        && contents.entries.contains_key(&key)
                                    {
                                        contents.touch_lru(&key);
                                        contents.trim(None);
                                    }
                                    let triggers = contents.triggers_for_source(
                                        &key,
                                        worker_request.metadata(),
                                        worker_request.thumbnail(),
                                    );
                                    (triggers, !contents.retired)
                                }
                                DispatchOutcome::Cancelled => {
                                    unreachable!("cancelled outcome handled above")
                                }
                            }
                        }
                    };

                    Self::notify_all(triggers);
                    if should_pump {
                        Self::pump_inner(&inner);
                    }
                })
            };

            let task = match &owner_opt {
                Some(owner) => owner.with(spawn_job),
                None => spawn_job(),
            };

            let previous_task = {
                let mut contents = inner.borrow_mut();
                if contents
                    .running
                    .get(&running_key)
                    .is_some_and(|job| job.id == run_id)
                {
                    contents.tasks.insert(running_key, task)
                } else {
                    Some(task)
                }
            };
            drop(previous_task);
        }
    }
}

async fn run_blocking_inspection(
    fonts: Arc<crate::service::fonts::SystemFonts>,
    scope: Option<Scope>,
    source: Source,
    request: Request,
    options: crate::service::file_inspection::Options,
    cancel: CancellationToken,
) -> DispatchOutcome {
    let Some(scope) = scope else {
        return DispatchOutcome::Unavailable(task_manager::Error::NoExecutor);
    };
    let worker_cancel = cancel.clone();
    match scope
        .spawn_blocking_named("File preview", move || {
            fonts.scope(|| inspect_off_thread(&source, request, options, &worker_cancel))
        })
        .await
    {
        Ok(outcome) => DispatchOutcome::Completed(outcome),
        Err(task_manager::Error::Closed(_)) => DispatchOutcome::Cancelled,
        Err(error) => {
            if cancel.is_cancelled() {
                DispatchOutcome::Cancelled
            } else {
                DispatchOutcome::Unavailable(error)
            }
        }
    }
}

fn is_metadata_only(request: Request) -> bool {
    request.metadata() && !request.thumbnail()
}

fn combine_missing_request(meta: bool, thumb: bool) -> Option<Request> {
    match (meta, thumb) {
        (true, true) => Some(Request::Both),
        (true, false) => Some(Request::Metadata),
        (false, true) => Some(Request::Thumbnail),
        (false, false) => None,
    }
}

fn combine_requests(a: Request, b: Request) -> Request {
    match (a.metadata() || b.metadata(), a.thumbnail() || b.thumbnail()) {
        (true, true) => Request::Both,
        (true, false) => Request::Metadata,
        (false, true) | (false, false) => Request::Thumbnail,
    }
}

fn is_transient_error(error: &Error) -> bool {
    matches!(error, Error::ExternalTimeout | Error::Io(_))
}

fn encode_thumbnail_png(thumbnail: &Thumbnail) -> Result<Vec<u8>, String> {
    let rgba = thumbnail.as_rgba();
    let mut encoded = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut encoded, CompressionType::Fast, FilterType::Sub);
    encoder
        .write_image(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|err| err.to_string())?;
    Ok(encoded)
}

fn inspect_off_thread(
    source: &Source,
    request: Request,
    options: crate::service::file_inspection::Options,
    cancel: &CancellationToken,
) -> WorkerOutcome {
    let inspection = source.load_cancellable_with_options(request, options, cancel);
    let metadata = match inspection.metadata {
        Field::NotRequested => MetadataOutcome::State(State::NotRequested),
        Field::Available(meta) => MetadataOutcome::State(State::Ready(Arc::new(meta))),
        Field::Unavailable => MetadataOutcome::State(State::Unavailable),
        Field::Failed(Error::TooLarge) => MetadataOutcome::State(State::TooLarge),
        Field::Failed(err) if is_transient_error(&err) => {
            MetadataOutcome::TransientFailure(Arc::from(err.to_string()))
        }
        Field::Failed(err) => MetadataOutcome::State(State::Failed(Arc::from(err.to_string()))),
    };
    let thumbnail = match inspection.thumbnail {
        Field::NotRequested => EncodedThumbnail::NotRequested,
        Field::Available(thumb) => match encode_thumbnail_png(&thumb) {
            Ok(bytes) => EncodedThumbnail::Available(bytes),
            Err(err) => EncodedThumbnail::Failed {
                message: Arc::from(err),
                transient: false,
            },
        },
        Field::Unavailable => EncodedThumbnail::Unavailable,
        Field::Failed(Error::TooLarge) => EncodedThumbnail::TooLarge,
        Field::Failed(err) => EncodedThumbnail::Failed {
            transient: is_transient_error(&err),
            message: Arc::from(err.to_string()),
        },
    };
    WorkerOutcome {
        metadata,
        thumbnail,
    }
}

fn apply_outcome(
    contents: &mut Contents,
    key: &Source,
    request: Request,
    outcome: WorkerOutcome,
) -> OutcomeFollowUp {
    let mut follow_up = OutcomeFollowUp {
        retry_metadata: false,
        retry_thumbnail: false,
    };
    let (old_bytes, next_bytes) = {
        let entry = contents.entries.entry(key.clone()).or_default();
        let old_bytes = entry.bytes;

        if request.metadata() {
            match outcome.metadata {
                MetadataOutcome::TransientFailure(message) => {
                    if entry.transient_meta_retries < MAX_TRANSIENT_RETRIES {
                        entry.transient_meta_retries += 1;
                        entry.meta_retry_after = None;
                        entry.snapshot.metadata = State::Loading;
                        follow_up.retry_metadata = true;
                    } else {
                        entry.snapshot.metadata = State::Failed(message);
                        entry.meta_retry_after = Some(Instant::now() + TRANSIENT_RETRY_COOLDOWN);
                    }
                }
                MetadataOutcome::State(state) => {
                    entry.transient_meta_retries = 0;
                    entry.meta_retry_after = None;
                    entry.snapshot.metadata = state;
                }
            }
        }
        if request.thumbnail() {
            match outcome.thumbnail {
                EncodedThumbnail::NotRequested => {
                    entry.snapshot.thumbnail = State::NotRequested;
                    entry.unwatched_thumb_requested = false;
                    entry.transient_thumb_retries = 0;
                    entry.thumb_retry_after = None;
                    entry.bytes = 0;
                }
                EncodedThumbnail::Available(png_bytes) => {
                    let size = png_bytes.len();
                    let registered = ImageBytes::new(png_bytes);
                    entry.snapshot.thumbnail = State::Ready(Arc::new(registered));
                    entry.unwatched_thumb_requested = false;
                    entry.transient_thumb_retries = 0;
                    entry.thumb_retry_after = None;
                    entry.bytes = size;
                }
                EncodedThumbnail::Unavailable => {
                    entry.snapshot.thumbnail = State::Unavailable;
                    entry.unwatched_thumb_requested = false;
                    entry.transient_thumb_retries = 0;
                    entry.thumb_retry_after = None;
                    entry.bytes = 0;
                }
                EncodedThumbnail::TooLarge => {
                    entry.snapshot.thumbnail = State::TooLarge;
                    entry.unwatched_thumb_requested = false;
                    entry.transient_thumb_retries = 0;
                    entry.thumb_retry_after = None;
                    entry.bytes = 0;
                }
                EncodedThumbnail::Failed { message, transient } => {
                    if transient && entry.transient_thumb_retries < MAX_TRANSIENT_RETRIES {
                        entry.transient_thumb_retries += 1;
                        entry.thumb_retry_after = None;
                        entry.snapshot.thumbnail = State::Loading;
                        follow_up.retry_thumbnail = true;
                    } else {
                        entry.snapshot.thumbnail = State::Failed(message);
                        entry.unwatched_thumb_requested = false;
                        entry.thumb_retry_after =
                            transient.then(|| Instant::now() + TRANSIENT_RETRY_COOLDOWN);
                    }
                    entry.bytes = 0;
                }
            }
        }
        (old_bytes, entry.bytes)
    };

    contents.bytes = contents
        .bytes
        .saturating_sub(old_bytes)
        .saturating_add(next_bytes);
    contents.touch_lru(key);
    follow_up
}
