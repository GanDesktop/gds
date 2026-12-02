//! Bounded, viewport-prioritized secondary metadata with tab-scoped cancellation.

use std::{
    collections::HashSet,
    ops::Range,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use gds::service::task_manager::Scope as TaskScope;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use zgui::geom::Point;
use zgui::prelude::*;
use zgui::reactive::spawn_local;

use super::super::{
    projection::{
        geometry::{Geometry, Grid, virtual_row_height},
        rows::{self, Rows},
    },
    state::{
        context::Context,
        enrichment::{EnrichQueue, Enrichment, next_worker_id},
        model::{Contents, Row, RowKey, Tab},
    },
};
use crate::{
    entities::file::{
        ViewMode,
        columns::Column,
        directory::{self, EnrichmentNeed, Entry},
        sorting,
    },
    features::pick_files::Projection as PickerProjection,
};

#[cfg(test)]
std::thread_local! {
    static ENRICH_QUEUE_ADMISSIONS: std::cell::RefCell<Vec<(usize, usize)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub(in crate::pages::workspace) fn reset_enrich_queue_admissions() {
    ENRICH_QUEUE_ADMISSIONS.with(|slot| slot.borrow_mut().clear());
}

#[cfg(test)]
pub(in crate::pages::workspace) fn take_enrich_queue_admissions() -> Vec<(usize, usize)> {
    ENRICH_QUEUE_ADMISSIONS.with(|slot| std::mem::take(&mut *slot.borrow_mut()))
}

enum EnrichMessage {
    Batch {
        worker_id: u64,
        revision: u64,
        updates: Vec<Entry>,
        reorder_relevant: bool,
    },
    Done {
        worker_id: u64,
        revision: u64,
        need: EnrichmentNeed,
    },
}

struct EnrichPlan {
    worker_id: u64,
    revision: u64,
    probe_need: EnrichmentNeed,
    covered_need: EnrichmentNeed,
    queue: Arc<Mutex<EnrichQueue>>,
    preferred_locale: Option<&'static str>,
    max_concurrent_batches: usize,
    child_count_limit: u32,
    coalesce_ms: u64,
    reorder_coalesce_ms: u64,
    coalesce_max_updates: usize,
    reorder_relevant: bool,
}

#[derive(Clone, Copy)]
pub(super) struct ProbeConfig {
    pub(super) need: EnrichmentNeed,
    pub(super) child_limit: u32,
    pub(super) preferred_locale: Option<&'static str>,
}

struct CompletedBatch {
    updates: Result<Vec<Entry>, directory::Error>,
    is_viewport: bool,
}

struct BatchSender {
    tx: Option<mpsc::UnboundedSender<CompletedBatch>>,
    is_viewport: bool,
}

impl BatchSender {
    fn new(tx: mpsc::UnboundedSender<CompletedBatch>, is_viewport: bool) -> Self {
        Self {
            tx: Some(tx),
            is_viewport,
        }
    }

    fn send(mut self, updates: Result<Vec<Entry>, directory::Error>) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(CompletedBatch {
                updates,
                is_viewport: self.is_viewport,
            });
        }
    }
}

impl Drop for BatchSender {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(CompletedBatch {
                updates: Err(directory::Error::Cancelled),
                is_viewport: self.is_viewport,
            });
        }
    }
}

struct SlotPool<'a, F> {
    scope: &'a TaskScope,
    queue: &'a Arc<Mutex<EnrichQueue>>,
    probe: ProbeConfig,
    cancel: &'a CancellationToken,
    done_tx: &'a mpsc::UnboundedSender<CompletedBatch>,
    probe_fn: &'a Arc<F>,
    max_concurrent: usize,
}

impl<F> SlotPool<'_, F>
where
    F: Fn(&[Entry], ProbeConfig, &CancellationToken) -> Result<Vec<Entry>, directory::Error>
        + Send
        + Sync
        + 'static,
{
    fn fill(&self, mut in_flight: usize) -> usize {
        while in_flight < self.max_concurrent && !self.cancel.is_cancelled() {
            let next_batch = self
                .queue
                .lock()
                .ok()
                .and_then(|mut guard| guard.pop_batch());
            let Some(batch) = next_batch else {
                break;
            };
            let batch_cancel = self.cancel.clone();
            let probe = self.probe;
            let probe_fn = Arc::clone(self.probe_fn);
            let sender = BatchSender::new(self.done_tx.clone(), batch.is_viewport);
            drop(
                self.scope
                    .spawn_blocking_named("Probe directory entry metadata", move || {
                        let updates = probe_fn(&batch.entries, probe, &batch_cancel);
                        sender.send(updates);
                    }),
            );
            in_flight += 1;
        }
        in_flight
    }
}

