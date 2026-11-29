use std::{cell::RefCell, rc::Rc};

use crate::{
    entities::location::volumes,
    features::file_operations::{paste, transfer},
};

pub(in crate::pages::workspace) const FILES_TASK_KEY: &str = "files";
pub(in crate::pages::workspace) const TRASH_TASK_KEY: &str = "trash";

pub(in crate::pages::workspace) fn remote_task_key(id: u64) -> String {
    format!("remote-task-{id}")
}

/// Truthful cancellation capability of a background task shown in the footer Tasks popover.
#[derive(Clone)]
pub(in crate::pages::workspace) enum TaskCancellation {
    /// Atomic single-RPC operation that cannot be interrupted truthfully once dispatched.
    NonCancellable,
    /// Cooperative cancellable operation backed by a live token and optional UI abort hook.
    Cancellable {
        token: tokio_util::sync::CancellationToken,
        on_cancel: Option<Rc<dyn Fn()>>,
    },
}

/// Outcome of triggering cancellation on one task entry without holding a signal borrow across
/// the optional UI `on_cancel` callback.
pub(in crate::pages::workspace) enum CancelTrigger {
    NotCancellableOrMissing,
    Cancelled(Option<Rc<dyn Fn()>>),
}

/// Concurrent window-owned background operation entry shown in the footer `ListTodo` popover.
#[derive(Clone)]
pub(in crate::pages::workspace) struct BackgroundTask {
    pub key: String,
    label: String,
    detail: Option<String>,
    #[cfg(test)]
    progress: Option<f32>,
    cancellation: TaskCancellation,
}

impl BackgroundTask {
    pub fn new(
        key: impl Into<String>,
        label: impl Into<String>,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            detail: None,
            #[cfg(test)]
            progress: None,
            cancellation: TaskCancellation::Cancellable {
                token: cancel,
                on_cancel: None,
            },
        }
    }

    pub fn new_non_cancellable(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            detail: None,
            #[cfg(test)]
            progress: None,
            cancellation: TaskCancellation::NonCancellable,
        }
    }

    #[cfg(test)]
    fn clamp_progress(progress: f32) -> Option<f32> {
        progress.is_finite().then(|| progress.clamp(0.0, 1.0))
    }

    #[cfg(test)]
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        let _ = self.set_detail(Some(detail.into()));
        self
    }

    #[cfg(test)]
    pub fn with_progress(mut self, progress: f32) -> Self {
        self.progress = Self::clamp_progress(progress);
        self
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn with_on_cancel(mut self, on_cancel: impl Fn() + 'static) -> Self {
        self.set_on_cancel(Some(Rc::new(on_cancel)));
        self
    }

    pub fn set_on_cancel(&mut self, hook: Option<Rc<dyn Fn()>>) -> bool {
        match &mut self.cancellation {
            TaskCancellation::Cancellable { on_cancel, .. } => {
                *on_cancel = hook;
                true
            }
            TaskCancellation::NonCancellable => false,
        }
    }

    pub fn set_detail(&mut self, detail: Option<String>) -> bool {
        let normalized = detail.filter(|text| !text.is_empty());
        if self.detail == normalized {
            return false;
        }
        self.detail = normalized;
        true
    }

    #[cfg(test)]
    pub fn update_progress(
        &mut self,
        label: Option<String>,
        detail: Option<String>,
        progress: Option<f32>,
    ) {
        if let Some(label) = label {
            self.label = label;
        }
        self.detail = detail.filter(|text| !text.is_empty());
        self.progress = progress.and_then(Self::clamp_progress);
    }

    #[cfg(test)]
    pub fn progress_percent(&self) -> Option<u8> {
        self.progress
            .map(|value| (value.clamp(0.0, 1.0) * 100.0).round() as u8)
    }

    pub fn is_cancellable(&self) -> bool {
        matches!(self.cancellation, TaskCancellation::Cancellable { .. })
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(
            &self.cancellation,
            TaskCancellation::Cancellable { token, .. } if token.is_cancelled()
        )
    }

    pub(in crate::pages::workspace) fn trigger_cancel(&self) -> CancelTrigger {
        match &self.cancellation {
            TaskCancellation::NonCancellable => CancelTrigger::NotCancellableOrMissing,
            TaskCancellation::Cancellable { token, on_cancel } => {
                let was_cancelled = token.is_cancelled();
                token.cancel();
                let hook = (!was_cancelled)
                    .then(|| on_cancel.as_ref().map(Rc::clone))
                    .flatten();
                CancelTrigger::Cancelled(hook)
            }
        }
    }

    pub fn cancel(&self) -> bool {
        match self.trigger_cancel() {
            CancelTrigger::NotCancellableOrMissing => false,
            CancelTrigger::Cancelled(hook) => {
                if let Some(callback) = hook {
                    callback();
                }
                true
            }
        }
    }

    pub fn display_label(&self) -> String {
        match self.detail.as_deref().filter(|detail| !detail.is_empty()) {
            Some(detail) => format!("{} — {detail}", self.label),
            None => self.label.clone(),
        }
    }
}

