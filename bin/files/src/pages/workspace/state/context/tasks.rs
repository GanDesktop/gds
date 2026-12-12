//! Window-scoped background task registry, progress streaming, and RAII task leases.

use std::rc::Rc;

use gds::service::{
    desktop::{DEFAULT_INHIBIT_DELAY, InhibitGuard},
    task_manager::Scope,
};
use tokio_util::sync::CancellationToken;
use zgui::prelude::*;

use super::{Context, WeakContext};
use crate::pages::workspace::state::model::{
    BackgroundTask, BackgroundTasks, CancelTrigger, FILES_TASK_KEY,
};

/// Encapsulated window-scoped background task registry and monotonic revision counter.
///
/// Keeping both signals private ensures every mutation to `tasks` stays synchronized with
/// `revision` notifications for reactive observers.
pub(in crate::pages::workspace) struct BackgroundTaskHost {
    tasks: RwSignal<BackgroundTasks, LocalStorage>,
    revision: RwSignal<u64, LocalStorage>,
}

impl BackgroundTaskHost {
    pub(in crate::pages::workspace) fn new() -> Self {
        Self {
            tasks: RwSignal::new_local(BackgroundTasks::default()),
            revision: RwSignal::new_local(0),
        }
    }

    fn bump_revision(&self) {
        self.revision
            .update(|revision| *revision = revision.wrapping_add(1));
    }
}

/// RAII lease over one window-scoped cancellable background task slot (`FILES_TASK_KEY`,
/// `TRASH_TASK_KEY`, or `remote-task-{id}`), owning a live `CancellationToken` and an optional
/// desktop suspend/idle [`InhibitGuard`].
///
/// Dropping a `CancellableTaskLease` unconditionally finishes the task entry (clearing any
/// `on_cancel` hook) and drops its `InhibitGuard`.
pub(in crate::pages::workspace) struct CancellableTaskLease {
    ctx: WeakContext,
    key: String,
    cancel: CancellationToken,
    inhibit: Option<InhibitGuard>,
    active: bool,
}

impl CancellableTaskLease {
    pub(in crate::pages::workspace) fn key(&self) -> &str {
        &self.key
    }

    pub(in crate::pages::workspace) fn token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    pub(in crate::pages::workspace) fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub(in crate::pages::workspace) fn set_on_cancel(&self, hook: Option<Rc<dyn Fn()>>) {
        if let Some(ctx) = self.ctx.upgrade() {
            ctx.set_background_task_on_cancel(&self.key, hook);
        }
    }

    pub(in crate::pages::workspace) fn bind_remote_connections(&self, keys: Vec<String>) {
        if let Some(ctx) = self.ctx.upgrade() {
            ctx.set_background_task_connections(&self.key, keys);
        }
    }

    pub(in crate::pages::workspace) fn begin_transfer_inhibit(
        &mut self,
        scope: &Scope,
        reason: impl Into<String>,
    ) {
        if self.inhibit.is_some() {
            return;
        }
        self.inhibit = Some(InhibitGuard::delayed(
            scope,
            DEFAULT_INHIBIT_DELAY,
            reason.into(),
        ));
    }

    pub(in crate::pages::workspace) fn finish(mut self) {
        self.release();
    }

    fn release(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let _ = self.inhibit.take();
        if let Some(ctx) = self.ctx.upgrade() {
            let _ = ctx.finish_background_task(&self.key);
        }
    }
}

impl Drop for CancellableTaskLease {
    fn drop(&mut self) {
        self.release();
    }
}

/// RAII lease over one window-scoped atomic (non-cancellable) background task slot.
///
/// Dropping an `AtomicTaskLease` unconditionally finishes the footer task entry.
pub(in crate::pages::workspace) struct AtomicTaskLease {
    ctx: WeakContext,
    key: String,
    active: bool,
}

impl AtomicTaskLease {
    pub(in crate::pages::workspace) fn bind_remote_connections(&self, keys: Vec<String>) {
        if let Some(ctx) = self.ctx.upgrade() {
            ctx.set_background_task_connections(&self.key, keys);
        }
    }

    pub(in crate::pages::workspace) fn finish(mut self) {
        self.release();
    }

    fn release(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        if let Some(ctx) = self.ctx.upgrade() {
            let _ = ctx.finish_background_task(&self.key);
        }
    }
}

impl Drop for AtomicTaskLease {
    fn drop(&mut self) {
        self.release();
    }
}

impl Context {
    fn bump_background_tasks_revision(&self) {
        self.0.background.bump_revision();
    }

    pub(in crate::pages::workspace) fn background_tasks_revision(
        &self,
    ) -> ReadSignal<u64, LocalStorage> {
        self.0.background.revision.read_only()
    }

    pub(in crate::pages::workspace) fn background_task_list(&self) -> Vec<BackgroundTask> {
        let _ = self.0.background.revision.get();
        self.0.background.tasks.with(|tasks| tasks.items().to_vec())
    }

    pub(in crate::pages::workspace) fn has_background_tasks_untracked(&self) -> bool {
        self.0
            .background
            .tasks
            .with_untracked(|tasks| !tasks.is_empty())
    }

    pub(in crate::pages::workspace) fn is_background_task_busy(&self, key: &str) -> bool {
        let _ = self.0.background.revision.get();
        self.0.background.tasks.with(|tasks| tasks.is_busy(key))
    }

    pub(in crate::pages::workspace) fn is_background_task_busy_untracked(&self, key: &str) -> bool {
        self.0
            .background
            .tasks
            .with_untracked(|tasks| tasks.is_busy(key))
    }

    pub(in crate::pages::workspace) fn is_files_task_busy(&self) -> bool {
        self.is_background_task_busy(FILES_TASK_KEY)
    }