async fn run_enrichment_worker<F>(
    plan: EnrichPlan,
    worker_scope: TaskScope,
    cancel: CancellationToken,
    tx: mpsc::UnboundedSender<EnrichMessage>,
    probe_fn: Arc<F>,
) where
    F: Fn(&[Entry], ProbeConfig, &CancellationToken) -> Result<Vec<Entry>, directory::Error>
        + Send
        + Sync
        + 'static,
{
    enum WorkerEvent {
        Cancelled,
        Batch(Option<CompletedBatch>),
        FlushDeadline,
    }

    let max_concurrent = plan.max_concurrent_batches.max(1);
    let max_coalesce = plan.coalesce_max_updates.max(1);
    let coalesce_wait = Duration::from_millis(if plan.reorder_relevant {
        plan.reorder_coalesce_ms
    } else {
        plan.coalesce_ms
    });
    let probe = ProbeConfig {
        need: plan.probe_need,
        child_limit: plan.child_count_limit.max(1),
        preferred_locale: plan.preferred_locale,
    };

    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<CompletedBatch>();
    let pool = SlotPool {
        scope: &worker_scope,
        queue: &plan.queue,
        probe,
        cancel: &cancel,
        done_tx: &done_tx,
        probe_fn: &probe_fn,
        max_concurrent,
    };
    let mut in_flight = pool.fill(0);
    let mut pending_updates: Vec<Entry> = Vec::new();
    let mut coalesce_deadline: Option<tokio::time::Instant> = None;

    while in_flight > 0 || !pending_updates.is_empty() {
        if cancel.is_cancelled() {
            return;
        }
        if in_flight == 0 {
            in_flight = pool.fill(in_flight);
            if in_flight == 0 {
                if !pending_updates.is_empty()
                    && tx
                        .send(EnrichMessage::Batch {
                            worker_id: plan.worker_id,
                            revision: plan.revision,
                            updates: std::mem::take(&mut pending_updates),
                            reorder_relevant: plan.reorder_relevant,
                        })
                        .is_err()
                {
                    return;
                }
                break;
            }
        }

        let event = if let Some(deadline) = coalesce_deadline {
            tokio::select! {
                biased;
                () = cancel.cancelled() => WorkerEvent::Cancelled,
                completed = done_rx.recv() => WorkerEvent::Batch(completed),
                () = tokio::time::sleep_until(deadline) => WorkerEvent::FlushDeadline,
            }
        } else {
            tokio::select! {
                biased;
                () = cancel.cancelled() => WorkerEvent::Cancelled,
                completed = done_rx.recv() => WorkerEvent::Batch(completed),
            }
        };

        let mut flush_now = false;
        match event {
            WorkerEvent::Cancelled => return,
            WorkerEvent::FlushDeadline => {
                coalesce_deadline = None;
                in_flight = pool.fill(in_flight);
                flush_now = true;
            }
            WorkerEvent::Batch(None) => break,
            WorkerEvent::Batch(Some(first)) => {
                let mut next = Some(first);
                while let Some(completed) = next {
                    in_flight = in_flight.saturating_sub(1);
                    if cancel.is_cancelled() {
                        return;
                    }
                    let Ok(batch_updates) = completed.updates else {
                        return;
                    };
                    in_flight = pool.fill(in_flight);
                    if !batch_updates.is_empty() {
                        pending_updates.extend(batch_updates);
                        if completed.is_viewport {
                            flush_now = true;
                        }
                    }
                    if pending_updates.len() >= max_coalesce {
                        flush_now = true;
                        break;
                    }
                    next = done_rx.try_recv().ok();
                }
            }
        }

        if pending_updates.is_empty() {
            coalesce_deadline = None;
            continue;
        }

        if coalesce_wait.is_zero()
            || in_flight == 0
            || pending_updates.len() >= max_coalesce
            || coalesce_deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline)
        {
            flush_now = true;
        }

        if flush_now {
            coalesce_deadline = None;
            if tx
                .send(EnrichMessage::Batch {
                    worker_id: plan.worker_id,
                    revision: plan.revision,
                    updates: std::mem::take(&mut pending_updates),
                    reorder_relevant: plan.reorder_relevant,
                })
                .is_err()
            {
                return;
            }
        } else if coalesce_deadline.is_none() {
            coalesce_deadline = Some(tokio::time::Instant::now() + coalesce_wait);
        }
    }

    if !cancel.is_cancelled() {
        let _ = tx.send(EnrichMessage::Done {
            worker_id: plan.worker_id,
            revision: plan.revision,
            need: plan.covered_need,
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EnrichmentBatchOutcome {
    Stale,
    NoChange,
    Changed,
    Reproject,
}

pub(super) struct EnrichmentBatchApply<'a> {
    pub(super) worker_id: u64,
    pub(super) revision: u64,
    pub(super) updates: &'a [Entry],
    pub(super) reorder_relevant: bool,
    pub(super) picker: Option<&'a PickerProjection>,
    pub(super) viewport_range: Range<usize>,
    pub(super) is_active: bool,
}

pub(super) fn apply_enrichment_batch(
    tab: &mut Tab,
    batch: EnrichmentBatchApply<'_>,
) -> EnrichmentBatchOutcome {
    if !matches!(tab.contents, Contents::Directory)
        || tab.navigation.revision() != batch.revision
        || !tab
            .enrichment
            .as_ref()
            .is_some_and(|active| active.is_running_worker(batch.revision, batch.worker_id))
    {
        return EnrichmentBatchOutcome::Stale;
    }

    let filter_active = !tab.navigation.view().filter.trim().is_empty();
    let sort_key = tab.sort.key;
    let sort_depends_on_metadata = batch.reorder_relevant
        || matches!(
            sort_key,
            sorting::Key::Type | sorting::Key::DetailedType | sorting::Key::Size
        );
    let mut needs_reproject = sort_depends_on_metadata;

    let merged = tab.navigation.mutate_directory(batch.revision, |snapshot| {
        if !needs_reproject {
            for update in batch.updates {
                if let Some(previous) = snapshot.entry_for_path(&update.path) {
                    if previous.label() != update.label()
                        && (sort_key == sorting::Key::Name || filter_active)
                    {
                        needs_reproject = true;
                        break;
                    }
                    if let Some(projection) = batch.picker
                        && projection.keeps(previous) != projection.keeps(update)
                    {
                        needs_reproject = true;
                        break;
                    }
                }
            }
        }
        directory::merge_enriched_in_place(snapshot, batch.updates)
    });

    match merged {
        Some(Some(true)) => {
            if needs_reproject {
                return EnrichmentBatchOutcome::Reproject;
            }
            let mut touched_viewport = false;
            let mut touched_selection = false;
            let selection = &tab.navigation.view().selection;
            for update in batch.updates {
                let key = RowKey::Local(update.path.clone());
                let Some(pos) = tab.backing.position(&key) else {
                    continue;
                };
                let Some(Row::File(slot)) = tab.rows.get_mut(pos) else {
                    continue;
                };
                if *slot == *update {
                    continue;
                }
                *slot = update.clone();
                if batch.viewport_range.contains(&pos) {
                    touched_viewport = true;
                }
                if selection.contains(&key) {
                    touched_selection = true;
                }
            }
            if batch.is_active && (touched_viewport || touched_selection) {
                EnrichmentBatchOutcome::Changed
            } else {
                EnrichmentBatchOutcome::NoChange
            }
        }
        Some(Some(false)) | Some(None) | None => EnrichmentBatchOutcome::NoChange,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EnrichmentDoneOutcome {
    Stale,
    Completed,
    RestartViewport,
}

pub(super) fn apply_enrichment_done(
    tab: &mut Tab,
    worker_id: u64,
    revision: u64,
    need: EnrichmentNeed,
) -> EnrichmentDoneOutcome {
    let Some(active) = tab.enrichment.as_ref() else {
        return EnrichmentDoneOutcome::Stale;
    };
    if tab.navigation.revision() != revision || !active.is_running_worker(revision, worker_id) {
        return EnrichmentDoneOutcome::Stale;
    }
    let had_pending_viewport = active.running_queue_has_pending(revision, worker_id);
    tab.enrichment = Some(Enrichment::Complete { revision, need });
    if had_pending_viewport {
        EnrichmentDoneOutcome::RestartViewport
    } else {
        EnrichmentDoneOutcome::Completed
    }
}

pub(super) fn apply_enrichment_aborted(tab: &mut Tab, worker_id: u64, revision: u64) -> bool {
    if tab.navigation.revision() != revision
        || !tab
            .enrichment
            .as_ref()
            .is_some_and(|active| active.is_running_worker(revision, worker_id))
    {
        return false;
    }
    tab.enrichment = None;
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EnrichmentStartPlan {
    CompleteEmpty(EnrichmentNeed),
    ReuseRunning {
        prioritize_viewport: bool,
        need: EnrichmentNeed,
    },
    AlreadyCovered,
    Start {
        queue_need: EnrichmentNeed,
        covered_need: EnrichmentNeed,
        completed: Option<EnrichmentNeed>,
    },
}

pub(super) fn plan_enrichment(
    revision: u64,
    snapshot: &directory::DirectorySnapshot,
    priority_paths: &[PathBuf],
    base_need: EnrichmentNeed,
    existing: Option<&Enrichment>,
    viewport_only: bool,
) -> EnrichmentStartPlan {
    if base_need.is_empty() {
        return EnrichmentStartPlan::CompleteEmpty(base_need);
    }
    let viewport_needs_probe = priority_paths.iter().any(|path| {
        snapshot
            .entry_for_path(path)
            .is_some_and(|entry| entry.needs_enrichment(base_need))
    });
    let prev_running = existing.and_then(|enrichment| match enrichment {
        Enrichment::Running {
            revision: current,
            need,
            completed,
            ..
        } if *current == revision => Some((*need, *completed)),
        _ => None,
    });
    let prev_complete = existing.and_then(|enrichment| match enrichment {
        Enrichment::Complete {
            revision: current,
            need,
        } if *current == revision => Some(*need),
        _ => None,
    });

    if let Some((running_need, completed)) = prev_running {
        if base_need.is_satisfied_by(running_need) {
            return EnrichmentStartPlan::ReuseRunning {
                prioritize_viewport: viewport_needs_probe,
                need: running_need,
            };
        }
        let mut queue_need = base_need;
        if viewport_only {
            queue_need.budget = directory::ProbeBudget::Bounded(0);
        } else if let Some(done) = completed
            && base_need.dimensions_satisfied_by(done)
            && let (directory::ProbeBudget::Bounded(target), directory::ProbeBudget::Bounded(spent)) =
                (base_need.budget, done.budget)
        {
            queue_need.budget = directory::ProbeBudget::Bounded(target.saturating_sub(spent));
        }
        let covered_need = match completed {
            Some(done) => base_need.union(done),
            None => base_need,
        };
        return EnrichmentStartPlan::Start {
            queue_need,
            covered_need,
            completed,
        };
    }

    if let Some(done) = prev_complete {
        if base_need.is_satisfied_by(done) {
            if !viewport_needs_probe {
                return EnrichmentStartPlan::AlreadyCovered;
            }
            return EnrichmentStartPlan::Start {
                queue_need: EnrichmentNeed {
                    budget: directory::ProbeBudget::Bounded(0),
                    ..base_need
                },
                covered_need: base_need.union(done),
                completed: Some(done),
            };
        }
        let mut queue_need = base_need;
        if viewport_only {
            queue_need.budget = directory::ProbeBudget::Bounded(0);
        } else if base_need.dimensions_satisfied_by(done)
            && let (directory::ProbeBudget::Bounded(target), directory::ProbeBudget::Bounded(spent)) =
                (base_need.budget, done.budget)
        {
            queue_need.budget = directory::ProbeBudget::Bounded(target.saturating_sub(spent));
        }
        return EnrichmentStartPlan::Start {
            queue_need,
            covered_need: base_need.union(done),
            completed: Some(done),
        };
    }

    let mut queue_need = base_need;
    if viewport_only {
        queue_need.budget = directory::ProbeBudget::Bounded(0);
    }
    EnrichmentStartPlan::Start {
        queue_need,
        covered_need: if viewport_only { queue_need } else { base_need },
        completed: None,
    }
}

pub(in crate::pages::workspace) struct EnrichmentRunner<'a>(pub &'a Context);

impl EnrichmentRunner<'_> {
    pub(in crate::pages::workspace) fn enrich_directory(&self, id: u64) {
        self.preload_mime_descriptions(id);
        let initial_scroll = self.current_scroll_top_css(id);
        self.start_enrichment(id, initial_scroll, false);
    }

    fn preload_mime_descriptions(&self, id: u64) {
        let details_open = self.0.chrome().details.get_untracked();
        let (generation, missing) = {
            let state = self.0.0.state.borrow();
            let Some(tab) = state.tabs.iter().find(|tab| tab.id == id) else {
                return;
            };
            if !matches!(tab.contents, Contents::Directory) {
                return;
            }
            let needs_descriptions = (tab.mode == ViewMode::List
                && tab.columns.contains(Column::DetailedType))
                || tab.sort.key == sorting::Key::DetailedType
                || details_open;
            if !needs_descriptions {
                return;
            }
            let Some(entries) = tab.navigation.directory_entries() else {
                return;
            };
            let mut seen = HashSet::new();
            let Some(first) = entries.first() else { return };
            let generation = first.mime_generation.clone();
            let missing: Vec<Arc<str>> = entries
                .iter()
                .filter_map(|entry| entry.details.display_content()?.mime.as_ref())
                .filter(|mime| {
                    !generation.descriptions().is_cached(mime) && seen.insert(Arc::clone(mime))
                })
                .cloned()
                .collect();
            (generation, missing)
        };
        if missing.is_empty() {
            return;
        }
        let weak = self.0.downgrade();
        let task = self
            .0
            .services()
            .tasks
            .spawn_blocking_named("Load MIME descriptions", move || {
                generation.descriptions().preload_many(missing)
            });
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let Ok(true) = task.await else {
                    return;
                };
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                let sort_by_detailed_type = ctx.read_untracked(|state| {
                    state
                        .tabs
                        .iter()
                        .find(|tab| tab.id == id)
                        .is_some_and(|tab| tab.sort.key == sorting::Key::DetailedType)
                });
                if sort_by_detailed_type {
                    rows::invalidate_sort_cache(&ctx, id);
                    Rows(&ctx).reproject(id);
                } else {
                    ctx.changed();
                }
            }));
        });
    }

    pub(in crate::pages::workspace) fn viewport_changed(
        &self,
        position: Point<zgui::geom::CssPx, zgui::geom::Css>,
    ) {
        let top = position.y.0.max(0.0);
        let geometry = Geometry(self.0);
        let grid = geometry.grid_geometry_untracked();
        let scale = self.0.focus().list.scale().max(1.0);
        let viewport_h = self.viewport_height_css();
        let details_open = self.0.chrome().details.get_untracked();
        let files_prefs = self.0.services().preferences.snapshot().files;
        let probe_budget = files_prefs.probe_budget;
        let content_probing = files_prefs.enrichment.content_probing;
        let child_count_limit = files_prefs.enrichment.child_count_limit;
        enum Action {
            None,
            StartViewportOnly(u64),
            StartFull(u64),
        }
        let action = {
            let mut state = self.0.0.state.borrow_mut();
            let has_picker_filter = state
                .picker
                .as_ref()
                .is_some_and(|picker| picker.projection().narrows());
            let tab = state.tab_mut();
            tab.navigation.view_mut().scroll = top;
            if !matches!(tab.contents, Contents::Directory) || tab.navigation.is_loading() {
                return;
            }
            let row_h = geometry.row_height_for(tab.mode);
            let revision = tab.navigation.revision();
            let visible = viewport_entries_from(tab, &grid, scale, row_h, viewport_h, top);
            if visible.is_empty() {
                return;
            }
            let (need, _) = enrichment_need_of(
                tab,
                EnrichmentContext {
                    probe_budget,
                    content_probing,
                    child_count_limit,
                    details_open,
                    has_picker_filter,
                },
            );
            if need.is_empty() {
                return;
            }
            match tab.enrichment.as_ref() {
                Some(Enrichment::Running {
                    revision: current,
                    need: covered,
                    queue,
                    ..
                }) if *current == revision && need.is_satisfied_by(*covered) => {
                    if let Ok(mut queue) = queue.lock() {
                        queue.prioritize_viewport(&visible, *covered);
                    }
                    Action::None
                }
                Some(Enrichment::Running { .. }) => Action::StartFull(tab.id),
                Some(Enrichment::Complete {
                    revision: current,
                    need: covered,
                }) if *current == revision && need.is_satisfied_by(*covered) => {
                    if visible.iter().any(|entry| entry.needs_enrichment(need)) {
                        Action::StartViewportOnly(tab.id)
                    } else {
                        Action::None
                    }
                }
                _ => Action::StartFull(tab.id),
            }
        };
        match action {
            Action::None => {}
            Action::StartViewportOnly(id) => self.start_enrichment(id, top, true),
            Action::StartFull(id) => self.start_enrichment(id, top, false),
        }
    }

    fn current_scroll_top_css(&self, id: u64) -> f32 {
        if self.0.is_active_tab(id) {
            let scale = self.0.focus().list.scale().max(1.0);
            let offset = self.0.focus().list.scroll_offset().y.0 / scale;
            if offset > 0.0 {
                return offset;
            }
        }
        self.0.read_untracked(|state| {
            state
                .tabs
                .by_id(id)
                .map_or(0.0, |tab| tab.navigation.view().scroll.max(0.0))
        })
    }

    fn viewport_height_css(&self) -> f32 {
        let scale = self.0.focus().list.scale().max(1.0);
        (self.0.focus().list.scroll_position().scrollport.height.0 / scale).max(400.0)
    }

    fn start_enrichment(&self, id: u64, scroll_top_css: f32, viewport_only: bool) {
        let geometry = Geometry(self.0);
        let grid = geometry.grid_geometry_untracked();
        let scale = self.0.focus().list.scale().max(1.0);
        let viewport_h = self.viewport_height_css();
        let details_open = self.0.chrome().details.get_untracked();
        let files_prefs = self.0.services().preferences.snapshot().files;
        let probe_budget = files_prefs.probe_budget;
        let prefs = files_prefs.enrichment;
        let (plan, work_scope, cancel) = {
            let mut state = self.0.0.state.borrow_mut();
            let has_picker_filter = state
                .picker
                .as_ref()
                .is_some_and(|picker| picker.projection().narrows());
            let Some(tab) = state.tab_by_id(id) else {
                return;
            };
            if !matches!(tab.contents, Contents::Directory) || tab.navigation.is_loading() {
                tab.enrichment = None;
                return;
            }
            let Some((revision, snapshot)) = tab.navigation.directory_revision_snapshot() else {
                tab.enrichment = None;
                return;
            };
            let row_h = geometry.row_height_for(tab.mode);
            let (base_need, sort_depends_on_metadata) = enrichment_need_of(
                tab,
                EnrichmentContext {
                    probe_budget,
                    content_probing: prefs.content_probing,
                    child_count_limit: prefs.child_count_limit,
                    details_open,
                    has_picker_filter,
                },
            );
            let visible =
                viewport_entries_from(tab, &grid, scale, row_h, viewport_h, scroll_top_css);
            let priority_paths: Vec<PathBuf> =
                visible.iter().map(|entry| entry.path.clone()).collect();
            let (queue_need, covered_need, completed) = match plan_enrichment(
                revision,
                &snapshot,
                &priority_paths,
                base_need,
                tab.enrichment.as_ref(),
                viewport_only,
            ) {
                EnrichmentStartPlan::CompleteEmpty(empty) => {
                    tab.enrichment = Some(Enrichment::Complete {
                        revision,
                        need: empty,
                    });
                    return;
                }
                EnrichmentStartPlan::ReuseRunning {
                    prioritize_viewport,
                    need,
                } => {
                    if let Some(Enrichment::Running { queue, .. }) = tab.enrichment.as_ref()
                        && let Ok(mut guard) = queue.lock()
                    {
                        guard.set_limits(prefs.priority_limit, prefs.batch_size);
                        if prioritize_viewport {
                            guard.prioritize_viewport(&visible, need);
                        }
                    }
                    return;
                }
                EnrichmentStartPlan::AlreadyCovered => return,
                EnrichmentStartPlan::Start {
                    queue_need,
                    covered_need,
                    completed,
                } => (queue_need, covered_need, completed),
            };
            let queue = EnrichQueue::new(
                &snapshot,
                &priority_paths,
                queue_need,
                prefs.priority_limit,
                prefs.batch_size,
            );
            if queue.is_empty() {
                tab.enrichment = Some(Enrichment::Complete {
                    revision,
                    need: covered_need,
                });
                return;
            }
            #[cfg(test)]
            ENRICH_QUEUE_ADMISSIONS.with(|slot| slot.borrow_mut().push(queue.counts()));
            let work = self
                .0
                .services()
                .tasks
                .named_child("Enrich directory metadata");
            let work_scope = (*work).clone();
            let cancel = work.token();
            let worker_id = next_worker_id();
            let queue = Arc::new(Mutex::new(queue));
            let preferred_locale =
                gds::app::Gds::try_current().map(|gds| gds.i18n().language().locale());
            let plan = EnrichPlan {
                worker_id,
                revision,
                probe_need: queue_need,
                covered_need,
                queue: Arc::clone(&queue),
                preferred_locale,
                max_concurrent_batches: prefs.max_concurrent_batches,
                child_count_limit: prefs.child_count_limit,
                coalesce_ms: prefs.coalesce_ms,
                reorder_coalesce_ms: prefs.reorder_coalesce_ms,
                coalesce_max_updates: prefs.coalesce_max_updates,
                reorder_relevant: sort_depends_on_metadata || has_picker_filter,
            };
            tab.enrichment = Some(Enrichment::Running {
                worker_id,
                revision,
                need: covered_need,
                completed,
                _work: work,
                queue,
            });
            (plan, work_scope, cancel)
        };

        let expected_worker_id = plan.worker_id;
        let expected_revision = plan.revision;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let worker_scope = work_scope.clone();
        let probe_fn = Arc::new(
            |entries: &[Entry], probe: ProbeConfig, cancel: &CancellationToken| {
                directory::probe_batch_with_limit(
                    entries,
                    probe.need,
                    probe.child_limit,
                    probe.preferred_locale,
                    cancel,
                )
            },
        );
        drop(work_scope.spawn_named(
            "Directory metadata enrichment",
            run_enrichment_worker(plan, worker_scope, cancel, tx, probe_fn),
        ));

        let weak = self.0.downgrade();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let mut received_done = false;
                while let Some(msg) = rx.recv().await {
                    let Some(ctx) = weak.upgrade() else {
                        break;
                    };
                    match msg {
                        EnrichMessage::Batch {
                            worker_id,
                            revision,
                            updates,
                            reorder_relevant,
                        } => {
                            let geometry = Geometry(&ctx);
                            let grid = geometry.grid_geometry_untracked();
                            let scale = ctx.focus().list.scale().max(1.0);
                            let runner = EnrichmentRunner(&ctx);
                            let viewport_h = runner.viewport_height_css();
                            let scroll_top_css = runner.current_scroll_top_css(id);
                            let outcome = {
                                let mut state = ctx.0.state.borrow_mut();
                                let is_active = state.tab().id == id;
                                let picker_projection =
                                    state.picker.as_ref().map(|picker| picker.projection());
                                let Some(tab) = state.tab_by_id(id) else {
                                    break;
                                };
                                let row_h = geometry.row_height_for(tab.mode);
                                let viewport_range = viewport_row_range(
                                    tab,
                                    &grid,
                                    scale,
                                    row_h,
                                    viewport_h,
                                    scroll_top_css,
                                );
                                apply_enrichment_batch(
                                    tab,
                                    EnrichmentBatchApply {
                                        worker_id,
                                        revision,
                                        updates: &updates,
                                        reorder_relevant,
                                        picker: picker_projection.as_ref(),
                                        viewport_range,
                                        is_active,
                                    },
                                )
                            };
                            match outcome {
                                EnrichmentBatchOutcome::Stale => break,
                                EnrichmentBatchOutcome::Reproject => {
                                    rows::invalidate_sort_cache(&ctx, id);
                                    Rows(&ctx).reproject(id);
                                }
                                EnrichmentBatchOutcome::Changed => ctx.changed(),
                                EnrichmentBatchOutcome::NoChange => {}
                            }
                        }
                        EnrichMessage::Done {
                            worker_id,
                            revision,
                            need,
                        } => {
                            received_done = true;
                            let outcome = {
                                let mut state = ctx.0.state.borrow_mut();
                                let Some(tab) = state.tab_by_id(id) else {
                                    break;
                                };
                                apply_enrichment_done(tab, worker_id, revision, need)
                            };
                            if outcome == EnrichmentDoneOutcome::RestartViewport {
                                let runner = EnrichmentRunner(&ctx);
                                let scroll = runner.current_scroll_top_css(id);
                                runner.start_enrichment(id, scroll, true);
                            }
                            break;
                        }
                    }
                }
                if !received_done && let Some(ctx) = weak.upgrade() {
                    let mut state = ctx.0.state.borrow_mut();
                    if let Some(tab) = state.tab_by_id(id) {
                        apply_enrichment_aborted(tab, expected_worker_id, expected_revision);
                    }
                }
            }));
        });
    }
}

