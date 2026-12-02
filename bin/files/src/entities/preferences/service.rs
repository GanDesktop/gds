//! Reactive application preferences and an ordered writer drained at shutdown.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, Mutex},
};

use gds::{
    app::Gds,
    appearance::theme,
    service::task_manager::{self, Owner as TaskOwner, Scope},
};
use tokio::sync::mpsc;
use zgui::prelude::*;

use super::{Preferences, api, presentation};
use crate::shared::lib::ApplicationService;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[cfg(any(test, feature = "files-e2e"))]
    #[error(transparent)]
    Path(#[from] super::api::Error),
    #[error(transparent)]
    Presentation(#[from] presentation::Error),
    #[error("application is shutting down")]
    Closed,
}

type Queue = Arc<Mutex<Option<mpsc::UnboundedSender<Preferences>>>>;

#[derive(Clone)]
pub struct Service(Rc<State>);

#[derive(Default)]
struct PrepareSlot {
    owner: RefCell<Option<TaskOwner>>,
    task: RefCell<Option<zgui::reactive::Task>>,
    generation: Cell<u64>,
}

impl PrepareSlot {
    fn begin(&self, owner: TaskOwner) -> u64 {
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        let previous_owner = self.owner.borrow_mut().replace(owner);
        drop(previous_owner);
        generation
    }

    fn set_task(&self, generation: u64, task: zgui::reactive::Task) {
        if self.generation.get() != generation {
            task.cancel();
            return;
        }
        if let Some(previous_task) = self.task.borrow_mut().replace(task) {
            previous_task.cancel();
        }
    }

    fn complete(&self, generation: u64) -> bool {
        if self.generation.get() != generation {
            return false;
        }
        drop(self.owner.borrow_mut().take());
        drop(self.task.borrow_mut().take());
        true
    }
}

impl Drop for PrepareSlot {
    fn drop(&mut self) {
        if let Some(task) = self.task.borrow_mut().take() {
            task.cancel();
        }
        drop(self.owner.borrow_mut().take());
    }
}

struct State {
    current: RwSignal<Preferences, LocalStorage>,
    error: RwSignal<Option<String>, LocalStorage>,
    queue: Queue,
    tasks: Scope,
    theme_prepare: PrepareSlot,
    font_prepare: PrepareSlot,
}

impl State {
    fn enqueue(&self, snapshot: &Preferences) -> bool {
        let queue = self.queue.lock().expect("preferences queue lock");
        match queue.as_ref() {
            Some(sender) if !self.tasks.token().is_cancelled() && !sender.is_closed() => {
                sender.send(snapshot.clone()).is_ok()
            }
            _ => false,
        }
    }

    fn commit_prepared(&self, next: Preferences, install: impl FnOnce()) {
        if !self.enqueue(&next) {
            return;
        }
        install();
        if self
            .current
            .try_with_untracked(|current| *current != next)
            .unwrap_or(false)
        {
            self.current.try_set(next);
        }
        self.error.try_set(None);
    }

    fn report_prepare_outcome<T>(
        &self,
        outcome: Result<Result<T, presentation::Error>, task_manager::Error>,
        label: &str,
    ) -> Option<T> {
        match outcome {
            Ok(Ok(prepared)) => Some(prepared),
            Ok(Err(presentation::Error::Theme(theme::Error::Cancelled)))
            | Err(task_manager::Error::Closed(_)) => None,
            Ok(Err(error)) => {
                tracing::warn!(%error, "failed to prepare {label} preferences");
                self.error.try_set(Some(error.to_string()));
                None
            }
            Err(error) => {
                tracing::warn!(%error, "{label} preparation task failed");
                self.error.try_set(Some(error.to_string()));
                None
            }
        }
    }
}

impl Service {
    pub fn install_loaded(mut startup: api::StartupRead, tasks: &Scope) -> Self {
        startup
            .store
            .set_local_baseline(startup.preferences.clone());
        Self::install_store(
            startup.preferences,
            startup.store,
            #[cfg(any(test, feature = "files-e2e"))]
            None,
            tasks,
        )
    }

    /// Installs preferences backed by an isolated temporary file for tests and E2E harnesses,
    /// ensuring automated runs never touch the user's real `settings.toml`.
    ///
    /// # Errors
    /// Reports temporary directory creation failures.
    #[cfg(any(test, feature = "files-e2e"))]
    pub fn install(preferences: Preferences, tasks: &Scope) -> Result<Self, Error> {
        let dir = tempfile::tempdir().map_err(|source| {
            api::Error::Persistence(gds::persistence::Error::Io {
                path: std::env::temp_dir(),
                source,
            })
        })?;
        Ok(Self::install_in(preferences, tasks, dir))
    }

    #[cfg(any(test, feature = "files-e2e"))]
    fn install_in(preferences: Preferences, tasks: &Scope, dir: tempfile::TempDir) -> Self {
        let store = api::Store::for_path(dir.path().join("settings.toml"), preferences.clone());
        Self::install_store(preferences, store, Some(dir), tasks)
    }

    fn install_store(
        preferences: Preferences,
        store: api::Store,
        #[cfg(any(test, feature = "files-e2e"))] temp_dir: Option<tempfile::TempDir>,
        tasks: &Scope,
    ) -> Self {
        Gds::current().with(|| {
            let service = Self::with_store(
                preferences,
                store,
                #[cfg(any(test, feature = "files-e2e"))]
                temp_dir,
                tasks,
            );
            ApplicationService::install(service.clone());
            service
        })
    }

    pub fn current() -> Self {
        Self::try_current().expect("Files preferences installed before windows")
    }

    pub fn try_current() -> Option<Self> {
        Gds::try_current()?.with(ApplicationService::get)
    }

    pub fn snapshot(&self) -> Preferences {
        self.0.current.get_untracked()
    }

    pub fn state(&self) -> ReadSignal<Preferences, LocalStorage> {
        self.0.current.read_only()
    }

    pub fn error(&self) -> ReadSignal<Option<String>, LocalStorage> {
        self.0.error.read_only()
    }

    #[cfg(test)]
    fn new(preferences: Preferences, path: std::path::PathBuf, tasks: &Scope) -> Self {
        let store = api::Store::for_path(path, preferences.clone());
        Self::with_store(preferences, store, None, tasks)
    }

    fn with_store(
        preferences: Preferences,
        mut store: api::Store,
        #[cfg(any(test, feature = "files-e2e"))] temp_dir: Option<tempfile::TempDir>,
        tasks: &Scope,
    ) -> Self {
        let (sender, mut receiver) = mpsc::unbounded_channel::<Preferences>();
        let queue = Arc::new(Mutex::new(Some(sender)));
        let closing = queue.clone();
        let cancel = tasks.token();
        // Closing the sender seals admission. The writer drains accepted changes
        // before its blocking task completes, including during application exit.
        tasks.spawn_named("Close preferences writer on exit", async move {
            cancel.cancelled().await;
            closing.lock().expect("preferences queue lock").take();
        });
        let (results, mut saved) = mpsc::unbounded_channel::<Result<(), String>>();
        let writer = tasks.spawn_blocking_named("Save preferences", move || {
            #[cfg(any(test, feature = "files-e2e"))]
            let _temp_dir = temp_dir;
            while let Some(mut preferences) = receiver.blocking_recv() {
                while let Ok(newer) = receiver.try_recv() {
                    preferences = newer;
                }
                let result = store.save(&preferences).map_err(|error| error.to_string());
                if let Err(error) = &result {
                    tracing::error!(%error, "Cannot save Files preferences");
                }
                let _ = results.send(result);
            }
        });
        let error = RwSignal::new_local(None);
        Gds::current().with(|| {
            zgui::task::spawn_local(async move {
                while let Some(result) = saved.recv().await {
                    match result {
                        Ok(()) => {
                            error.try_set(None);
                        }
                        Err(message) => {
                            error.try_set(Some(message));
                        }
                    }
                }
            });
            zgui::task::spawn_local(async move {
                if let Err(failure) = writer.await
                    && !matches!(failure, gds::service::task_manager::Error::Closed(_))
                {
                    error.try_set(Some(failure.to_string()));
                }
            });
        });
        Self(Rc::new(State {
            current: RwSignal::new_local(preferences),
            error,
            queue,
            tasks: tasks.clone(),
            theme_prepare: PrepareSlot::default(),
            font_prepare: PrepareSlot::default(),
        }))
    }

    /// # Errors
    /// Rejects invalid presentation values and edits after shutdown admission closes.
    pub fn update(&self, preferences: Preferences) -> Result<(), Error> {
        let previous = self.0.current.try_get_untracked().ok_or(Error::Closed)?;
        let mut prepared = presentation::SyncPrepared::new(&preferences, &previous)?;
        let theme_job = prepared.take_theme_job();
        let font_job = prepared.take_font_job();

        let mut immediate = preferences;
        if theme_job.is_some() {
            immediate.appearance.source = previous.appearance.source.clone();
            immediate.appearance.builtin = previous.appearance.builtin;
            immediate.appearance.mode = previous.appearance.mode;
        }
        if font_job.is_some() {
            immediate.font = previous.font.clone();
        }
        let has_async = theme_job.is_some() || font_job.is_some();
        let persist_immediate = !has_async || immediate != previous;

        {
            let queue = self.0.queue.lock().expect("preferences queue lock");
            let sender = queue.as_ref().ok_or(Error::Closed)?;
            if self.0.tasks.token().is_cancelled() || sender.is_closed() {
                return Err(Error::Closed);
            }
            // Persist failures leave this accepted snapshot active in every window.
            // The lock prevents shutdown from closing admission during the commit.
            if persist_immediate {
                sender.send(immediate.clone()).map_err(|_| Error::Closed)?;
            }
        }

        prepared.install_sync();
        if self
            .0
            .current
            .with_untracked(|current| *current != immediate)
        {
            self.0.current.set(immediate);
        }

        if let Some(job) = theme_job {
            self.spawn_theme_prepare(job);
        }
        if let Some(job) = font_job {
            self.spawn_font_prepare(job);
        }
        Ok(())
    }

    fn spawn_theme_prepare(&self, job: presentation::ThemeJob) {
        let child = self.0.tasks.named_child("Prepare theme");
        let cancel = child.token();
        let blocking = child.spawn_blocking_named("Prepare theme", move || job.run(&cancel));
        let job_gen = self.0.theme_prepare.begin(child);

        let weak = Rc::downgrade(&self.0);
        let ui_task = Gds::current().with(move || {
            zgui::reactive::spawn_local(async move {
                let outcome = blocking.await;
                let Some(state) = weak.upgrade() else {
                    return;
                };
                if !state.theme_prepare.complete(job_gen) {
                    return;
                }
                let Some(prepared) = state.report_prepare_outcome(outcome, "theme") else {
                    return;
                };
                let Some(mut next) = state.current.try_get_untracked() else {
                    return;
                };
                let prepared_appearance = prepared.appearance();
                next.appearance.source = prepared_appearance.source.clone();
                next.appearance.builtin = prepared_appearance.builtin;
                next.appearance.mode = prepared_appearance.mode;
                let content_opacity = next.appearance.content_opacity;
                let sidebar_opacity = next.appearance.sidebar_opacity;
                let rounded_corners = next.appearance.rounded_corners;
                state.commit_prepared(next, move || {
                    prepared.install(content_opacity, sidebar_opacity, rounded_corners);
                });
            })
        });
        self.0.theme_prepare.set_task(job_gen, ui_task);
    }

    fn spawn_font_prepare(&self, job: presentation::FontJob) {
        let child = self.0.tasks.named_child("Prepare font");
        let cancel = child.token();
        let fonts = Gds::current().fonts();
        let blocking =
            child.spawn_blocking_named("Prepare font", move || fonts.scope(|| job.run(&cancel)));
        let job_gen = self.0.font_prepare.begin(child);

        let weak = Rc::downgrade(&self.0);
        let ui_task = Gds::current().with(move || {
            zgui::reactive::spawn_local(async move {
                let outcome = blocking.await;
                let Some(state) = weak.upgrade() else {
                    return;
                };
                if !state.font_prepare.complete(job_gen) {
                    return;
                }
                let Some(prepared) = state.report_prepare_outcome(outcome, "font") else {
                    return;
                };
                let Some(mut next) = state.current.try_get_untracked() else {
                    return;
                };
                next.font = prepared.preferences().clone();
                state.commit_prepared(next, move || {
                    prepared.install();
                });
            })
        });
        self.0.font_prepare.set_task(job_gen, ui_task);
    }

    /// # Errors
    /// Rejects invalid presentation values and edits after shutdown admission closes.
    pub fn edit(&self, edit: impl FnOnce(&mut Preferences)) -> Result<(), Error> {
        let mut preferences = self.0.current.try_get_untracked().ok_or(Error::Closed)?;
        edit(&mut preferences);
        self.update(preferences)
    }
}

#[cfg(test)]
mod tests;
