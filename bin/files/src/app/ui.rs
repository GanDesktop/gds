//! Native runtime services, appearance fallbacks, and shared UI initialization for Files.

use gds::{
    app::Gds,
    service::task_manager::Scope,
    ui::notifications::{Level, Report},
};
use zgui::reactive::{RenderEffect, on_cleanup_local, prelude::*};

use crate::{
    entities::preferences,
    shared::{APP_NAME, i18n},
};

pub(super) struct Initializer {
    app: Gds,
}

impl Initializer {
    pub fn new(app: Gds) -> Self {
        Self { app }
    }

    /// Initializes global UI services, appearance, preferences, and logging options before
    /// opening windows.
    ///
    /// # Errors
    /// Returns an error if base translations cannot be loaded or the built-in fallback theme fails
    /// to initialize.
    pub fn run(
        &mut self,
        tasks: &Scope,
        app_id: &'static str,
        mut startup: preferences::StartupRead,
    ) -> anyhow::Result<()> {
        self.app
            .appearance()
            .motion()
            .set_enabled(startup.preferences.animations_enabled.unwrap_or(true));
        self.app.appearance().follow_system();
        self.app
            .ui()
            .icon_theme()
            .apply_source(startup.preferences.icon_theme.clone());
        if self.app.ui().logs().is_enabled() {
            gds::ui::logs::init(gds::ui::logs::Options {
                app_id: Some(app_id.into()),
                app_name: APP_NAME.into(),
                ignored_contexts: &["GdsTerminal", "Input", "textarea", "input"],
            });
        }

        self.install_i18n(startup.preferences.language)?;
        if let Some(notice) = startup.notice.take() {
            self.report_error(notice);
        }
        gds::ui::time::apply(startup.preferences.time_format);
        if let Some(notice) = self
            .app
            .appearance()
            .theme()
            .apply_startup(&mut startup.preferences.appearance)?
        {
            self.report_error(notice);
        }
        if let Some(notice) = self
            .app
            .appearance()
            .typography()
            .apply_startup(&startup.preferences.font)
        {
            self.report_error(notice);
        }
        self.app
            .appearance()
            .theme()
            .configure_hot_reload(startup.preferences.appearance.clone());
        self.install_preferences(startup, tasks);
        Ok(())
    }

    fn report_error(&self, message: String) {
        self.app
            .ui()
            .notifications()
            .report(Report::new(Level::Error, message));
    }

    /// # Errors
    /// Returns an error if the bundled Fluent catalog cannot be parsed.
    fn install_i18n(&mut self, language: Option<i18n::Language>) -> anyhow::Result<()> {
        let catalog = i18n::prepare(language.unwrap_or_else(i18n::Language::detect))
            .inspect_err(|error| tracing::error!("Cannot load application messages: {error}"))?;
        self.app.i18n().install_catalog(catalog);
        Ok(())
    }

    fn install_preferences(&mut self, startup: preferences::StartupRead, tasks: &Scope) {
        let service = preferences::Service::install_loaded(startup, tasks);
        let error_sig = service.error();
        let app = self.app.clone();
        let notifications = app.ui().notifications().clone();
        self.app.with(|| {
            let fx = RenderEffect::new(move |prev: Option<Option<String>>| {
                let current = error_sig.get();
                if let Some(message) = &current
                    && prev.as_ref().and_then(Option::as_ref) != Some(message)
                {
                    notifications.report(Report::new(
                        Level::Error,
                        gds::t_untracked!(@app, "settings-save-failed", error = message.clone()),
                    ));
                }
                current
            });
            on_cleanup_local(move || drop(fx));
        });
    }
}
