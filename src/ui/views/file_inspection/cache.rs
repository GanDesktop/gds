//! Reactive LRU inspection cache, per-source subscriptions, and worker-pool coordinator.

mod pool;
mod store;
mod subscribers;

use std::cell::RefCell;
use std::path::Path;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Instant;

use tokio_util::sync::CancellationToken;
use zgui::reactive::{ArcTrigger, Owner, is_ui_thread, prelude::*, spawn_local};
use zgui_image::ImageBytes;

use crate::app::Gds;
use crate::service::file_inspection::{Request, Source};
use crate::service::task_manager::{self, Scope};

use pool::{DispatchSlot, OwnerReset, PoolTeardown, RunningPool, StartedJob};
use store::LruStore;
use subscribers::{SubscriberMap, SubscriptionToken};

use super::queue::{PendingJob, PendingQueue, combine_missing_request};
use super::worker::{
    DispatchOutcome, EncodedThumbnail, MetadataOutcome, OutcomeFollowUp, WorkerOutcome,
    run_blocking_inspection,
};
use super::{MAX_TRANSIENT_RETRIES, Options, Snapshot, State, TRANSIENT_RETRY_COOLDOWN};

struct QueuedDispatch {
    job: PendingJob,
    started: StartedJob,
    inspection_opts: crate::service::file_inspection::Options,
}

#[must_use]
struct ResetTeardown {
    triggers: Vec<ArcTrigger>,
    pool: PoolTeardown,
}

struct SettleResult {
    triggers: Vec<ArcTrigger>,
    should_pump: bool,
}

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
            && contents.pool.finish(&key, self.run_id)
        {
            if let Some(mut entry) = contents.store.get_mut(&key) {
                let inner = entry.entry_mut();
                if matches!(inner.snapshot.metadata, State::Loading) {
                    inner.snapshot.metadata = State::NotRequested;
                }
                if matches!(inner.snapshot.thumbnail, State::Loading) {
                    inner.snapshot.thumbnail = State::NotRequested;
                }
            }
            if !contents.is_pinned(&key) && contents.store.contains(&key) {
                contents.store.touch_lru(&key);
            }
        }
    }
}

struct Contents {
    fonts: Arc<crate::service::fonts::SystemFonts>,
    options: Options,
    store: LruStore,
    subscribers: SubscriberMap,
    pending: PendingQueue,
    pool: RunningPool,
    retired: bool,
}

impl Contents {
    fn new(options: Options, scope: Option<Scope>, owner: Option<Owner>) -> Self {
        Self {
            fonts: Gds::try_current()
                .map(|gds| gds.fonts())
                .unwrap_or_default(),
            options,
            store: LruStore::default(),
            subscribers: SubscriberMap::new(),
            pending: PendingQueue::default(),
            pool: RunningPool::new(scope, owner),
            retired: false,
        }
    }

    fn reset_entries_and_tasks(&mut self, owner_reset: OwnerReset) -> ResetTeardown {
        self.pending.clear();
        self.store.clear();
        let pool = self.pool.reset(owner_reset);
        ResetTeardown {
            triggers: self.subscribers.all_triggers(),
            pool,
        }
    }

    fn is_pinned(&self, source: &Source) -> bool {
        self.pool.is_running(source) || self.subscribers.is_watched(source)
    }

    fn trim(&mut self, protect: Option<&Source>) {
        let pool = &self.pool;
        let subscribers = &self.subscribers;
        let pending = &mut self.pending;
        self.store.trim(
            self.options.capacity,
            self.options.byte_budget,
            protect,
            |source| pool.is_running(source) || subscribers.is_watched(source),
            |source| {
                let _ = pending.remove(source);
            },
        );
    }

    fn touch_and_trim_if_unpinned(&mut self, source: &Source) {
        if !self.is_pinned(source) && self.store.contains(source) {
            self.store.touch_lru(source);
            self.trim(None);
        }
    }

    fn take_next_dispatch(&mut self) -> Option<QueuedDispatch> {
        self.pool.ensure_ui_owner();
        if self.retired || self.options.workers == 0 || self.options.capacity == 0 {
            return None;
        }

        let job = match self.pool.available_slot(self.options.workers) {
            DispatchSlot::Any => self.pending.pop_any()?,
            DispatchSlot::MetadataOnly => self.pending.pop_metadata_only()?,
            DispatchSlot::Full => return None,
        };

        let started = self.pool.start_job(job.source.clone(), job.request);
        Some(QueuedDispatch {
            job,
            started,
            inspection_opts: self.options.inspection.clone(),
        })
    }

