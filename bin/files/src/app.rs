//! Files startup and native `zgui` application lifetime.

mod cli;
mod config;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod desktop;
mod ui;
mod windows;

use std::{cell::RefCell, process::ExitCode, rc::Rc, sync::Arc};

use anyhow::Context as _;
use clap::Parser;
use config::{Config, Mode};
use gds::{
    app::{Gds, ProcessResources},
    service::{
        logs::{self, Store},
        task_manager::Scope,
    },
};
use tokio::sync::mpsc;
use zgui::prelude::*;
use zgui::reactive::on_cleanup_local;

use crate::{
    entities::location::places::{Error as PlacesError, Places, Storage},
    features::{file_operations::transfer::PreviewSession, pick_files as picker},
};

pub(super) const APP_ID: &str = "io.github.GanDesktop.GdsFiles";
pub(super) const PICKER_APP_ID: &str = "io.github.GanDesktop.GdsFiles.Picker";
pub(super) const APP_NAME: &str = "Files";

pub(crate) fn run() -> ExitCode {
    #[cfg(feature = "files-e2e")]
    if let Ok(mode) = std::env::var("GDS_E2E_MODE")
        && matches!(mode.as_str(), "driven" | "gallery")
    {
        let gallery = mode == "gallery";
        let result = (|| -> anyhow::Result<_> {
            let logs = if gallery {
                logs::init_tracing("info,gds=debug,gds_files=debug", true)?
            } else {
                None
            };
            let process = Rc::new(FilesProcess::new(gallery, logs)?);
            futures_lite::future::block_on(
                process
                    .mime
                    .load_initial(&process.common.supervisor.scope()),
            )?;
            process.log_resources();
            let ui = process.clone();
            let result = crate::pages::workspace::e2e::run(
                &mode,
                move || ui.install_gds(),
                process.previews.clone(),
            );
            process.shutdown();
            Ok(result)
        })();
        return result.unwrap_or_else(|error| {
            eprintln!("Files E2E {mode} startup failed: {error:#}");
            ExitCode::FAILURE
        });
    }
    let arguments = cli::Arguments::parse();
    let picking = arguments.is_picker();
    match Bootstrap::init(arguments).and_then(Bootstrap::run_event_loop) {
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

/// Standalone headless windows bypass FilesProcess and explicitly install its MIME fixture.
#[cfg(test)]
pub(crate) fn with_test_mime(app: Gds) -> Gds {
    crate::entities::file::directory::MimeCatalog::with_fixture(&app);
    app
}

struct Bootstrap {
    config: Config,
    process: Rc<FilesProcess>,
}

struct FilesProcess {
    common: ProcessResources,
    previews: PreviewSession,
    mime: crate::entities::file::directory::MimeCatalog,
}

impl FilesProcess {
    fn new(inspect: bool, logs: Option<Store>) -> anyhow::Result<Self> {
        Ok(Self {
            common: ProcessResources::new(inspect, logs)
                .context("cannot start the application task supervisor")?,
            previews: PreviewSession::default(),
            mime: crate::entities::file::directory::MimeCatalog::new(),
        })
    }

    fn log_resources(&self) {
        tracing::debug!(
            concat!(
                "FilesProcess\n",
                "├── ProcessResources\n",
                "│   ├── Supervisor\n",
                "│   │   ├── Tokio Runtime\n",
                "│   │   └── Root Scope\n",
                "│   ├── Memory logs ({})\n",
                "│   ├── Desktop appearance snapshot\n",
                "│   ├── System fonts (Fontconfig and SVG database)\n",
                "│   ├── External thumbnail quota\n",
                "│   └── Keyring endpoint locks\n",
                "├── MIME catalog\n",
                "│   └── Current generation (database, ancestors, descriptions)\n",
                "└── Remote preview session",
            ),
            if self.common.logs.is_some() {
                "enabled"
            } else {
                "disabled"
            }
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

impl Bootstrap {
    fn init(arguments: cli::Arguments) -> anyhow::Result<Self> {
        let config = Config::load(arguments)?;
        let logs = logs::init_tracing("warn,gds=debug,gds_files=debug", config.enable_logs)?;
        let process = Rc::new(FilesProcess::new(config.enable_logs, logs)?);
        Ok(Self { config, process })
    }

    async fn prepare_io(
        mut config: Config,
        tasks: Scope,
        desktop_appearance: gds::appearance::DesktopAppearance,
        mime: crate::entities::file::directory::MimeCatalog,
    ) -> anyhow::Result<Option<PreparedIo>> {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let desktop =
            match desktop::DesktopIntegration::acquire(&config.mode, &mut config.notices).await? {
                desktop::Acquire::Delegated => return Ok(None),
                desktop::Acquire::Continue(desktop) => desktop,
            };
        let storage = Storage::start(config.state_path.clone(), &tasks);
        let load_places = async {
            if config.mode.needs_initial_window() {
                Some(storage.load(&tasks).await)
            } else {
                None
            }
        };
        let (loaded, (), places) = tokio::join!(
            mime.load_initial(&tasks),
            desktop_appearance.prime(),
            load_places
        );
        loaded?;
        Ok(Some(PreparedIo {
            config,
            storage,
            places,
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            desktop,
        }))
    }

    fn run_event_loop(self) -> anyhow::Result<Option<picker::Outcome>> {
        let Self {
            mut config,
            process,
        } = self;
        let outcome = match &mut config.mode {
            Mode::Picker { options, .. } => Some(options.bind_outcome()),
            _ => None,
        };
        let app_id = if outcome.is_some() {
            PICKER_APP_ID
        } else {
            APP_ID
        };
        let tasks = process.common.supervisor.scope();
        let ui_process = process.clone();
        let startup_error: Rc<RefCell<Option<anyhow::Error>>> = Rc::new(RefCell::new(None));
        let error_slot = startup_error.clone();

        let result = zgui::app()
            .with_application_id(app_id)
            .without_primary_window()
            .with_exit_policy(ExitPolicy::Explicit)
            .with_context(move || {
                let app = ui_process.install_gds();
                let previews = ui_process.previews.clone();
                Self::bind_signals(&tasks);
                let mount_tasks = tasks.clone();
                app.tasks().spawn_ui(
                    "Start Files services",
                    Self::prepare_io(
                        config,
                        tasks.clone(),
                        ui_process.common.desktop_appearance.clone(),
                        ui_process.mime.clone(),
                    ),
                    move |prepared| {
                        if mount_tasks.token().is_cancelled() {
                            return;
                        }
                        let result = (|| {
                            let Some(prepared) = prepared?? else {
                                if let Some(windows) = try_use_windows() {
                                    windows.quit();
                                }
                                return Ok(());
                            };
                            ui_process.log_resources();
                            prepared.mount(&mount_tasks, previews)
                        })();
                        if let Err(error) = result {
                            tracing::error!(%error, "Cannot start Files");
                            *error_slot.borrow_mut() = Some(error);
                            if let Some(windows) = try_use_windows() {
                                windows.quit();
                            }
                        }
                    },
                );
            })
            .run(|| ());

        process.shutdown();
        result.map_err(|error| anyhow::anyhow!(error.to_string()))?;
        if let Some(error) = startup_error.borrow_mut().take() {
            return Err(error);
        }
        Ok(outcome.map(|slot| slot.get()))
    }

    fn bind_signals(tasks: &Scope) {
        #[cfg(unix)]
        {
            let (tx, rx) = mpsc::channel(1);
            zgui::tokio::spawn_receiver(rx, |()| {
                if let Some(windows) = try_use_windows() {
                    windows.quit();
                }
            });
            let cancel = tasks.token();
            let watcher = tasks.spawn_named("Listen for termination signals", async move {
                let mut terminate =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
                let mut interrupt =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
                enum Event {
                    Cancelled,
                    Terminate,
                }
                let event = tokio::select! {
                    _ = cancel.cancelled() => Event::Cancelled,
                    _ = terminate.recv() => Event::Terminate,
                    _ = interrupt.recv() => Event::Terminate,
                };
                if matches!(event, Event::Terminate) {
                    let _ = tx.send(()).await;
                }
                Ok::<_, std::io::Error>(())
            });
            zgui::task::spawn_local(async move {
                if let Err(error) = watcher
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|result| result.map_err(|error| error.to_string()))
                {
                    tracing::error!(%error, "cannot listen for termination signals");
                }
            });
        }
    }
}

struct PreparedIo {
    config: Config,
    storage: Arc<Storage>,
    places: Option<Result<Places, PlacesError>>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    desktop: Option<desktop::DesktopIntegration>,
}

impl PreparedIo {
    fn mount(self, tasks: &Scope, previews: PreviewSession) -> anyhow::Result<()> {
        let Self {
            mut config,
            storage,
            places,
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            desktop,
        } = self;
        ui::Initializer::new(Gds::current()).run(tasks, config.startup, &mut config.notices)?;
        storage.install_directory_icons();
        previews.spawn_startup_sweep(tasks);
        let windows = windows::Host::new(
            previews,
            tasks.clone(),
            config.home,
            storage,
            config.notices,
            config.mode.keep_alive(),
        );
        match (config.mode, places) {
            (
                Mode::Browser {
                    start, locations, ..
                },
                Some(places),
            ) => windows.open_initial(places, start, locations, None),
            (Mode::Picker { start, options }, Some(places)) => {
                windows.open_initial(places, start, Vec::new(), Some(options))
            }
            _ => {}
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if let Some(desktop) = desktop {
            desktop.listen(tasks, windows.clone());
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
