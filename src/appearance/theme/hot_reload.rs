//! Source-driven palette refresh owned by the application root.
use super::{Appearance, Error, Prepared};
use crate::service::{
    desktop::watch::Sources,
    task_manager::{self, Owner},
};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
};
use tokio::sync::mpsc;

#[cfg(test)]
mod tests;

/// Which XDG Settings Portal appearance property triggered a live theme refresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortalRefresh {
    /// Color scheme or accent changed. GNOME uses the portal accent even with a fixed mode.
    ColorScheme,
    /// High-contrast preference changed; always reloads regardless of source or mode override.
    Contrast,
}

impl PortalRefresh {
    pub(crate) fn affects(self, appearance: &Appearance) -> bool {
        match self {
            Self::Contrast => true,
            Self::ColorScheme => {
                appearance.source.uses_platform_mode()
                    && (appearance.mode == super::ModePreference::System
                        || appearance.source == super::Source::System)
            }
        }
    }
}

enum ReloadEvent {
    FilesChanged,
    Prepared {
        generation: u64,
        result: Result<Result<Prepared, Error>, task_manager::Error>,
    },
}

pub struct HotReload {
    state: Rc<State>,
    receiver: Option<zgui::reactive::Task>,
}

impl Drop for HotReload {
    fn drop(&mut self) {
        self.state
            .generation
            .set(self.state.generation.get().wrapping_add(1));
        self.state.scope.cancel();
        drop(self.state.request_owner.borrow_mut().take());
        drop(self.state.sources.borrow_mut().take());
        if let Some(receiver) = self.receiver.take() {
            receiver.cancel();
        }
    }
}

struct State {
    desktop: crate::appearance::DesktopAppearance,
    appearance: RefCell<Appearance>,
    sources: RefCell<Option<Sources>>,
    scope: Owner,
    request_owner: RefCell<Option<Owner>>,
    generation: Cell<u64>,
    error: RefCell<Option<String>>,
    events: mpsc::Sender<ReloadEvent>,
}

impl HotReload {
    pub(crate) fn new(
        appearance: Appearance,
        desktop: crate::appearance::DesktopAppearance,
        scope: Owner,
        install: impl Fn(Prepared) -> Result<(), Error> + 'static,
    ) -> Self {
        let initial_paths = appearance.source_paths();
        Self::new_with_paths(appearance, initial_paths, desktop, scope, install)
    }

    pub(crate) fn new_adopted(
        prepared: &Prepared,
        desktop: crate::appearance::DesktopAppearance,
        scope: Owner,
        install: impl Fn(Prepared) -> Result<(), Error> + 'static,
    ) -> Self {
        Self::new_with_paths(
            prepared.appearance().clone(),
            prepared.source_paths(),
            desktop,
            scope,
            install,
        )
    }

