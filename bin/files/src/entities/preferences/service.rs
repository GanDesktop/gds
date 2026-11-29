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

thread_local! {
    static INSTALLED: RefCell<Option<Service>> = const { RefCell::new(None) };
}

#[derive(Clone)]
pub struct Service(Rc<State>);

struct State {
    current: RwSignal<Preferences, LocalStorage>,
    error: RwSignal<Option<String>, LocalStorage>,
    queue: Queue,
    tasks: Scope,
    prepare_owner: RefCell<Option<TaskOwner>>,
    prepare_task: RefCell<Option<zgui::reactive::Task>>,
    prepare_gen: Cell<u64>,
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(task) = self.prepare_task.borrow_mut().take() {
            task.cancel();
        }
        drop(self.prepare_owner.borrow_mut().take());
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
        let (path, dir) = Self::isolated_settings_path()?;
        let store = api::Store::for_path(path, preferences.clone());
        Ok(Self::install_store(preferences, store, Some(dir), tasks))
    }

    #[cfg(any(test, feature = "files-e2e"))]
    fn isolated_settings_path() -> Result<(std::path::PathBuf, tempfile::TempDir), Error> {
        let dir = tempfile::tempdir().map_err(|source| {
            api::Error::Persistence(gds::persistence::Error::Io {
                path: std::env::temp_dir(),
                source,
            })
        })?;
        let path = dir.path().join("settings.toml");
        Ok((path, dir))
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
            INSTALLED.with(|installed| *installed.borrow_mut() = Some(service.clone()));
            on_cleanup_local(|| {
                INSTALLED.with(|installed| installed.borrow_mut().take());
            });
            service
        })
    }

    pub fn current() -> Self {
        Self::try_current().expect("Files preferences installed before windows")
    }

    pub fn try_current() -> Option<Self> {
        INSTALLED.with(|installed| installed.borrow().clone())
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
            prepare_owner: RefCell::new(None),
            prepare_task: RefCell::new(None),
            prepare_gen: Cell::new(0),
        }))
    }

    /// # Errors
    /// Rejects invalid presentation values and edits after shutdown admission closes.
    pub fn update(&self, preferences: Preferences) -> Result<(), Error> {
        let previous = self.0.current.get_untracked();
        let mut prepared = presentation::SyncPrepared::new(&preferences, &previous)?;
        let async_job = prepared.take_async_job();

        let mut immediate = preferences;
        if let Some(job) = &async_job {
            if job.has_appearance() {
                immediate.appearance = previous.appearance.clone();
            }
            if job.has_font() {
                immediate.font = previous.font.clone();
            }
        }
        let persist_immediate = async_job.is_none() || immediate != previous;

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

        if let Some(job) = async_job {
            self.spawn_async_prepare(job);
        }
        Ok(())
    }

    fn spawn_async_prepare(&self, job: presentation::AsyncJob) {
        let job_gen = self.0.prepare_gen.get().wrapping_add(1);
        self.0.prepare_gen.set(job_gen);
        let child = self.0.tasks.named_child("Prepare appearance");
        let cancel = child.token();
        let blocking = child.spawn_blocking_named("Prepare appearance", move || job.run(&cancel));
        let previous_owner = self.0.prepare_owner.borrow_mut().replace(child);
        drop(previous_owner);

        let weak = Rc::downgrade(&self.0);
        let ui_task = Gds::current().with(move || {
            zgui::reactive::spawn_local(async move {
                let outcome = blocking.await;
                let Some(state) = weak.upgrade() else {
                    return;
                };
                if state.prepare_gen.get() != job_gen {
                    return;
                }
                drop(state.prepare_owner.borrow_mut().take());
                drop(state.prepare_task.borrow_mut().take());
                match outcome {
                    Ok(Ok(async_prepared)) => {
                        let mut next = state.current.get_untracked();
                        if let Some(appearance) = async_prepared.appearance() {
                            next.appearance = appearance.clone();
                        }
                        if let Some(font) = async_prepared.font() {
                            next.font = font.clone();
                        }
                        let enqueued = {
                            let queue = state.queue.lock().expect("preferences queue lock");
                            match queue.as_ref() {
                                Some(sender)
                                    if !state.tasks.token().is_cancelled()
                                        && !sender.is_closed() =>
                                {
                                    sender.send(next.clone()).is_ok()
                                }
                                _ => false,
                            }
                        };
                        if !enqueued {
                            return;
                        }
                        async_prepared.install();
                        if state.current.with_untracked(|current| *current != next) {
                            state.current.set(next);
                        }
                        state.error.try_set(None);
                    }
                    Ok(Err(presentation::Error::Theme(theme::Error::Cancelled)))
                    | Err(task_manager::Error::Closed(_)) => {}
                    Ok(Err(error)) => {
                        tracing::warn!(%error, "failed to prepare appearance preferences");
                        state.error.try_set(Some(error.to_string()));
                    }
                    Err(error) => {
                        tracing::warn!(%error, "appearance preparation task failed");
                        state.error.try_set(Some(error.to_string()));
                    }
                }
            })
        });
        if let Some(previous_task) = self.0.prepare_task.borrow_mut().replace(ui_task) {
            previous_task.cancel();
        }
    }

    /// # Errors
    /// Rejects invalid presentation values and edits after shutdown admission closes.
    pub fn edit(&self, edit: impl FnOnce(&mut Preferences)) -> Result<(), Error> {
        let mut preferences = self.0.current.get_untracked();
        edit(&mut preferences);
        self.update(preferences)
    }
}

#[cfg(test)]
mod tests;
