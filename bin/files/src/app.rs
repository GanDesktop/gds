//! Files startup and native `zgui` application lifetime.

mod cli;
mod config;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod desktop;
mod ui;
mod windows;

use std::{cell::RefCell, path::PathBuf, process::ExitCode, rc::Rc, sync::Arc};

use anyhow::Context as _;
use clap::Parser;
use config::{Config, Mode};
use gds::{
    app::{Gds, ProcessResources},
    service::{
        logs::{self, Store},
        task_manager::Scope,
    },
    ui::notifications::{Level, Report},
};
use zgui::prelude::*;
use zgui::reactive::on_cleanup_local;

use crate::{
    entities::{
        file::directory::MimeCatalog,
        location::{
            Location,
            places::{Error as PlacesError, Places, Storage},
        },
        preferences,
    },
    features::{file_operations::PreviewSession, pick_files as picker},
    shared::{APP_ID, PICKER_APP_ID},
};

pub(crate) fn run() -> ExitCode {
    #[cfg(feature = "files-e2e")]
    if let Some(code) = try_run_e2e() {
        return code;
    }

    let arguments = cli::Arguments::parse();
    let picking = arguments.is_picker();
    match launch(arguments) {
        Ok(Some(outcome)) => ExitCode::from(outcome),
        Ok(None) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("gds-files: {error:#}");
            if picking {
                ExitCode::from(picker::Outcome::Failed)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(feature = "files-e2e")]
fn try_run_e2e() -> Option<ExitCode> {
    let mode = std::env::var("GDS_E2E_MODE").ok()?;
    let gallery = match mode.as_str() {
        "driven" => false,
        "gallery" => true,
        _ => return None,
    };
    Some(run_e2e(&mode, gallery).unwrap_or_else(|error| {
        eprintln!("Files E2E {mode} startup failed: {error:#}");
        ExitCode::FAILURE
    }))
}

#[cfg(feature = "files-e2e")]
fn run_e2e(mode: &str, gallery: bool) -> anyhow::Result<ExitCode> {
    if gallery && crate::pages::workspace::e2e::reexec_gallery_sandbox()? {
        return Ok(ExitCode::SUCCESS);
    }
    let logs = if gallery {
        logs::init_tracing("info,gds=debug,gds_files=debug", true)?
    } else {
        None
    };
    let process = Rc::new(FilesProcess::new(gallery, logs)?);
    let result = drive_e2e(mode, &process);
    process.shutdown();
    result
}

#[cfg(feature = "files-e2e")]
fn drive_e2e(mode: &str, process: &Rc<FilesProcess>) -> anyhow::Result<ExitCode> {
    let scope = process.common.supervisor.scope();
    process.common.supervisor.block_on_named(
        "Load initial MIME database",
        process.mime.load_initial(&scope),
    )??;
    process.log_resources();
    let ui = process.clone();
    Ok(crate::pages::workspace::e2e::run(
        mode,
        move || ui.install_gds(),
        process.previews.clone(),
    ))
}

fn launch(arguments: cli::Arguments) -> anyhow::Result<Option<picker::Outcome>> {
    let config = Config::load(arguments)?;
    let logs = logs::init_tracing("warn,gds=debug,gds_files=debug", config.enable_logs)?;
    let process = Rc::new(FilesProcess::new(config.enable_logs, logs)?);
    let outcome = run_event_loop(config, &process);
    process.shutdown();
    outcome
}

fn run_event_loop(
    config: Config,
    process: &Rc<FilesProcess>,
) -> anyhow::Result<Option<picker::Outcome>> {
    let Some(prepared) = prepare_launch(config, process)? else {
        return Ok(None);
    };
    let app_id = prepared.app_id();
    let outcome = prepared.picker_outcome();
    let ui_process = process.clone();
    let startup_error: Rc<RefCell<Option<anyhow::Error>>> = Rc::new(RefCell::new(None));
    let error_slot = startup_error.clone();

    let result = zgui::app()
        .with_application_id(app_id)
        .without_primary_window()
        .with_exit_policy(ExitPolicy::Explicit)
        .with_context(move || {
            let app = ui_process.install_gds();
            app.tasks().bind_termination_signals();
            ui_process.log_resources();
            if let Err(error) = prepared.mount(&app, ui_process.previews.clone()) {
                tracing::error!(%error, "Cannot start Files");
                *error_slot.borrow_mut() = Some(error);
                app.tasks().request_quit();
            }
        })
        .run(|| ());

    result.map_err(anyhow::Error::msg)?;
    if let Some(error) = startup_error.borrow_mut().take() {
        return Err(error);
    }
    Ok(outcome.map(|slot| slot.get()))
}

fn prepare_launch(
    config: Config,
    process: &FilesProcess,
) -> anyhow::Result<Option<PreparedLaunch>> {
    let scope = process.common.supervisor.scope();
    let desktop_appearance = process.common.desktop_appearance.clone();
    let mime = process.mime.clone();
    process.common.supervisor.block_on_named(
        "Prepare Files startup",
        PreparedLaunch::prepare(config, scope, desktop_appearance, mime),
    )?
}

struct FilesProcess {
    common: ProcessResources,
    previews: PreviewSession,
    mime: MimeCatalog,
}

impl FilesProcess {
    fn new(inspect: bool, logs: Option<Store>) -> anyhow::Result<Self> {
        Ok(Self {
            common: ProcessResources::new(inspect, logs)
                .context("cannot start the application task supervisor")?,
            previews: PreviewSession::default(),
            mime: MimeCatalog::new(),
        })
    }

    fn log_resources(&self) {
        tracing::debug!(
            "FilesProcess\n\
             ├── ProcessResources\n\
             {}\
             ├── MIME catalog\n\
             │   └── Current generation (database, ancestors, descriptions)\n\
             └── Remote preview session",
            self.common.describe_tree("│   "),
        );
    }

    fn install_gds(&self) -> Gds {
        let app = self.common.install_gds();
        self.mime.install(&app);
        app
    }

    fn shutdown(&self) {
        self.common.supervisor.shutdown();
        self.previews.cleanup();
    }
}

struct PreparedLaunch {
    home: PathBuf,
    startup: preferences::StartupRead,
    storage: Arc<Storage>,
    mode: PreparedMode,
    desktop_notice: Option<String>,
}

enum PreparedMode {
    Browser {
        start: PathBuf,
        locations: Vec<Location>,
        places: Result<Places, PlacesError>,
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        desktop: Option<desktop::DesktopIntegration>,
    },
    Picker {
        start: PathBuf,
        options: picker::Options,
        places: Result<Places, PlacesError>,
    },
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    Service {
        desktop: desktop::DesktopIntegration,
    },
}

impl PreparedMode {
    fn app_id(&self) -> &'static str {
        match self {
            Self::Picker { .. } => PICKER_APP_ID,
            Self::Browser { .. } => APP_ID,
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            Self::Service { .. } => APP_ID,
        }
    }

    fn keep_alive(&self) -> bool {
        match self {
            Self::Browser { .. } | Self::Picker { .. } => false,
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            Self::Service { .. } => true,
        }
    }
}

impl PreparedLaunch {
    async fn prepare(
        config: Config,
        tasks: Scope,
        desktop_appearance: gds::appearance::DesktopAppearance,
        mime: MimeCatalog,
    ) -> anyhow::Result<Option<Self>> {
        let Config {
            home,
            state_path,
            startup,
            mode,
            ..
        } = config;

        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let (desktop, desktop_notice) = match desktop::DesktopIntegration::acquire(&mode).await? {
            desktop::Acquire::Delegated => return Ok(None),
            desktop::Acquire::Owned(desktop) => (Some(desktop), None),
            desktop::Acquire::Standalone { notice } => (None, notice),
        };
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let desktop_notice = None;

        let storage = Storage::start(state_path, &tasks);
        let mode = match mode {
            Mode::Browser {
                start, locations, ..
            } => {
                let (loaded, (), places) = tokio::join!(
                    mime.load_initial(&tasks),
                    desktop_appearance.prime(),
                    storage.load(&tasks),
                );
                loaded?;
                PreparedMode::Browser {
                    start,
                    locations,
                    places,
                    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                    desktop,
                }
            }
            Mode::Picker { start, mut options } => {
                options.bind_outcome();
                let (loaded, (), places) = tokio::join!(
                    mime.load_initial(&tasks),
                    desktop_appearance.prime(),
                    storage.load(&tasks),
                );
                loaded?;
                PreparedMode::Picker {
                    start,
                    options,
                    places,
                }
            }
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            Mode::Service => {
                let (loaded, ()) =
                    tokio::join!(mime.load_initial(&tasks), desktop_appearance.prime());
                loaded?;
                PreparedMode::Service {
                    desktop: desktop.expect("service mode requires session-bus ownership"),
                }
            }
        };

        Ok(Some(Self {
            home,
            startup,
            storage,
            mode,
            desktop_notice,
        }))
    }

    fn app_id(&self) -> &'static str {
        self.mode.app_id()
    }

    fn picker_outcome(&self) -> Option<picker::OutcomeSlot> {
        match &self.mode {
            PreparedMode::Picker { options, .. } => options.outcome.clone(),
            PreparedMode::Browser { .. } => None,
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            PreparedMode::Service { .. } => None,
        }
    }

    fn mount(self, app: &Gds, previews: PreviewSession) -> anyhow::Result<()> {
        let app_id = self.app_id();
        let keep_alive = self.mode.keep_alive();
        let Self {
            home,
            startup,
            storage,
            mode,
            desktop_notice,
        } = self;

        let tasks = app.tasks().scope();
        ui::Initializer::new(app.clone()).run(&tasks, app_id, startup)?;
        if let Some(notice) = desktop_notice {
            app.ui()
                .notifications()
                .report(Report::new(Level::Error, notice));
        }
        storage.install_directory_icons();
        previews.spawn_startup_sweep(&tasks);
        let windows =
            windows::Host::new(app_id, previews, tasks.clone(), home, storage, keep_alive);
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let desktop = match mode {
            PreparedMode::Browser {
                start,
                locations,
                places,
                desktop,
            } => {
                windows.open_initial(places, start, locations, None);
                desktop
            }
            PreparedMode::Picker {
                start,
                options,
                places,
            } => {
                windows.open_initial(places, start, Vec::new(), Some(options));
                None
            }
            PreparedMode::Service { desktop } => Some(desktop),
        };
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        match mode {
            PreparedMode::Browser {
                start,
                locations,
                places,
            } => windows.open_initial(places, start, locations, None),
            PreparedMode::Picker {
                start,
                options,
                places,
            } => windows.open_initial(places, start, Vec::new(), Some(options)),
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if let Some(desktop) = desktop {
            desktop.listen(&tasks, windows.clone());
        }
        on_cleanup_local(move || drop(windows));
        tracing::info!(
            version = env!("CARGO_PKG_VERSION"),
            build = env!("GDS_BUILD_TAG"),
            "Files ready"
        );
        Ok(())
    }
}