/// Ordered map of concurrent background tasks (`"files"`, `"trash"`, `"remote-task-{id}"`).
#[derive(Clone, Default)]
pub(in crate::pages::workspace) struct BackgroundTasks {
    items: Vec<BackgroundTask>,
}

impl BackgroundTasks {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn items(&self) -> &[BackgroundTask] {
        &self.items
    }

    pub fn get(&self, key: &str) -> Option<&BackgroundTask> {
        self.items.iter().find(|item| item.key == key)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.items.iter().any(|item| item.key == key)
    }

    pub fn is_busy(&self, key: &str) -> bool {
        self.contains(key)
    }

    pub fn begin(
        &mut self,
        key: impl Into<String>,
        label: impl Into<String>,
        cancel: tokio_util::sync::CancellationToken,
    ) -> bool {
        let key = key.into();
        if self.contains(&key) {
            return false;
        }
        self.items.push(BackgroundTask::new(key, label, cancel));
        true
    }

    pub fn begin_non_cancellable(
        &mut self,
        key: impl Into<String>,
        label: impl Into<String>,
    ) -> bool {
        let key = key.into();
        if self.contains(&key) {
            return false;
        }
        self.items
            .push(BackgroundTask::new_non_cancellable(key, label));
        true
    }

    #[cfg(test)]
    pub fn upsert(&mut self, task: BackgroundTask) {
        if let Some(existing) = self.items.iter_mut().find(|item| item.key == task.key) {
            *existing = task;
        } else {
            self.items.push(task);
        }
    }

    pub fn set_detail(&mut self, key: &str, detail: Option<String>) -> bool {
        self.items
            .iter_mut()
            .find(|item| item.key == key)
            .is_some_and(|item| item.set_detail(detail))
    }

    pub fn set_on_cancel(&mut self, key: &str, hook: Option<Rc<dyn Fn()>>) -> bool {
        self.items
            .iter_mut()
            .find(|item| item.key == key)
            .is_some_and(|item| item.set_on_cancel(hook))
    }

    #[cfg(test)]
    pub fn update_progress(
        &mut self,
        key: &str,
        label: Option<String>,
        detail: Option<String>,
        progress: Option<f32>,
    ) -> bool {
        let Some(item) = self.items.iter_mut().find(|item| item.key == key) else {
            return false;
        };
        item.update_progress(label, detail, progress);
        true
    }

    pub fn sync(
        &mut self,
        key: impl Into<String>,
        task: Option<(String, tokio_util::sync::CancellationToken)>,
    ) {
        let key = key.into();
        if let Some((label, cancel)) = task {
            let next = BackgroundTask::new(key, label, cancel);
            if let Some(existing) = self.items.iter_mut().find(|item| item.key == next.key) {
                *existing = next;
            } else {
                self.items.push(next);
            }
        } else {
            self.items.retain(|item| item.key != key);
        }
    }

    pub fn finish(&mut self, key: &str) -> Option<BackgroundTask> {
        let index = self.items.iter().position(|item| item.key == key)?;
        Some(self.items.remove(index))
    }