fn viewport_row_range(
    tab: &Tab,
    grid: &Grid,
    scale: f32,
    row_h: f32,
    viewport_h: f32,
    top_css: f32,
) -> Range<usize> {
    if tab.rows.is_empty() {
        return 0..0;
    }
    let top = top_css.max(0.0);
    let bottom = top + viewport_h.max(1.0);
    match tab.mode {
        ViewMode::Grid => {
            let height = virtual_row_height(grid.row_height, scale).max(1.0);
            let first = (top / height).floor() as usize * grid.columns;
            let end = (bottom / height).ceil() as usize * grid.columns;
            first.min(tab.rows.len())..end.min(tab.rows.len())
        }
        ViewMode::List => {
            let row_h = row_h.max(1.0);
            let first = (top / row_h).floor().max(0.0) as usize;
            let last = ((bottom / row_h).ceil().max(0.0) as usize).min(tab.rows.len());
            first.min(last)..last
        }
    }
}

fn viewport_entries_from(
    tab: &Tab,
    grid: &Grid,
    scale: f32,
    row_h: f32,
    viewport_h: f32,
    top_css: f32,
) -> Vec<Entry> {
    let range = viewport_row_range(tab, grid, scale, row_h, viewport_h, top_css);
    tab.rows[range]
        .iter()
        .filter_map(|row| match row {
            Row::File(entry) => Some(entry.clone()),
            _ => None,
        })
        .collect()
}

