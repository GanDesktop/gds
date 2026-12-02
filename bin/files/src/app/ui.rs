//! Native runtime services, appearance fallbacks, and shared UI initialization for Files.

use gds::{
    app::{
        Gds,
        bootstrap::{self, UiBootstrap},
    },
    service::task_manager::Scope,
};

use crate::{
    entities::preferences,
    shared::{APP_NAME, i18n},
};

/// Initializes global UI services, appearance, preferences, and logging options before
/// opening windows.
///
/// # Errors
/// Returns an error if base translations cannot be loaded or the built-in fallback theme fails
/// to initialize.
pub(super) fn setup(
    app: &Gds,
    tasks: &Scope,
    app_id: &'static str,
    mut startup: preferences::StartupRead,
) -> anyhow::Result<()> {
    let language = startup
        .preferences
        .language
        .unwrap_or_else(i18n::Language::detect);
    let catalog = i18n::prepare(language)
        .inspect_err(|error| tracing::error!("Cannot load application messages: {error}"))?;

    bootstrap::setup_ui(
        app,
        UiBootstrap {
            catalog,
            logs: Some(gds::ui::logs::Options {
                app_id: Some(app_id.into()),
                app_name: APP_NAME.into(),
                ignored_contexts: &["GdsTerminal", "Input", "textarea", "input"],
            }),
            settings_load_error: startup.notice.take(),
            appearance: &mut startup.preferences.appearance,
            font: &startup.preferences.font,
            animations_enabled: startup.preferences.animations_enabled,
        },
    )?;

    app.ui()
        .icon_theme()
        .apply_source(startup.preferences.icon_theme.clone());
    gds::ui::time::apply(startup.preferences.time_format);

    let service = preferences::Service::install_loaded(startup, tasks);
    bootstrap::observe_settings_errors(app, service.error());
    Ok(())
}
