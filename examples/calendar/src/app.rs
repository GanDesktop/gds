//! Desktop bootstrap, `org.freedesktop.Application` D-Bus single-instance handoff,
//! headless `--status-json` bar emitter, and headless E2E entrypoint.

mod cli;
#[cfg(feature = "calendar-demo-e2e")]
mod e2e;

use std::{cell::RefCell, path::PathBuf, process::ExitCode, rc::Rc};

use anyhow::Context as _;
use chrono::{Duration, NaiveDateTime, NaiveTime, TimeZone as _, Utc};
use clap::Parser as _;
use gds::{
    app::{
        Gds, ProcessResources,
        bootstrap::{self, Application, EventLoopConfig, UiBootstrap},
    },
    i18n::Language,
    service::logs,
    ui::notifications,
};
use zgui::prelude::*;

use crate::{
    entities::{CalendarStore, DateWindow, StatusBarSnapshot, VdirRepository},
    features::workspace_state::{
        CalendarController, CalendarPreferences, CalendarView, LaunchContext, PreferencesService,
        default_preferences_path, default_vdir_root, load_preferences_from_disk, open_or_seed,
    },
    pages::workspace,
    shared::{Catalog, catalog, parse_date_input},
};

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use crate::entities::{
    DelegateOutcome, DesktopActivation, SystemClockEvent, activation_token_from_env,
    register_session_application, try_delegate_to_running_instance, watch_system_bus,
};

pub use cli::APP_ID;

pub fn main() -> ExitCode {
    #[cfg(feature = "calendar-demo-e2e")]
    if let Some(result) = e2e::try_run() {
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("[calendar-e2e] fatal: {error:#}");
                ExitCode::FAILURE
            }
        };
    }

    match run_cli() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("gds-calendar: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run_cli() -> anyhow::Result<()> {
    let args = cli::Cli::parse();

    // Headless Wayland bar integration (`--status-json` / `--status-json-pretty`): zero GUI window.
    if args.status_json || args.status_json_pretty {
        return print_status_json(&args);
    }

    let logs = logs::Session::start("warn,gds=debug,calendar=debug", args.enable_logs)?;
    let process = Rc::new(
        ProcessResources::new(args.enable_logs, logs.store())
            .context("Start GDS Calendar task supervisor")?,
    );

    // Attempt single-instance delegation over `org.freedesktop.Application` (with Wayland
    // `XDG_ACTIVATION_TOKEN`) when running against the default profile; gracefully continue
    // standalone if no session D-Bus daemon or running instance exists.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if args.vdir.is_none() && !args.caldav_demo {
        let uris: Vec<String> = args
            .files
            .iter()
            .filter_map(|p| {
                let abs = p.canonicalize().unwrap_or_else(|_| p.clone());
                url::Url::from_file_path(abs).ok().map(Into::into)
            })
            .collect();
        let token = activation_token_from_env();
        if let Ok(Ok(DelegateOutcome::Forwarded)) = process.supervisor.block_on_named(
            "D-Bus Single-Instance Check",
            try_delegate_to_running_instance(&uris, None, token.as_deref()),
        ) {
            return Ok(());
        }
    }

    process.run_scoped(|process| {
        let app = CalendarApp::boot(args, process)?;
        bootstrap::enter(app)
    })
}