#[derive(Clone, Copy)]
pub(super) struct EnrichmentContext {
    pub(super) probe_budget: usize,
    pub(super) content_probing: bool,
    pub(super) child_count_limit: u32,
    pub(super) details_open: bool,
    pub(super) has_picker_filter: bool,
}

fn enrichment_need_of(tab: &Tab, ctx: EnrichmentContext) -> (EnrichmentNeed, bool) {
    let children = (tab.mode == ViewMode::List && tab.columns.contains(Column::Size))
        || tab.sort.key == sorting::Key::Size;
    let wants_content = (tab.mode == ViewMode::List
        && (tab.columns.contains(Column::Type) || tab.columns.contains(Column::DetailedType)))
        || matches!(
            tab.sort.key,
            sorting::Key::Type | sorting::Key::DetailedType
        )
        || ctx.details_open
        || ctx.has_picker_filter;
    let content = ctx.content_probing && wants_content;
    let symlinks =
        wants_content || (tab.mode == ViewMode::List && tab.columns.contains(Column::Type));
    let sort_depends_on_metadata = matches!(
        tab.sort.key,
        sorting::Key::Type | sorting::Key::DetailedType | sorting::Key::Size
    );
    let need = EnrichmentNeed {
        children,
        content,
        symlinks,
        desktop_entries: true,
        child_count_limit: ctx.child_count_limit.max(1),
        budget: if sort_depends_on_metadata || ctx.has_picker_filter {
            directory::ProbeBudget::Full
        } else {
            directory::ProbeBudget::Bounded(ctx.probe_budget)
        },
    };
    (need, sort_depends_on_metadata)
}

#[cfg(test)]
mod tests;
