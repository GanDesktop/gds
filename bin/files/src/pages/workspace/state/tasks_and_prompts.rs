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

pub(in crate::pages::workspace) fn archive_task_key(id: u64) -> String {
    format!("archive-task-{id}")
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
    connection_keys: Vec<String>,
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
            connection_keys: Vec::new(),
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
            connection_keys: Vec::new(),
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

    #[cfg(test)]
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

    pub fn set_label(&mut self, label: String) -> bool {
        if label.is_empty() || self.label == label {
            return false;
        }
        self.label = label;
        true
    }

    pub fn set_detail(&mut self, detail: Option<String>) -> bool {
        let normalized = detail.filter(|text| !text.is_empty());
        if self.detail == normalized {
            return false;
        }
        self.detail = normalized;
        true
    }

    pub fn set_connection_keys(&mut self, keys: Vec<String>) {
        self.connection_keys.clear();
        for key in keys {
            if !key.is_empty() && !self.connection_keys.contains(&key) {
                self.connection_keys.push(key);
            }
        }
    }

    pub fn uses_connection(&self, connection_key: &str) -> bool {
        self.connection_keys.iter().any(|key| key == connection_key)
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

    #[cfg(test)]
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

    pub fn set_label(&mut self, key: &str, label: String) -> bool {
        self.items
            .iter_mut()
            .find(|item| item.key == key)
            .is_some_and(|item| item.set_label(label))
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

    pub fn set_connection_keys(&mut self, key: &str, connection_keys: Vec<String>) -> bool {
        let Some(item) = self.items.iter_mut().find(|item| item.key == key) else {
            return false;
        };
        item.set_connection_keys(connection_keys);
        true
    }

    pub fn has_task_for_connection(&self, connection_key: &str) -> bool {
        self.items
            .iter()
            .any(|item| item.uses_connection(connection_key))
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

    #[cfg(test)]
    pub fn cancel(&self, key: &str) -> bool {
        let Some(item) = self.get(key) else {
            return false;
        };
        item.cancel()
    }

    pub(in crate::pages::workspace) fn trigger_cancel_all(&self) -> Vec<Rc<dyn Fn()>> {
        let mut hooks = Vec::new();
        for item in &self.items {
            if let CancelTrigger::Cancelled(Some(hook)) = item.trigger_cancel() {
                hooks.push(hook);
            }
        }
        hooks
    }

    #[cfg(test)]
    pub fn cancel_all(&self) {
        for hook in self.trigger_cancel_all() {
            hook();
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

/// Request payload for [`Prompt::PluginInput`].
#[derive(Clone)]
pub(in crate::pages::workspace) struct PluginInputRequest {
    pub title: String,
    pub message: Option<String>,
    pub initial: String,
    pub placeholder: Option<String>,
    pub confirm_label: String,
    pub password: bool,
    pub submit: Rc<dyn Fn(String)>,
    pub settlement: ConflictSettlement,
}

/// User submission from [`Prompt::Compress`].
pub(in crate::pages::workspace) struct CompressSubmission {
    pub file_name: String,
    pub options: gds::service::archive::CreateOptions,
}

/// Request payload for [`Prompt::Compress`].
#[derive(Clone)]
pub(in crate::pages::workspace) struct CompressRequest {
    pub sources: Vec<std::path::PathBuf>,
    pub initial_name: String,
    pub initial_format: gds::service::archive::WriteFormat,
    pub submit: Rc<dyn Fn(CompressSubmission)>,
}

/// Request payload for [`Prompt::ArchivePassword`].
#[derive(Clone)]
pub(in crate::pages::workspace) struct ArchivePasswordRequest {
    pub archive_name: String,
    pub initial_error: Option<String>,
    pub respond: Rc<dyn Fn(Option<String>)>,
    pub settlement: ConflictSettlement,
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
    ArchivePassword(ArchivePasswordRequest),
    Compress(CompressRequest),
    PluginInput(PluginInputRequest),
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
        settlement: Option<ConflictSettlement>,
    },
}