    fn settle_cancelled_job(
        &mut self,
        key: &Source,
        worker_request: Request,
        is_current: bool,
        job_gen: u64,
    ) -> SettleResult {
        let active_gen =
            !self.retired && self.pool.is_generation(job_gen) && self.options.capacity > 0;
        let mut wake_subscribers = Vec::new();
        if is_current && active_gen {
            let sub_wants_meta = self.subscribers.has_metadata_watcher(key);
            let sub_wants_thumb = self.subscribers.has_thumbnail_watcher(key);
            let is_pending = self.pending.contains(key);
            let mut follow_up: Option<Request> = None;
            let mut had_entry = false;
            let should_remove = if let Some(mut entry) = self.store.get_mut(key) {
                let inner = entry.entry_mut();
                had_entry = true;
                let mut still_meta = false;
                if matches!(inner.snapshot.metadata, State::Loading) {
                    if !worker_request.metadata() || sub_wants_meta {
                        still_meta = true;
                    } else {
                        inner.snapshot.metadata = State::NotRequested;
                    }
                }
                let mut still_thumb = false;
                if matches!(inner.snapshot.thumbnail, State::Loading) {
                    if !worker_request.thumbnail()
                        || sub_wants_thumb
                        || inner.unwatched_thumb_requested
                    {
                        still_thumb = true;
                    } else {
                        inner.snapshot.thumbnail = State::NotRequested;
                    }
                }
                follow_up = combine_missing_request(still_meta, still_thumb);
                follow_up.is_none() && inner.is_empty() && !is_pending
            } else {
                false
            };
            if let Some(req) = follow_up {
                // A live subscriber scrolled back or another field (e.g. Details
                // metadata) arrived while this cancelled job was reaping; re-enqueue
                // immediately without tearing down Loading state.
                self.pending.enqueue_lifo(key.clone(), req);
            } else if should_remove {
                self.store.remove(key);
            } else {
                self.touch_and_trim_if_unpinned(key);
            }
            if !had_entry {
                wake_subscribers = self.subscribers.subscriber_triggers_for(key);
            }
        }
        SettleResult {
            triggers: wake_subscribers,
            should_pump: active_gen,
        }
    }

    fn settle_completed_job(
        &mut self,
        key: &Source,
        worker_request: Request,
        outcome: WorkerOutcome,
    ) -> SettleResult {
        let retries = apply_outcome(&mut self.store, key, worker_request, outcome);
        if let Some(retry_req) =
            combine_missing_request(retries.retry_metadata, retries.retry_thumbnail)
        {
            self.pending.enqueue_low_priority(key.clone(), retry_req);
        }
        if let Some(entry) = self.store.get(key) {
            let still_meta =
                matches!(entry.snapshot.metadata, State::Loading) && !retries.retry_metadata;
            let still_thumb =
                matches!(entry.snapshot.thumbnail, State::Loading) && !retries.retry_thumbnail;
            if let Some(follow_up) = combine_missing_request(still_meta, still_thumb) {
                self.pending.enqueue_lifo(key.clone(), follow_up);
            }
        }
        self.trim(Some(key));
        let triggers = self.subscribers.triggers_for_source(key, worker_request);
        SettleResult {
            triggers,
            should_pump: !self.retired,
        }
    }

    fn settle_unavailable_job(
        &mut self,
        key: &Source,
        worker_request: Request,
        error: task_manager::Error,
    ) -> SettleResult {
        tracing::warn!(
            %error,
            path = %key.path.display(),
            "failed to schedule file inspection job"
        );
        let message: Arc<str> = Arc::from(error.to_string());
        if let Some(mut entry) = self.store.get_mut(key) {
            let inner = entry.entry_mut();
            if worker_request.metadata() && matches!(inner.snapshot.metadata, State::Loading) {
                inner.snapshot.metadata = State::Failed(Arc::clone(&message));
            }
            if worker_request.thumbnail() && matches!(inner.snapshot.thumbnail, State::Loading) {
                inner.snapshot.thumbnail = State::Failed(message);
                inner.unwatched_thumb_requested = false;
                entry.set_bytes(0);
            }
        }
        self.touch_and_trim_if_unpinned(key);
        let triggers = self.subscribers.triggers_for_source(key, worker_request);
        SettleResult {
            triggers,
            should_pump: !self.retired,
        }
    }
}

