//! Shared native GUI application event-loop trait and root UI bootstrap sequence.

use std::{cell::RefCell, rc::Rc};

use zgui::{
    prelude::ExitPolicy,
    reactive::{LocalStorage, ReadSignal, RenderEffect, on_cleanup_local, prelude::*},
};

use super::{Gds, ProcessResources};
use crate::{
    appearance::{theme, typography},
    i18n::Catalog,
    t_untracked,
    ui::{
        logs,
        notifications::{Level, Report},
    },
};

/// Native `zgui` event-loop configuration shared by GDS GUI executables.
#[derive(Clone, Copy, Debug)]
pub struct EventLoopConfig {
    pub app_id: &'static str,
    pub exit_policy: Option<ExitPolicy>,
}

impl EventLoopConfig {
    pub const fn new(app_id: &'static str) -> Self {
        Self {
            app_id,
            exit_policy: None,
        }
    }

    pub const fn with_exit_policy(mut self, policy: ExitPolicy) -> Self {
        self.exit_policy = Some(policy);
        self
    }
}

/// A prepared native GUI application ready to enter the `zgui` event loop.
///
/// Implementing this trait lets [`enter`] enforce the shared UI-thread startup invariants in order:
/// 1. Install [`Gds`] from [`process`](Self::process).
/// 2. Bind OS termination signals (`SIGINT`/`SIGTERM`) to the root task scope.
/// 3. Call [`mount`](Self::mount), capturing any fatal startup error across the event-loop boundary.
pub trait Application: Sized + 'static {
    /// Window-system application ID and exit policy for this launch.
    fn event_loop(&self) -> EventLoopConfig;

    /// Shared process resources used to install [`Gds`] inside the reactive root.
    fn process(&self) -> &ProcessResources;

    /// Mount app-specific services, UI root state, initial windows, and background listeners on
    /// the UI thread.
    ///
    /// # Errors
    /// Any returned error is logged, surfaced out of [`enter`], and triggers immediate quit.
    fn mount(self, app: &Gds) -> anyhow::Result<()>;
}

/// Enters a windowless-primary `zgui` event loop for `app` and surfaces any UI-thread startup
/// error after the loop exits.
///
/// # Errors
/// Returns an error if the native event loop fails or if [`Application::mount`] returns an error.
pub fn enter<A: Application>(app: A) -> anyhow::Result<()> {
    let config = app.event_loop();
    let startup_error: Rc<RefCell<Option<anyhow::Error>>> = Rc::new(RefCell::new(None));
    let error_slot = startup_error.clone();

    let mut runner = zgui::app()
        .with_application_id(config.app_id)
        .without_primary_window();
    if let Some(policy) = config.exit_policy {
        runner = runner.with_exit_policy(policy);
    }

    let result = runner
        .with_context(move || {
            if let Err(error) = mount_in_context(app, true, true) {
                tracing::error!(app_id = config.app_id, %error, "Cannot start application");
                *error_slot.borrow_mut() = Some(error);
                Gds::current().tasks().request_quit();
            }
        })
        .run(|| ());

    result.map_err(anyhow::Error::msg)?;
    if let Some(error) = startup_error.borrow_mut().take() {
        return Err(error);
    }
    Ok(())
}

fn mount_in_context<A: Application>(
    launch: A,
    bind_signals: bool,
    process_lifetime: bool,
) -> anyhow::Result<()> {
    let gds = launch.process().install_gds_with_lifetime(process_lifetime);
    if bind_signals {
        gds.tasks().bind_termination_signals();
    }
    launch.mount(&gds)
}

#[cfg(test)]
pub(super) fn mount_for_test<A: Application>(launch: A) -> anyhow::Result<()> {
    mount_in_context(launch, false, false)
}

/// Shared UI-root initialization inputs applied in strict dependency order:
/// 1. Install the i18n [`Catalog`] so all subsequent notices localize properly.
/// 2. Register optional UI log-viewer [`logs::Options`] when memory logs are enabled.
/// 3. Report any startup settings load error via the shared `settings-load-failed` message.
/// 4. Apply theme (with fallback notice and hot-reload), typography, motion, and system-portal
///    following.
pub struct UiBootstrap<'a> {
    pub catalog: Catalog,
    pub logs: Option<logs::Options>,
    pub settings_load_error: Option<String>,
    pub appearance: &'a mut theme::Appearance,
    pub font: &'a typography::Preferences,
    pub animations_enabled: Option<bool>,
}

/// Applies the shared UI-root startup sequence on `app` before opening windows.
///
/// # Errors
/// Returns an error if the built-in fallback theme cannot be initialized.
pub fn setup_ui(app: &Gds, config: UiBootstrap<'_>) -> anyhow::Result<()> {
    app.i18n().install_catalog(config.catalog);

    if let Some(options) = config.logs
        && app.ui().logs().is_enabled()
    {
        logs::init(options);
    }

    if let Some(error) = config.settings_load_error {
        report_error(
            app,
            t_untracked!(@app, "settings-load-failed", error = error),
        );
    }

    if let Some(notice) = app.appearance().theme().apply_startup(config.appearance)? {
        report_error(app, notice);
    }
    app.appearance()
        .theme()
        .configure_hot_reload(config.appearance.clone());

    if let Some(notice) = app.appearance().typography().apply_startup(config.font) {
        report_error(app, notice);
    }

    app.appearance()
        .motion()
        .set_enabled(config.animations_enabled.unwrap_or(true));
    app.appearance().follow_system();
    Ok(())
}

/// Subscribes on the application reactive root to surface deduplicated settings persistence
/// failures as error notifications using the shared `settings-save-failed` message.
pub fn observe_settings_errors(app: &Gds, error_sig: ReadSignal<Option<String>, LocalStorage>) {
    let app_for_fx = app.clone();
    let notifications = app.ui().notifications().clone();
    app.with(|| {
        let fx = RenderEffect::new(move |prev: Option<Option<String>>| {
            let current = error_sig.get();
            if let Some(message) = &current
                && prev.as_ref().and_then(Option::as_ref) != Some(message)
            {
                notifications.report(Report::new(
                    Level::Error,
                    t_untracked!(@app_for_fx, "settings-save-failed", error = message.clone()),
                ));
            }
            current
        });
        on_cleanup_local(move || drop(fx));
    });
}

fn report_error(app: &Gds, message: String) {
    app.ui()
        .notifications()
        .report(Report::new(Level::Error, message));
}