fn print_status_json(args: &cli::Cli) -> anyhow::Result<()> {
    let (prefs, _) = load_preferences_from_disk();
    let vdir_root = args.vdir.clone().unwrap_or_else(default_vdir_root);
    let (_repo, store, _) = open_or_seed(vdir_root)?;
    let zone = prefs.display_zone();
    let now = if let Some(date_str) = args.date.as_deref()
        && let Some(date) = parse_date_input(date_str)
    {
        let naive = NaiveDateTime::new(
            date,
            NaiveTime::from_hms_opt(13, 45, 0).unwrap_or(NaiveTime::MIN),
        );
        zone.from_local_datetime(&naive)
            .earliest()
            .map_or_else(|| naive.and_utc(), |dt| dt.with_timezone(&Utc))
    } else {
        Utc::now()
    };
    let anchor = now.with_timezone(&zone).date_naive();
    let window = DateWindow::new(anchor - Duration::days(1), anchor + Duration::days(2));
    let occs = store.occurrences(window, zone);
    let snapshot = StatusBarSnapshot::build(&occs, zone, now);
    if args.status_json_pretty {
        println!("{}", snapshot.to_json_pretty());
    } else {
        println!("{}", snapshot.to_json());
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn start_dbus_activation_listener(controller: CalendarController) {
    let Some(gds) = Gds::try_current() else {
        return;
    };
    let scope = gds.tasks().owner_scope("D-Bus Application Service");
    let (ui_tx, mut ui_rx) = tokio::sync::mpsc::unbounded_channel::<DesktopActivation>();
    drop(
        scope.spawn_cancellable_named("Register org.freedesktop.Application", async move {
            let Ok(mut reg) = register_session_application().await else {
                return;
            };
            while let Some(event) = reg.events.recv().await {
                if ui_tx.send(event).is_err() {
                    break;
                }
            }
        }),
    );
    zgui::reactive::spawn_local(async move {
        while let Some(event) = ui_rx.recv().await {
            controller.handle_desktop_activation(event);
        }
    });
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn start_system_bus_watcher(controller: CalendarController) {
    let Some(gds) = Gds::try_current() else {
        return;
    };
    let scope = gds.tasks().owner_scope("System Bus Clock Watcher");
    let (ui_tx, mut ui_rx) = tokio::sync::mpsc::unbounded_channel::<SystemClockEvent>();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    zgui::reactive::on_cleanup_local(move || {
        let _ = shutdown_tx.send(());
    });
    drop(
        scope.spawn_cancellable_named("Watch login1.PrepareForSleep & timedate1", async move {
            let _ = watch_system_bus(ui_tx, shutdown_rx).await;
        }),
    );
    zgui::reactive::spawn_local(async move {
        while let Some(event) = ui_rx.recv().await {
            controller.handle_system_clock_event(event);
        }
    });
}

struct CalendarApp {
    process: Rc<ProcessResources>,
    prefs: CalendarPreferences,
    prefs_error: Option<String>,
    config_path: Option<PathBuf>,
    repo: VdirRepository,
    store: CalendarStore,
    warnings: Vec<String>,
    catalog: Catalog,
    initial_view: CalendarView,
    initial_date: chrono::NaiveDate,
    cli_files: Vec<PathBuf>,
    auto_caldav_demo: bool,
    enable_logs: bool,
}

impl CalendarApp {
    fn boot(args: cli::Cli, process: &Rc<ProcessResources>) -> anyhow::Result<Self> {
        let (prefs, prefs_error) = load_preferences_from_disk();
        let config_path = default_preferences_path();
        let vdir_root = args.vdir.clone().unwrap_or_else(default_vdir_root);
        let (repo, store, warnings) = open_or_seed(vdir_root)?;
        let desktop_appearance = process.desktop_appearance.clone();
        process
            .supervisor
            .block_on_named("Boot GDS Calendar", desktop_appearance.prime())?;
        let language = prefs.language.unwrap_or_else(Language::detect);
        let catalog = catalog(language)?;

        Ok(Self {
            process: process.clone(),
            prefs,
            prefs_error,
            config_path,
            repo,
            store,
            warnings,
            catalog,
            initial_view: args.initial_view(),
            initial_date: args.initial_date(),
            cli_files: args.files,
            auto_caldav_demo: args.caldav_demo,
            enable_logs: args.enable_logs,
        })
    }
}

impl Application for CalendarApp {
    fn event_loop(&self) -> EventLoopConfig {
        EventLoopConfig::new(APP_ID)
    }

    fn process(&self) -> &ProcessResources {
        &self.process
    }

    fn mount(mut self, gds: &Gds) -> anyhow::Result<()> {
        bootstrap::setup_ui(
            gds,
            UiBootstrap {
                catalog: self.catalog,
                logs: self.enable_logs.then(|| gds::ui::logs::Options {
                    app_id: Some(APP_ID.into()),
                    app_name: "GDS Calendar".into(),
                }),
                settings_load_error: self.prefs_error.take(),
                appearance: &mut self.prefs.appearance,
                font: &self.prefs.font,
                animations_enabled: self.prefs.animations_enabled,
            },
        )?;

        for warning in &self.warnings {
            notifications::warning(warning.clone());
        }

        let options = gds::ui::window::workspace_options(
            gds::i18n::text_untracked("cal-title"),
            Some(APP_ID),
        );
        let prefs = self.prefs;
        let config_path = self.config_path;
        let repo_root = self.repo.root().to_path_buf();
        let repo_slot = Rc::new(RefCell::new(Some(self.repo)));
        let store = self.store;
        let initial_view = self.initial_view;
        let initial_date = self.initial_date;
        let cli_files = self.cli_files;
        let auto_caldav_demo = self.auto_caldav_demo;

        use_windows().open(options, move || {
            let prefs_svc = PreferencesService::new(prefs.clone(), config_path.clone());
            let repo = repo_slot
                .borrow_mut()
                .take()
                .unwrap_or_else(|| VdirRepository::new(repo_root.clone()));
            let controller = CalendarController::new(
                prefs_svc,
                repo,
                store.clone(),
                LaunchContext {
                    initial_view,
                    initial_date,
                    fixed_now: None,
                    cli_ics_files: cli_files.clone(),
                    auto_caldav_demo,
                    headless: false,
                },
            );
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            {
                start_dbus_activation_listener(controller);
                start_system_bus_watcher(controller);
            }
            workspace::mount(controller)
        });
        Ok(())
    }
}