impl Drop for Contents {
    fn drop(&mut self) {
        self.retired = true;
        let teardown = self.reset_entries_and_tasks(OwnerReset::Drop);
        self.subscribers.clear();
        teardown.pool.finish();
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
            let unwatched = contents.subscribers.unsubscribe(&self.source, self.id);

            let mut cancel_running: Option<CancellationToken> = None;
            if self.request.thumbnail()
                && (unwatched || !contents.subscribers.has_thumbnail_watcher(&self.source))
            {
                let can_cancel_thumb = contents
                    .store
                    .get(&self.source)
                    .is_some_and(|entry| !entry.unwatched_thumb_requested);
                if can_cancel_thumb {
                    contents.pending.strip_thumbnail(&self.source);
                    cancel_running = contents.pool.thumbnail_only_cancel_token(&self.source);
                    let is_running = contents.pool.is_running(&self.source);
                    let is_pending = contents.pending.contains(&self.source);
                    let should_remove =
                        if let Some(mut entry) = contents.store.get_mut(&self.source) {
                            let inner = entry.entry_mut();
                            if matches!(inner.snapshot.thumbnail, State::Loading) && !is_running {
                                inner.snapshot.thumbnail = State::NotRequested;
                            }
                            inner.is_empty() && !is_running && !is_pending
                        } else {
                            false
                        };
                    if should_remove {
                        contents.store.remove(&self.source);
                    }
                }
            }

            if unwatched
                && !contents.pool.is_running(&self.source)
                && contents.store.contains(&self.source)
            {
                contents.store.touch_lru(&self.source);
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
        let triggers = {
            let mut contents = self.inner.borrow_mut();
            if contents.retired {
                return;
            }
            contents.options = options;
            contents.trim(None);
            contents.subscribers.all_triggers()
        };
        Self::notify_all(triggers);
        Self::pump_inner(&self.inner);
    }

    /// Replaces cache options in-place, cancelling in-flight work, clearing stale entries and
    /// queued jobs, and notifying active subscriptions/triggers without replacing the cache.
    pub fn reconfigure(&self, options: Options) {
        let teardown = {
            let mut contents = self.inner.borrow_mut();
            if contents.retired {
                return;
            }
            contents.options = options;
            contents.reset_entries_and_tasks(OwnerReset::Recreate)
        };
        teardown.pool.finish();
        Self::notify_all(teardown.triggers);
    }

    /// Permanently retires this cache instance, cancelling all active work, invalidating active
    /// subscriptions, and preventing future scheduling even if handles remain alive during teardown.
    pub fn retire(&self) {
        let teardown = {
            let mut contents = self.inner.borrow_mut();
            if contents.retired {
                return;
            }
            contents.retired = true;
            let teardown = contents.reset_entries_and_tasks(OwnerReset::Drop);
            contents.subscribers.clear();
            teardown
        };
        teardown.pool.finish();
        Self::notify_all(teardown.triggers);
    }

    /// Creates a per-source reactive [`Subscription`] that notifies only when `source` updates
    /// and cancels/prunes off-screen thumbnail work when dropped.
    #[must_use]
    pub fn subscribe(&self, source: Source, request: Request) -> Subscription {
        let token = {
            let mut contents = self.inner.borrow_mut();
            if contents.retired {
                SubscriptionToken {
                    id: 0,
                    trigger: ArcTrigger::new(),
                }
            } else {
                contents.subscribers.subscribe(source.clone(), request)
            }
        };
        Subscription {
            inner: Rc::downgrade(&self.inner),
            source,
            request,
            id: token.id,
            trigger: token.trigger,
        }
    }

    /// Returns a cached snapshot for `source` without enqueueing new inspection work.
    #[must_use]
    pub fn peek(&self, source: &Source) -> Option<Snapshot> {
        let snap = {
            let mut contents = self.inner.borrow_mut();
            let snap = contents
                .store
                .get(source)
                .map(|entry| entry.snapshot.clone());
            if snap.is_some() {
                contents.store.touch_lru(source);
            }
            snap
        };
        {
            let contents = self.inner.borrow();
            contents.subscribers.track_metadata();
            contents.subscribers.track_thumbnail();
        }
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
        {
            let contents = self.inner.borrow();
            if request.metadata() {
                contents.subscribers.track_metadata();
            }
            if request.thumbnail() {
                contents.subscribers.track_thumbnail();
            }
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
                return contents
                    .store
                    .get(source)
                    .map(|entry| entry.snapshot.clone())
                    .unwrap_or_default();
            }

            let now = Instant::now();
            let existing = contents.store.get(source);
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
                {
                    let mut entry = contents.store.get_or_insert_mut(source);
                    let inner = entry.entry_mut();
                    inner.snapshot = next_snapshot.clone();
                    if mark_unwatched && missing_thumb {
                        inner.unwatched_thumb_requested = true;
                    }
                    if retry_meta {
                        inner.meta_retry_after = None;
                    }
                    if retry_thumb {
                        inner.thumb_retry_after = None;
                    }
                }
                contents.store.touch_lru(source);
                contents.trim(Some(source));

                if !contents.pool.is_running(source) {
                    contents.pending.enqueue_lifo(source.clone(), needed);
                }
                (next_snapshot, true)
            } else {
                if mark_unwatched
                    && request.thumbnail()
                    && let Some(mut entry) = contents.store.get_mut(source)
                {
                    entry.entry_mut().unwatched_thumb_requested = true;
                }
                if contents.store.contains(source) {
                    contents.store.touch_lru(source);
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
            contents.store.remove_path(path);
            let tasks = contents.pool.cancel_path(path);
            (
                contents.subscribers.triggers_for_path(path),
                tasks,
                contents.retired,
            )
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
            let mut empty_keys = Vec::new();
            let mut changed_sources = Vec::new();

            let candidates: Vec<Source> = contents
                .store
                .keys()
                .filter(|&source| predicate(source) && !contents.pool.is_running(source))
                .cloned()
                .collect();

            for source in candidates {
                let is_pending = contents.pending.contains(&source);
                let Some(mut entry) = contents.store.get_mut(&source) else {
                    continue;
                };
                let inner = entry.entry_mut();
                let mut entry_meta = false;
                let mut entry_thumb = false;
                if matches!(inner.snapshot.thumbnail, State::Failed(_)) {
                    inner.snapshot.thumbnail = State::NotRequested;
                    inner.transient_thumb_retries = 0;
                    inner.thumb_retry_after = None;
                    entry_thumb = true;
                }
                if matches!(inner.snapshot.metadata, State::Failed(_)) {
                    inner.snapshot.metadata = State::NotRequested;
                    inner.transient_meta_retries = 0;
                    inner.meta_retry_after = None;
                    entry_meta = true;
                }
                if let Some(changed) = combine_missing_request(entry_meta, entry_thumb) {
                    changed_sources.push((source.clone(), changed));
                    if inner.is_empty() && !is_pending {
                        empty_keys.push(source);
                    }
                }
            }

            for key in &empty_keys {
                contents.store.remove(key);
            }

            contents.subscribers.triggers_for_changes(&changed_sources)
        };
        Self::notify_all(triggers);
    }

    /// Clears all cached entries and cancels in-flight background work.
    pub fn clear(&self) {
        let teardown = {
            let mut contents = self.inner.borrow_mut();
            let owner_reset = if contents.retired {
                OwnerReset::Drop
            } else {
                OwnerReset::Recreate
            };
            contents.reset_entries_and_tasks(owner_reset)
        };
        teardown.pool.finish();
        Self::notify_all(teardown.triggers);
    }

    /// Number of entries currently resident in the cache.
    #[must_use]
    pub fn entry_count(&self) -> usize {
        self.inner.borrow().store.len()
    }

    /// Total encoded thumbnail byte footprint held in the cache.
    #[must_use]
    pub fn byte_usage(&self) -> usize {
        self.inner.borrow().store.bytes()
    }

    /// Number of queued jobs waiting for a worker slot.
    #[must_use]
    pub fn pending_count(&self) -> usize {
        self.inner.borrow().pending.len()
    }

    /// Number of jobs currently executing on worker threads.
    #[must_use]
    pub fn running_count(&self) -> usize {
        self.inner.borrow().pool.len()
    }

    fn notify_all(triggers: Vec<ArcTrigger>) {
        for trigger in triggers {
            trigger.notify();
        }
    }

    fn finish_job(
        inner: &Rc<RefCell<Contents>>,
        key: &Source,
        run_id: u64,
        worker_request: Request,
        cancel: &CancellationToken,
        job_gen: u64,
        outcome: DispatchOutcome,
    ) {
        let result = {
            let mut contents = inner.borrow_mut();
            let is_current = contents.pool.finish(key, run_id);

            let stale = !is_current
                || cancel.is_cancelled()
                || contents.retired
                || !contents.pool.is_generation(job_gen)
                || contents.options.capacity == 0;

            match outcome {
                DispatchOutcome::Completed(outcome) if !stale => {
                    contents.settle_completed_job(key, worker_request, outcome)
                }
                DispatchOutcome::Unavailable(error) if !stale => {
                    contents.settle_unavailable_job(key, worker_request, error)
                }
                _ => contents.settle_cancelled_job(key, worker_request, is_current, job_gen),
            }
        };

        Self::notify_all(result.triggers);
        if result.should_pump {
            Self::pump_inner(inner);
        }
    }

    fn pump_inner(inner: &Rc<RefCell<Contents>>) {
        loop {
            let Some(dispatch) = inner.borrow_mut().take_next_dispatch() else {
                break;
            };

            let QueuedDispatch {
                job,
                started:
                    StartedJob {
                        run_id,
                        cancel,
                        scope,
                        owner,
                        generation: job_gen,
                    },
                inspection_opts,
            } = dispatch;

            let key = job.source.clone();
            let running_key = job.source.clone();
            let worker_source = job.source;
            let worker_request = job.request;
            let worker_cancel = cancel.clone();
            let weak_inner = Rc::downgrade(inner);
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
                    Self::finish_job(
                        &inner,
                        &key,
                        run_id,
                        worker_request,
                        &cancel,
                        job_gen,
                        outcome,
                    );
                })
            };

