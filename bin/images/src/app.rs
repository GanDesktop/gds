//! Native viewer startup. Empty screenshot pipelines exit before creating a window.
mod cli;
mod config;

use std::{cell::RefCell, process::ExitCode, rc::Rc};

use clap::Parser;
use gds::{
    app::ProcessResources,
    i18n::{Catalog, Language},
    service::logs,
    ui::notifications::{Level, Report},
};
use zgui::{prelude::*, reactive::RenderEffect};

use crate::{entities::preferences, pages::workspace, shared::i18n};

pub fn run() -> ExitCode {
    match launch() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("gds-images: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn launch() -> anyhow::Result<()> {
    let config::StartupOutcome::Launch(config) = config::resolve_startup(&cli::Arguments::parse())?
    else {
        return Ok(());
    };
    let logs = logs::init_tracing("warn,gds=debug,gds_images=debug", config.enable_logs)?;
    let process = Rc::new(ProcessResources::new(config.enable_logs, logs)?);
    let tasks = process.supervisor.scope();
    let mut startup = preferences::read_startup()?;
    preferences::normalize(&mut startup.preferences);
    process
        .supervisor
        .block_on(process.desktop_appearance.prime())?;
    let language = Language::detect();
    let catalog = Catalog::new(language, &[i18n::resource_for(language)])?;
    let title = if config.is_capture {
        "app-capture-title"
    } else {
        "app-title"
    };
    let app_id = config.app_id;
    let ui_process = process.clone();
    let startup_error: Rc<RefCell<Option<anyhow::Error>>> = Rc::new(RefCell::new(None));
    let error_slot = startup_error.clone();
    let outcome = zgui::app()
        .without_primary_window()
        .with_application_id(app_id)
        .with_context(move || {
            let gds = ui_process.install_gds();
            gds.tasks().bind_termination_signals();
            gds.i18n().install_catalog(catalog);
            if config.enable_logs {
                let app_name = if config.is_capture {
                    "GDS Images (Capture)"
                } else {
                    "GDS Images"
                };
                gds::ui::logs::init(gds::ui::logs::Options {
                    app_id: Some(app_id.into()),
                    app_name: app_name.into(),
                    ignored_contexts: &["Input", "textarea", "input"],
                });
            }

            let report_error = |message: String| {
                gds.ui()
                    .notifications()
                    .report(Report::new(Level::Error, message));
            };
            if let Some(error) = startup.notice.take() {
                report_error(gds::t_untracked!("settings-load-failed", error = error));
            }
            let prefs = &mut startup.preferences;
            match gds
                .appearance()
                .theme()
                .apply_startup(&mut prefs.appearance)
            {
                Ok(Some(notice)) => report_error(notice),
                Ok(None) => {}
                Err(error) => {
                    tracing::error!(%error, "Cannot initialize theme");
                    *error_slot.borrow_mut() = Some(error.into());
                    gds.tasks().request_quit();
                    return;
                }
            }
            gds.appearance()
                .theme()
                .configure_hot_reload(prefs.appearance.clone());
            if let Some(notice) = gds.appearance().typography().apply_startup(&prefs.font) {
                report_error(notice);
            }
            gds.appearance()
                .motion()
                .set_enabled(prefs.animations_enabled.unwrap_or(true));
            gds.appearance().follow_system();

            let preferences = preferences::Service::install(startup, &tasks);
            let error_sig = preferences.error();
            let app = gds.clone();
            let notifications = app.ui().notifications().clone();
            gds.with(|| {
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
            let options =
                gds::ui::window::workspace_options(gds::i18n::text_untracked(title), Some(app_id));
            use_windows().open(options, move || {
                workspace::mount(
                    config.mode.clone(),
                    config.workflow.clone(),
                    config.is_capture,
                    preferences.clone(),
                )
            });
        })
        .run(|| ());
    process.supervisor.shutdown();
    outcome.map_err(|err| anyhow::anyhow!(err.to_string()))?;
    if let Some(error) = startup_error.borrow_mut().take() {
        return Err(error);
    }
    Ok(())
}