    fn new_with_paths(
        appearance: Appearance,
        initial_paths: Vec<PathBuf>,
        desktop: crate::appearance::DesktopAppearance,
        scope: Owner,
        install: impl Fn(Prepared) -> Result<(), Error> + 'static,
    ) -> Self {
        let (notify, mut changes) = mpsc::channel(1);
        let (events_tx, events_rx) = mpsc::channel(16);
        let state = Rc::new(State {
            desktop,
            appearance: RefCell::new(appearance),
            sources: RefCell::new(Some(Sources::new(notify))),
            scope,
            request_owner: RefCell::new(None),
            generation: Cell::new(0),
            error: RefCell::new(None),
            events: events_tx.clone(),
        });
        state.watch(initial_paths);

        let state_ui = Rc::downgrade(&state);
        let receiver = zgui::tokio::spawn_receiver(events_rx, move |event| {
            let Some(state_ui) = state_ui.upgrade() else {
                return;
            };
            if state_ui.scope.token().is_cancelled() {
                return;
            }
            match event {
                ReloadEvent::FilesChanged => {
                    if let Some(sources) = state_ui.sources.borrow_mut().as_mut()
                        && let Err(error) = sources.refresh()
                    {
                        tracing::warn!(%error, "cannot refresh appearance watches");
                    }
                    state_ui.request();
                }
                ReloadEvent::Prepared { generation, result } => {
                    if generation != state_ui.generation.get() {
                        return;
                    }
                    drop(state_ui.request_owner.borrow_mut().take());
                    match result {
                        Ok(Ok(mut prepared)) => {
                            let (content_opacity, sidebar_opacity, rounded_corners) = {
                                let current = state_ui.appearance.borrow();
                                (
                                    current.content_opacity,
                                    current.sidebar_opacity,
                                    current.rounded_corners,
                                )
                            };
                            if let Err(error) =
                                prepared.set_opacity(content_opacity, sidebar_opacity)
                            {
                                state_ui.report(error.to_string());
                                return;
                            }
                            prepared.set_rounded_corners(rounded_corners);
                            state_ui.watch(prepared.source_paths());
                            match install(prepared) {
                                Ok(()) => *state_ui.error.borrow_mut() = None,
                                Err(error) => state_ui.report(error.to_string()),
                            }
                        }
                        Ok(Err(Error::Cancelled)) | Err(task_manager::Error::Closed(_)) => {}
                        Ok(Err(error)) => state_ui.report(error.to_string()),
                        Err(error) => state_ui.report(error.to_string()),
                    }
                }
            }
        });

        let cancel = state.scope.token();
        drop(
            state
                .scope
                .spawn_named("Watch appearance files", async move {
                    loop {
                        let notified = tokio::select! {
                            _ = cancel.cancelled() => None,
                            value = changes.recv() => value,
                        };
                        let Some(()) = notified else {
                            break;
                        };
                        while changes.try_recv().is_ok() {}
                        match events_tx.try_send(ReloadEvent::FilesChanged) {
                            Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => {}
                            Err(mpsc::error::TrySendError::Closed(_)) => break,
                        }
                    }
                }),
        );
        Self {
            state,
            receiver: Some(receiver),
        }
    }

    pub fn configure(&self, appearance: Appearance) {
        let changed = *self.state.appearance.borrow() != appearance;
        *self.state.appearance.borrow_mut() = appearance;
        if changed {
            let paths = self.state.appearance.borrow().source_paths();
            self.state.watch(paths);
            self.state.request();
        }
    }

    /// Record an already-prepared palette and update watched sources without scheduling a
    /// redundant background reload.
    pub fn adopt(&self, prepared: &Prepared) {
        self.state
            .generation
            .set(self.state.generation.get().wrapping_add(1));
        drop(self.state.request_owner.borrow_mut().take());
        *self.state.appearance.borrow_mut() = prepared.appearance().clone();
        self.state.watch(prepared.source_paths());
        *self.state.error.borrow_mut() = None;
    }

    pub(crate) fn sync_opacity(&self, content: f32, sidebar: f32) {
        let mut appearance = self.state.appearance.borrow_mut();
        appearance.content_opacity = content;
        appearance.sidebar_opacity = sidebar;
    }

    pub(crate) fn sync_rounded_corners(&self, rounded: bool) {
        self.state.appearance.borrow_mut().rounded_corners = rounded;
    }

    pub fn refresh(&self) {
        self.state.request();
    }

    pub fn refresh_for_portal(&self, trigger: PortalRefresh) {
        if trigger.affects(&self.state.appearance.borrow()) {
            self.state.request();
        }
    }
}

impl State {
    fn watch(&self, paths: Vec<PathBuf>) {
        if let Some(sources) = self.sources.borrow_mut().as_mut()
            && let Err(error) = sources.set_paths(paths)
        {
            tracing::warn!(%error, "cannot watch appearance sources");
        }
    }

    fn request(&self) {
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        let appearance = self.appearance.borrow().clone();
        let desktop = self.desktop.snapshot();
        let child = self.scope.named_child("Prepare appearance reload");
        let cancel = child.token();
        let task = child.spawn_blocking_named("Read appearance palette", move || {
            appearance.prepare_for_desktop(&desktop, Some(&cancel))
        });
        let events = self.events.clone();
        drop(child.spawn_named("Deliver appearance reload", async move {
            let result = task.await;
            let _ = events
                .send(ReloadEvent::Prepared { generation, result })
                .await;
        }));
        let previous = self.request_owner.borrow_mut().replace(child);
        drop(previous);
    }

    fn report(&self, message: String) {
        if self.error.borrow().as_ref() != Some(&message) {
            tracing::warn!(%message, "theme refresh failed; keeping the last palette");
            *self.error.borrow_mut() = Some(message);
        }
    }
}
