//! Native viewer startup. Empty screenshot pipelines exit before creating a window.
mod cli;
mod config;

use std::{process::ExitCode, rc::Rc};

use anyhow::Context as _;
use clap::Parser;
use gds::{
    app::{
        Gds, ProcessResources,
        bootstrap::{self, Application, EventLoopConfig, UiBootstrap},
    },
    i18n::{Catalog, Language},
    service::logs,
};
use zgui::prelude::*;

use crate::{entities::preferences, pages::workspace, shared::i18n};

pub fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("gds-images: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn start() -> anyhow::Result<()> {
    let config::StartupOutcome::Launch(config) = config::resolve_startup(&cli::Arguments::parse())?
    else {
        return Ok(());
    };
    let logs = logs::Session::start("warn,gds=debug,gds_images=debug", config.enable_logs)?;
    let process = Rc::new(
        ProcessResources::new(config.enable_logs, logs.store())
            .context("cannot start the application task supervisor")?,
    );
    process.run_scoped(|process| {
        let app = ImagesApp::boot(config, process)?;
        bootstrap::enter(app)
    })
}

struct ImagesApp {
    config: config::AppConfig,
    startup: preferences::StartupRead,
    catalog: Catalog,
    process: Rc<ProcessResources>,
}

impl ImagesApp {
    fn boot(config: config::AppConfig, process: &Rc<ProcessResources>) -> anyhow::Result<Self> {
        let mut startup = preferences::read_startup()?;
        preferences::normalize(&mut startup.preferences);
        let desktop_appearance = process.desktop_appearance.clone();
        process
            .supervisor
            .block_on_named("Boot Images", desktop_appearance.prime())?;
        let language = Language::detect();
        let catalog = Catalog::new(language, &[i18n::resource_for(language)])?;

        Ok(Self {
            config,
            startup,
            catalog,
            process: process.clone(),
        })
    }
}

impl Application for ImagesApp {
    fn event_loop(&self) -> EventLoopConfig {
        EventLoopConfig::new(self.config.app_id)
    }

    fn process(&self) -> &ProcessResources {
        &self.process
    }

    fn mount(mut self, gds: &Gds) -> anyhow::Result<()> {
        let app_id = self.config.app_id;
        let (title, app_name) = if self.config.is_capture {
            ("app-capture-title", "GDS Images (Capture)")
        } else {
            ("app-title", "GDS Images")
        };
        tracing::debug!(
            "ImagesProcess\n\
             └── ProcessResources\n\
             {}",
            self.process.describe_tree("    "),
        );
        bootstrap::setup_ui(
            gds,
            UiBootstrap {
                catalog: self.catalog,
                logs: self.config.enable_logs.then(|| gds::ui::logs::Options {
                    app_id: Some(app_id.into()),
                    app_name: app_name.into(),
                    ignored_contexts: &["Input", "textarea", "input"],
                }),
                settings_load_error: self.startup.notice.take(),
                appearance: &mut self.startup.preferences.appearance,
                font: &self.startup.preferences.font,
                animations_enabled: self.startup.preferences.animations_enabled,
            },
        )?;

        let tasks = self.process.supervisor.scope();
        let preferences = preferences::Service::install(self.startup, &tasks);
        bootstrap::observe_settings_errors(gds, preferences.error());

        let options =
            gds::ui::window::workspace_options(gds::i18n::text_untracked(title), Some(app_id));
        let mode = self.config.mode;
        let workflow = self.config.workflow;
        let is_capture = self.config.is_capture;
        use_windows().open(options, move || {
            workspace::mount(
                mode.clone(),
                workflow.clone(),
                is_capture,
                preferences.clone(),
            )
        });
        tracing::info!(
            version = env!("CARGO_PKG_VERSION"),
            build = env!("GDS_BUILD_TAG"),
            "Images ready"
        );
        Ok(())
    }
}