    pub(in crate::pages::workspace) fn is_files_task_busy_untracked(&self) -> bool {
        self.is_background_task_busy_untracked(FILES_TASK_KEY)
    }

    pub(in crate::pages::workspace) fn has_background_task_for_connection_untracked(
        &self,
        connection_key: &str,
    ) -> bool {
        self.0
            .background
            .tasks
            .with_untracked(|tasks| tasks.has_task_for_connection(connection_key))
    }

    pub(in crate::pages::workspace) fn acquire_cancellable_task(
        &self,
        key: impl Into<String>,
        label: impl Into<String>,
    ) -> Option<CancellableTaskLease> {
        let key = key.into();
        let cancel = self.begin_background_task(key.clone(), label)?;
        Some(CancellableTaskLease {
            ctx: self.downgrade(),
            key,
            cancel,
            inhibit: None,
            active: true,
        })
    }

    pub(in crate::pages::workspace) fn acquire_atomic_task(
        &self,
        key: impl Into<String>,
        label: impl Into<String>,
    ) -> Option<AtomicTaskLease> {
        let key = key.into();
        if !self.begin_non_cancellable_background_task(key.clone(), label) {
            return None;
        }
        Some(AtomicTaskLease {
            ctx: self.downgrade(),
            key,
            active: true,
        })
    }

    pub(in crate::pages::workspace) fn begin_non_cancellable_background_task(
        &self,
        key: impl Into<String>,
        label: impl Into<String>,
    ) -> bool {
        let key = key.into();
        let label = label.into();
        if self.is_background_task_busy_untracked(&key) {
            return false;
        }
        let mut started = false;
        self.0.background.tasks.update(|tasks| {
            started = tasks.begin_non_cancellable(key, label);
        });
        if !started {
            return false;
        }
        self.bump_background_tasks_revision();
        self.changed();
        true
    }

    pub(in crate::pages::workspace) fn begin_background_task(
        &self,
        key: impl Into<String>,
        label: impl Into<String>,
    ) -> Option<CancellationToken> {
        let key = key.into();
        let label = label.into();
        if self.is_background_task_busy_untracked(&key) {
            return None;
        }
        let cancel = self.0.services.tasks.token().child_token();
        let mut started = false;
        let cancel_for_task = cancel.clone();
        self.0.background.tasks.update(|tasks| {
            started = tasks.begin(key, label, cancel_for_task);
        });
        if !started {
            return None;
        }
        self.bump_background_tasks_revision();
        self.changed();
        Some(cancel)
    }

    pub(in crate::pages::workspace) fn set_background_task_label(&self, key: &str, label: String) {
        let mut updated = false;
        self.0.background.tasks.update(|tasks| {
            updated = tasks.set_label(key, label);
        });
        if updated {
            self.bump_background_tasks_revision();
        }
    }

    pub(in crate::pages::workspace) fn set_background_task_detail(
        &self,
        key: &str,
        detail: Option<String>,
    ) {
        let mut updated = false;
        self.0.background.tasks.update(|tasks| {
            updated = tasks.set_detail(key, detail);
        });
        if updated {
            self.bump_background_tasks_revision();
        }
    }

    /// Streams progress snapshots from a background task `watch::Receiver` into the footer task
    /// detail string while this workspace remains alive.
    pub(in crate::pages::workspace) fn bind_task_progress<T: 'static>(
        &self,
        key: impl Into<String>,
        mut rx: tokio::sync::watch::Receiver<T>,
        format: impl Fn(&T) -> Option<String> + 'static,
    ) {
        let key = key.into();
        let weak = self.downgrade();
        self.0.services.owner.with(|| {
            drop(spawn_local(async move {
                while rx.changed().await.is_ok() {
                    let Some(ctx) = weak.upgrade() else {
                        break;
                    };
                    let detail = format(&rx.borrow());
                    ctx.set_background_task_detail(&key, detail);
                }
            }));
        });
    }

    pub(in crate::pages::workspace) fn set_background_task_on_cancel(
        &self,
        key: &str,
        hook: Option<Rc<dyn Fn()>>,
    ) {
        self.0.background.tasks.update(|tasks| {
            let _ = tasks.set_on_cancel(key, hook);
        });
    }

    pub(in crate::pages::workspace) fn set_background_task_connections(
        &self,
        key: &str,
        connection_keys: Vec<String>,
    ) {
        self.0.background.tasks.update(|tasks| {
            let _ = tasks.set_connection_keys(key, connection_keys);
        });
    }

    pub(in crate::pages::workspace) fn cancel_background_task(&self, key: &str) -> bool {
        let trigger = self
            .0
            .background
            .tasks
            .with_untracked(|tasks| tasks.trigger_cancel(key));
        let CancelTrigger::Cancelled(hook) = trigger else {
            return false;
        };
        self.bump_background_tasks_revision();
        self.changed();
        if let Some(callback) = hook {
            callback();
        }
        true
    }

    pub(in crate::pages::workspace) fn cancel_all_background_tasks(&self) {
        let (had_tasks, hooks) = self
            .0
            .background
            .tasks
            .try_with_untracked(|tasks| (!tasks.is_empty(), tasks.trigger_cancel_all()))
            .unwrap_or_default();
        if had_tasks && self.0.alive.get() {
            self.bump_background_tasks_revision();
            self.changed();
        }
        for hook in hooks {
            hook();
        }
    }

    pub(in crate::pages::workspace) fn finish_background_task(
        &self,
        key: &str,
    ) -> Option<BackgroundTask> {
        let mut removed = None;
        self.0.background.tasks.update(|tasks| {
            removed = tasks.finish(key);
        });
        if removed.is_some() {
            self.bump_background_tasks_revision();
            self.changed();
        }
        removed
    }
}
