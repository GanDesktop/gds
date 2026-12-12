//! Native runtime services, appearance fallbacks, and shared UI initialization for Files.

use gds::{
    app::{
        ApplicationService, Gds,
        bootstrap::{self, UiBootstrap},
    },
    service::{
        context_actions::{self, ScriptDiagnostic, ScriptsUpdate},
        plugins_js::{self, PluginCatalogUpdate, PluginDiagnostic, PluginRuntimeConfig},
        task_manager::Scope,
    },
    t_untracked,
    ui::notifications::{Level, Report},
};
use zgui::prelude::*;
use zgui::reactive::{RenderEffect, on_cleanup_local};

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

    let scripts = context_actions::ScriptsRegistry::start(
        tasks,
        context_actions::resolve_files_script_dirs(),
    );
    let plugins_js = plugins_js::PluginRegistry::start(
        tasks,
        plugins_js::resolve_files_plugin_dirs(),
        PluginRuntimeConfig::from_env(),
    );
    app.with(|| {
        ApplicationService::install(scripts.clone());
        ApplicationService::install(plugins_js.clone());
    });
    observe_script_diagnostics(app, scripts.subscribe());
    observe_plugin_diagnostics(app, plugins_js.subscribe());
    Ok(())
}

fn observe_script_diagnostics(app: &Gds, updates: tokio::sync::watch::Receiver<ScriptsUpdate>) {
    let app_for_fx = app.clone();
    let notifications = app.ui().notifications().clone();
    app.with(|| {
        let signal = zgui::tokio::watch_signal(updates);
        let fx = RenderEffect::new(move |prev: Option<Vec<ScriptDiagnostic>>| {
            let current = signal.get();
            if current.revision > 0 && !current.diagnostics.is_empty() {
                let previous = prev.as_deref().unwrap_or(&[]);
                let fresh: Vec<&ScriptDiagnostic> = current
                    .diagnostics
                    .iter()
                    .filter(|diag| !previous.contains(diag))
                    .collect();
                if let Some(first) = fresh.first() {
                    let file = first
                        .path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| first.path.display().to_string());
                    let message = if fresh.len() == 1 {
                        t_untracked!(
                            @app_for_fx,
                            "custom-scripts-warning",
                            file = file,
                            error = first.message.clone()
                        )
                    } else {
                        t_untracked!(
                            @app_for_fx,
                            "custom-scripts-warnings",
                            file = file,
                            error = first.message.clone(),
                            more = (fresh.len() - 1) as i64
                        )
                    };
                    notifications.report(Report::new(Level::Warning, message));
                }
            }
            current.diagnostics
        });
        on_cleanup_local(move || drop(fx));
    });
}

fn observe_plugin_diagnostics(
    app: &Gds,
    updates: tokio::sync::watch::Receiver<PluginCatalogUpdate>,
) {
    let app_for_fx = app.clone();
    let notifications = app.ui().notifications().clone();
    app.with(|| {
        let signal = zgui::tokio::watch_signal(updates);
        let fx = RenderEffect::new(move |prev: Option<Vec<PluginDiagnostic>>| {
            let current = signal.get();
            if current.revision > 0 && !current.diagnostics.is_empty() {
                let previous = prev.as_deref().unwrap_or(&[]);
                let fresh: Vec<&PluginDiagnostic> = current
                    .diagnostics
                    .iter()
                    .filter(|diag| !previous.contains(diag))
                    .collect();
                if let Some(first) = fresh.first() {
                    let file = first
                        .path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| first.path.display().to_string());
                    let message = if fresh.len() == 1 {
                        t_untracked!(
                            @app_for_fx,
                            "plugins-js-load-warning",
                            file = file,
                            error = first.message.clone()
                        )
                    } else {
                        t_untracked!(
                            @app_for_fx,
                            "plugins-js-load-warnings",
                            file = file,
                            error = first.message.clone(),
                            more = (fresh.len() - 1) as i64
                        )
                    };
                    notifications.report(Report::new(Level::Warning, message));
                }
            }
            current.diagnostics
        });
        on_cleanup_local(move || drop(fx));
    });
}
