//! Files startup and native `zgui` application lifetime.

mod cli;
mod config;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod desktop;
#[cfg(feature = "files-e2e")]
mod e2e;
mod ui;
mod windows;

use std::{path::PathBuf, process::ExitCode, rc::Rc, sync::Arc};

use anyhow::Context as _;
use clap::Parser;
use config::{Config, Mode};
use gds::{
    app::{
        Gds, ProcessResources,
        bootstrap::{self, Application, EventLoopConfig},
    },
    service::logs::{self, Store},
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

pub(crate) fn main() -> ExitCode {
    #[cfg(feature = "files-e2e")]
    if let Some(code) = e2e::try_run() {
        return code;
    }

    let arguments = cli::Arguments::parse();
    if arguments.print_plugin_types {
        print!("{}", gds::service::plugins_js::PLUGIN_TYPES_DTS);
        return ExitCode::SUCCESS;
    }
    let picking = arguments.is_picker();
    match start(arguments) {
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

fn start(arguments: cli::Arguments) -> anyhow::Result<Option<picker::Outcome>> {
    let config = Config::load(arguments)?;
    let logs = logs::Session::start("warn,gds=debug,gds_files=debug", config.enable_logs)?;
    let process = Rc::new(FilesProcess::new(config.enable_logs, logs.store())?);
    process.run_scoped(|process| {
        let Some(app) = FilesApp::boot(config, process)? else {
            return Ok(None);
        };
        let outcome = app.picker_outcome();
        bootstrap::enter(app)?;
        Ok(outcome.map(|slot| slot.get()))
    })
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

    fn run_scoped<R>(self: &Rc<Self>, body: impl FnOnce(&Rc<Self>) -> R) -> R {
        let result = body(self);
        self.common.supervisor.shutdown();
        self.previews.cleanup();
        result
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
}

struct FilesApp {
    process: Rc<FilesProcess>,
    home: PathBuf,
    startup: preferences::StartupRead,
    storage: Arc<Storage>,
    mode: BootMode,
    desktop_notice: Option<String>,
}

enum BootMode {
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

impl BootMode {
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

impl FilesApp {
    fn boot(config: Config, process: &Rc<FilesProcess>) -> anyhow::Result<Option<Self>> {
        let tasks = process.common.supervisor.scope();
        let desktop_appearance = process.common.desktop_appearance.clone();
        let mime = process.mime.clone();

        process
            .common
            .supervisor
            .block_on_named("Boot Files", async move {
                let Config {
                    home,
                    state_path,
                    startup,
                    mode,
                    ..
                } = config;

                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                let (desktop, desktop_notice) =
                    match desktop::DesktopIntegration::acquire(&mode).await? {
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
                        BootMode::Browser {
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
                        BootMode::Picker {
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
                        BootMode::Service {
                            desktop: desktop.expect("service mode requires session-bus ownership"),
                        }
                    }
                };

                Ok(Some(Self {
                    process: process.clone(),
                    home,
                    startup,
                    storage,
                    mode,
                    desktop_notice,
                }))
            })?
    }

    fn picker_outcome(&self) -> Option<picker::OutcomeSlot> {
        match &self.mode {
            BootMode::Picker { options, .. } => options.outcome.clone(),
            BootMode::Browser { .. } => None,
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            BootMode::Service { .. } => None,
        }
    }
}

impl Application for FilesApp {
    fn event_loop(&self) -> EventLoopConfig {
        EventLoopConfig::new(self.mode.app_id()).with_exit_policy(ExitPolicy::Explicit)
    }

    fn process(&self) -> &ProcessResources {
        &self.process.common
    }

    fn mount(self, app: &Gds) -> anyhow::Result<()> {
        self.process.log_resources();
        self.process.mime.install(app);
        let app_id = self.mode.app_id();
        let keep_alive = self.mode.keep_alive();
        let previews = self.process.previews.clone();
        let Self {
            home,
            startup,
            storage,
            mode,
            desktop_notice,
            ..
        } = self;

        let tasks = app.tasks().scope();
        ui::setup(app, &tasks, app_id, startup)?;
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
            BootMode::Browser {
                start,
                locations,
                places,
                desktop,
            } => {
                windows.open_initial(places, start, locations, None);
                desktop
            }
            BootMode::Picker {
                start,
                options,
                places,
            } => {
                windows.open_initial(places, start, Vec::new(), Some(options));
                None
            }
            BootMode::Service { desktop } => Some(desktop),
        };
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        match mode {
            BootMode::Browser {
                start,
                locations,
                places,
            } => windows.open_initial(places, start, locations, None),
            BootMode::Picker {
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
