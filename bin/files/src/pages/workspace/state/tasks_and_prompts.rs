use std::rc::Rc;

use crate::{
    entities::location::volumes,
    features::file_operations::{paste, transfer},
};

pub(in crate::pages::workspace) const FILES_TASK_KEY: &str = "files";
pub(in crate::pages::workspace) const TRASH_TASK_KEY: &str = "trash";

pub(in crate::pages::workspace) fn remote_task_key(id: u64) -> String {
    format!("remote-task-{id}")
}

/// Concurrent window-owned background operation entry shown in the footer `ListTodo` popover.
#[derive(Clone)]
pub(in crate::pages::workspace) struct BackgroundTask {
    pub key: String,
    label: String,
    detail: Option<String>,
    #[cfg(test)]
    progress: Option<f32>,
    cancel: tokio_util::sync::CancellationToken,
    on_cancel: Option<Rc<dyn Fn()>>,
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
            cancel,
            on_cancel: None,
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
        self.on_cancel = Some(Rc::new(on_cancel));
        self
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

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub fn cancel(&self) {
        let was_cancelled = self.cancel.is_cancelled();
        self.cancel.cancel();
        if !was_cancelled && let Some(callback) = &self.on_cancel {
            callback();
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

    pub fn cancel(&self, key: &str) -> bool {
        let Some(item) = self.get(key) else {
            return false;
        };
        item.cancel();
        true
    }

    pub fn cancel_all(&self) {
        for item in &self.items {
            item.cancel();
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

/// Request payload for [`Prompt::UnlockVolume`].
#[derive(Clone)]
pub(in crate::pages::workspace) struct UnlockVolumeRequest {
    pub volume: volumes::Volume,
    pub initial_error: Option<String>,
    pub submit: Rc<dyn Fn(String, bool)>,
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
        cancel: Option<Rc<dyn Fn()>>,
    },
    Confirm {
        title: String,
        message: String,
        primary: String,
        accept: Rc<dyn Fn()>,
    },
}