            let task = match &owner {
                Some(owner) => owner.with(spawn_job),
                None => spawn_job(),
            };

            let previous_task = {
                let mut contents = inner.borrow_mut();
                contents.pool.attach_task(running_key, run_id, task)
            };
            drop(previous_task);
        }
    }
}

fn apply_outcome(
    store: &mut LruStore,
    key: &Source,
    request: Request,
    outcome: WorkerOutcome,
) -> OutcomeFollowUp {
    let mut follow_up = OutcomeFollowUp {
        retry_metadata: false,
        retry_thumbnail: false,
    };
    {
        let mut entry = store.get_or_insert_mut(key);

        if request.metadata() {
            let inner = entry.entry_mut();
            match outcome.metadata {
                MetadataOutcome::TransientFailure(message) => {
                    if inner.transient_meta_retries < MAX_TRANSIENT_RETRIES {
                        inner.transient_meta_retries += 1;
                        inner.meta_retry_after = None;
                        inner.snapshot.metadata = State::Loading;
                        follow_up.retry_metadata = true;
                    } else {
                        inner.snapshot.metadata = State::Failed(message);
                        inner.meta_retry_after = Some(Instant::now() + TRANSIENT_RETRY_COOLDOWN);
                    }
                }
                MetadataOutcome::State(state) => {
                    inner.transient_meta_retries = 0;
                    inner.meta_retry_after = None;
                    inner.snapshot.metadata = state;
                }
            }
        }
        if request.thumbnail() {
            match outcome.thumbnail {
                EncodedThumbnail::NotRequested => {
                    let inner = entry.entry_mut();
                    inner.snapshot.thumbnail = State::NotRequested;
                    inner.unwatched_thumb_requested = false;
                    inner.transient_thumb_retries = 0;
                    inner.thumb_retry_after = None;
                    entry.set_bytes(0);
                }
                EncodedThumbnail::Available(png_bytes) => {
                    let size = png_bytes.len();
                    let registered = ImageBytes::new(png_bytes);
                    let inner = entry.entry_mut();
                    inner.snapshot.thumbnail = State::Ready(Arc::new(registered));
                    inner.unwatched_thumb_requested = false;
                    inner.transient_thumb_retries = 0;
                    inner.thumb_retry_after = None;
                    entry.set_bytes(size);
                }
                EncodedThumbnail::Unavailable => {
                    let inner = entry.entry_mut();
                    inner.snapshot.thumbnail = State::Unavailable;
                    inner.unwatched_thumb_requested = false;
                    inner.transient_thumb_retries = 0;
                    inner.thumb_retry_after = None;
                    entry.set_bytes(0);
                }
                EncodedThumbnail::TooLarge => {
                    let inner = entry.entry_mut();
                    inner.snapshot.thumbnail = State::TooLarge;
                    inner.unwatched_thumb_requested = false;
                    inner.transient_thumb_retries = 0;
                    inner.thumb_retry_after = None;
                    entry.set_bytes(0);
                }
                EncodedThumbnail::Failed { message, transient } => {
                    let inner = entry.entry_mut();
                    if transient && inner.transient_thumb_retries < MAX_TRANSIENT_RETRIES {
                        inner.transient_thumb_retries += 1;
                        inner.thumb_retry_after = None;
                        inner.snapshot.thumbnail = State::Loading;
                        follow_up.retry_thumbnail = true;
                    } else {
                        inner.snapshot.thumbnail = State::Failed(message);
                        inner.unwatched_thumb_requested = false;
                        inner.thumb_retry_after =
                            transient.then(|| Instant::now() + TRANSIENT_RETRY_COOLDOWN);
                    }
                    entry.set_bytes(0);
                }
            }
        }
    }

    store.touch_lru(key);
    follow_up
}