    pub(in crate::pages::workspace) fn trigger_cancel(&self, key: &str) -> CancelTrigger {
        let Some(item) = self.get(key) else {
            return CancelTrigger::NotCancellableOrMissing;
        };
        item.trigger_cancel()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn cancel(&self, key: &str) -> bool {
        let Some(item) = self.get(key) else {
            return false;
        };
        item.cancel()
    }

    pub fn cancel_all(&self) {
        let mut hooks = Vec::new();
        for item in &self.items {
            if let CancelTrigger::Cancelled(Some(hook)) = item.trigger_cancel() {
                hooks.push(hook);
            }
        }
        for hook in hooks {
            hook();
        }
    }
}

pub(in crate::pages::workspace) enum Operation {
    Idle,
    Running {
        label: String,
        cancel: tokio_util::sync::CancellationToken,
    },
}

impl Operation {
    pub fn busy(&self) -> bool {
        matches!(self, Self::Running { .. })
    }

    pub fn cancel(&self) {
        if let Self::Running { cancel, .. } = self {
            cancel.cancel();
        }
    }
}

/// Optional visual metadata and frozen item preview for [`Prompt::Confirm`].
#[derive(Clone, Default)]
pub(in crate::pages::workspace) struct ConfirmOptions {
    pub icon: Option<gds::ui::IconName>,
    pub primary_icon: Option<gds::ui::IconName>,
    pub destructive: bool,
    pub items: Vec<String>,
    pub overflow_count: usize,
}

/// User submission from [`Prompt::UnlockVolume`].
pub(in crate::pages::workspace) struct UnlockSubmission {
    pub passphrase: String,
    pub remember_in_keyring: bool,
}

/// Request payload for [`Prompt::UnlockVolume`].
#[derive(Clone)]
pub(in crate::pages::workspace) struct UnlockVolumeRequest {
    pub volume: volumes::Volume,
    pub initial_error: Option<String>,
    pub submit: Rc<dyn Fn(UnlockSubmission)>,
}

struct ConflictSettlementInner {
    id: u64,
    on_cancel: RefCell<Option<Box<dyn FnOnce()>>>,
}

impl Drop for ConflictSettlementInner {
    fn drop(&mut self) {
        if let Some(cancel) = self.on_cancel.borrow_mut().take() {
            cancel();
        }
    }
}

/// Reference-counted RAII settlement handle for an active or queued [`Prompt::Conflict`].
///
/// Resolving the conflict calls [`Self::disarm`] so the abort callback is dropped without running.
/// Cancelling via Escape, dialog dismiss, footer task cancel, or dropping the last reference on
/// window teardown runs the abort callback at most once, unconditionally settling any held
/// operation lease, `InhibitGuard`, and external `DropHandle`.
#[derive(Clone)]
pub(in crate::pages::workspace) struct ConflictSettlement(Rc<ConflictSettlementInner>);

impl ConflictSettlement {
    pub fn new(id: u64, on_cancel: impl FnOnce() + 'static) -> Self {
        Self(Rc::new(ConflictSettlementInner {
            id,
            on_cancel: RefCell::new(Some(Box::new(on_cancel))),
        }))
    }

    pub fn id(&self) -> u64 {
        self.0.id
    }

    pub fn disarm(&self) {
        let _ = self.0.on_cancel.borrow_mut().take();
    }

    pub fn cancel(&self) {
        if let Some(cancel) = self.0.on_cancel.borrow_mut().take() {
            cancel();
        }
    }
}

#[derive(Clone)]
pub(in crate::pages::workspace) enum Prompt {
    Closed,
    About,
    Name {
        form: super::name_form::NameForm,
        submit: Rc<dyn Fn(std::ffi::OsString)>,
    },
    UnlockVolume(UnlockVolumeRequest),
    Conflict {
        mode: transfer::Mode,
        conflict: paste::PasteConflict,
        resolve: Rc<dyn Fn(paste::ConflictResolution)>,
        settlement: ConflictSettlement,
    },
    Confirm {
        title: String,
        message: String,
        primary: String,
        options: ConfirmOptions,
        accept: Rc<dyn Fn()>,
    },
}
