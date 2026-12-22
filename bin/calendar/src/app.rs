//! Desktop bootstrap, `org.freedesktop.Application` D-Bus single-instance handoff,
//! headless `--status-json` bar emitter, and headless E2E entrypoint.

mod cli;
#[cfg(feature = "calendar-e2e")]
mod e2e;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod ipc_bridge;
mod ipc_client;

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    process::ExitCode,
    rc::Rc,
    sync::Arc,
};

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
    entities::{
        AccountsRegistry, CalendarStore, DateWindow, StatusBarSnapshot, VdirRepository,
        default_reminder_state_path, default_socket_path,
    },
    features::{
        daemon::{
            DaemonCommand, ReminderActorConfig, ReminderNotifier, run_headless_daemon,
            run_reminder_actor, spawn_vdir_reload_forwarder, sync_enabled_accounts_once,
        },
        workspace_state::{
            CalendarController, CalendarPreferences, CalendarView, LaunchContext,
            PreferencesService, default_preferences_path, default_vdir_root,
            load_preferences_from_disk, open_vdir,
        },
    },
    pages::workspace,
    shared::{Catalog, catalog, parse_date_input},
};

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use crate::entities::{
    DelegateOutcome, DesktopActivation, SystemClockEvent, TrayCommand, activation_token_from_env,
    decode_reminder_action_target, register_session_application, register_session_tray,
    try_delegate_to_running_instance, watch_system_bus,
};

pub use cli::APP_ID;

pub fn main() -> ExitCode {
    #[cfg(feature = "calendar-e2e")]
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

    if let Some(ref cmd) = args.command {
        match ipc_client::run_subcommand(&args, cmd, &process)? {
            ipc_client::SubcommandOutcome::Handled => return Ok(()),
            ipc_client::SubcommandOutcome::LaunchDaemon => return run_daemon(&args, &process),
            ipc_client::SubcommandOutcome::LaunchGui => {}
        }
    }

    if args.daemon {
        return run_daemon(&args, &process);
    }

    // Attempt single-instance delegation over `org.freedesktop.Application` (with Wayland
    // `XDG_ACTIVATION_TOKEN`) when running against the default profile; gracefully continue
    // standalone if no session D-Bus daemon or running instance exists.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if args.vdir.is_none() && args.socket.is_none() && !args.caldav_demo {
        let uris: Vec<String> = args
            .files
            .iter()
            .filter_map(|p| {
                let abs = p.canonicalize().unwrap_or_else(|_| p.clone());
                url::Url::from_file_path(abs).ok().map(Into::into)
            })
            .collect();
        let action = if args.new_event {
            Some("new-event")
        } else if args.today {
            Some("today")
        } else {
            None
        };
        let token = activation_token_from_env();
        if let Ok(Ok(DelegateOutcome::Forwarded)) = process.supervisor.block_on_named(
            "D-Bus Single-Instance Check",
            try_delegate_to_running_instance(&uris, action, token.as_deref()),
        ) {
            return Ok(());
        }
    }

    process.run_scoped(|process| {
        let app = CalendarApp::boot(args, process)?;
        bootstrap::enter(app)
    })
}

fn run_daemon(args: &cli::Cli, process: &ProcessResources) -> anyhow::Result<()> {
    let (prefs, _) = load_preferences_from_disk();
    let vdir_root = args.vdir.clone().unwrap_or_else(default_vdir_root);
    let accounts_path = AccountsRegistry::default_accounts_path();
    let reminder_state_path =
        default_reminder_state_path().unwrap_or_else(|| vdir_root.join(".reminders.json"));
    let socket_path = args.socket.clone().unwrap_or_else(default_socket_path);
    process.supervisor.block_on_named(
        "GDS Calendar Daemon",
        run_headless_daemon(
            vdir_root,
            accounts_path,
            reminder_state_path,
            prefs.display_zone(),
            socket_path,
            process.supervisor.scope().clone(),
        ),
    )?
}

fn print_status_json(args: &cli::Cli) -> anyhow::Result<()> {
    let (prefs, _) = load_preferences_from_disk();
    let vdir_root = args.vdir.clone().unwrap_or_else(default_vdir_root);
    let (_repo, store, _) = open_vdir(vdir_root, args.demo_seed)?;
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
struct BackgroundBridge {
    active_window: Rc<RefCell<Option<zgui::runtime::WindowHandle>>>,
    active_ctrl: Rc<RefCell<Option<CalendarController>>>,
    quitting: Rc<Cell<bool>>,
    ipc_hiding: Rc<Cell<bool>>,
    open_window: Rc<RefCell<Option<Rc<dyn Fn()>>>>,
    daemon_tx: tokio::sync::mpsc::Sender<DaemonCommand>,
    _vdir_sub: Option<gds::service::desktop::watch::WatchSubscription>,
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn start_background_services(
    gds: &Gds,
    vdir_root: PathBuf,
    display_tz: chrono_tz::Tz,
    socket_path: PathBuf,
) -> BackgroundBridge {
    use gds::service::desktop::{NotificationActionEvent, watch_notification_actions};

    let active_window: Rc<RefCell<Option<zgui::runtime::WindowHandle>>> =
        Rc::new(RefCell::new(None));
    let active_ctrl: Rc<RefCell<Option<CalendarController>>> = Rc::new(RefCell::new(None));
    let quitting = Rc::new(Cell::new(false));
    let ipc_hiding = Rc::new(Cell::new(false));
    let open_window: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));

    let (daemon_tx, daemon_rx) = tokio::sync::mpsc::channel::<DaemonCommand>(64);
    let rem_scope = gds.tasks().owner_scope("Calendar Live Reminders");
    let reminder_state_path =
        default_reminder_state_path().unwrap_or_else(|| vdir_root.join(".reminders.json"));

    ipc_bridge::start_gui_ipc_server(
        gds,
        socket_path,
        ipc_bridge::GuiIpcContext {
            active_window: Rc::clone(&active_window),
            active_ctrl: Rc::clone(&active_ctrl),
            open_window: Rc::clone(&open_window),
            ipc_hiding: Rc::clone(&ipc_hiding),
            daemon_tx: daemon_tx.clone(),
            vdir_root: vdir_root.clone(),
            accounts_path: AccountsRegistry::default_accounts_path(),
            reminder_state_path: reminder_state_path.clone(),
            display_tz,
        },
    );

    let (tray_handle_slot, mut tray_ui_rx) = {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<TrayCommand>();
        let slot: Arc<std::sync::Mutex<Option<crate::entities::TrayHandle>>> =
            Arc::new(std::sync::Mutex::new(None));
        let slot_for_task = Arc::clone(&slot);
        let tray_scope = gds.tasks().owner_scope("Calendar SNI Tray");
        drop(
            tray_scope.spawn_cancellable_named("Register SNI system tray", async move {
                let Ok((handle, mut cmd_rx)) = register_session_tray().await else {
                    return;
                };
                if let Ok(mut guard) = slot_for_task.lock() {
                    *guard = Some(handle);
                }
                while let Some(cmd) = cmd_rx.recv().await {
                    if tx.send(cmd).is_err() {
                        break;
                    }
                }
            }),
        );
        (slot, rx)
    };

    let on_summary: Arc<dyn Fn(crate::entities::TraySummary) + Send + Sync> =
        Arc::new(move |summary| {
            if let Ok(guard) = tray_handle_slot.lock()
                && let Some(handle) = guard.as_ref()
            {
                handle.update_summary(summary);
            }
        });
    let actor_cfg = ReminderActorConfig {
        vdir_root: vdir_root.clone(),
        reminder_state_path,
        display_tz,
        periodic_tick_secs: Some(60),
    };
    let vdir_sub = spawn_vdir_reload_forwarder(&rem_scope, vdir_root.clone(), daemon_tx.clone());
    drop(
        rem_scope.spawn_cancellable_named("Live VALARM reminder actor", async move {
            run_reminder_actor(
                actor_cfg,
                daemon_rx,
                ReminderNotifier::Portal,
                Arc::new(Utc::now),
                Some(on_summary),
            )
            .await;
        }),
    );

    // D-Bus single-instance activation listener.
    let (act_tx, mut act_rx) = tokio::sync::mpsc::unbounded_channel::<DesktopActivation>();
    let act_scope = gds.tasks().owner_scope("D-Bus Application Service");
    drop(
        act_scope.spawn_cancellable_named("Register org.freedesktop.Application", async move {
            let Ok(mut reg) = register_session_application().await else {
                return;
            };
            while let Some(event) = reg.events.recv().await {
                if act_tx.send(event).is_err() {
                    break;
                }
            }
        }),
    );
    let ctrl_for_act = Rc::clone(&active_ctrl);
    let open_for_act = Rc::clone(&open_window);
    zgui::reactive::spawn_local(async move {
        while let Some(event) = act_rx.recv().await {
            if ctrl_for_act.borrow().is_none()
                && let Some(opener) = open_for_act.borrow().clone()
            {
                opener();
            }
            if let Some(ctrl) = *ctrl_for_act.borrow() {
                ctrl.handle_desktop_activation(event);
            }
        }
    });

    // System bus suspend/resume & timezone watcher.
    let (sys_tx, mut sys_rx) = tokio::sync::mpsc::unbounded_channel::<SystemClockEvent>();
    let (sys_shutdown_tx, sys_shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    zgui::reactive::on_cleanup_local(move || {
        let _ = sys_shutdown_tx.send(());
    });
    let sys_scope = gds.tasks().owner_scope("System Bus Clock Watcher");
    drop(sys_scope.spawn_cancellable_named(
        "Watch login1.PrepareForSleep & timedate1",
        async move {
            let _ = watch_system_bus(sys_tx, sys_shutdown_rx).await;
        },
    ));
    let ctrl_for_sys = Rc::clone(&active_ctrl);
    let tx_for_sys = daemon_tx.clone();
    zgui::reactive::spawn_local(async move {
        while let Some(event) = sys_rx.recv().await {
            let daemon_cmd = match &event {
                SystemClockEvent::ResumedFromSleep => DaemonCommand::ResumedFromSleep,
                SystemClockEvent::TimezoneChanged(tz) => DaemonCommand::TimezoneChanged(tz.clone()),
            };
            let _ = tx_for_sys.try_send(daemon_cmd);
            if let Some(ctrl) = *ctrl_for_sys.borrow() {
                ctrl.handle_system_clock_event(event);
            }
        }
    });

    // Actionable notification button handler.
    let (notif_tx, mut notif_rx) =
        tokio::sync::mpsc::unbounded_channel::<NotificationActionEvent>();
    let (notif_shutdown_tx, notif_shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    zgui::reactive::on_cleanup_local(move || {
        let _ = notif_shutdown_tx.send(());
    });
    let notif_scope = gds.tasks().owner_scope("Calendar Notification Actions");
    drop(notif_scope.spawn_cancellable_named(
        "Watch portal notification ActionInvoked",
        watch_notification_actions(notif_tx, notif_shutdown_rx),
    ));
    let ctrl_for_notif = Rc::clone(&active_ctrl);
    let open_for_notif = Rc::clone(&open_window);
    let tx_for_notif = daemon_tx.clone();
    zgui::reactive::spawn_local(async move {
        while let Some(event) = notif_rx.recv().await {
            if let Some(ctrl) = *ctrl_for_notif.borrow() {
                ctrl.handle_notification_action(event);
                continue;
            }
            match event.action.as_str() {
                "snooze" => {
                    if let Some(tgt) = event.target.as_deref()
                        && let Some((key, mins)) = decode_reminder_action_target(tgt)
                    {
                        let _ = tx_for_notif.try_send(DaemonCommand::Snooze {
                            key,
                            minutes: mins.max(1),
                        });
                    }
                }
                "dismiss" => {
                    if let Some(tgt) = event.target.as_deref()
                        && let Some((key, _)) = decode_reminder_action_target(tgt)
                    {
                        let _ = tx_for_notif.try_send(DaemonCommand::Dismiss { key });
                    }
                }
                "join" => {
                    if let Some(url) = event.target.as_deref() {
                        let _ = open::that_detached(url);
                    }
                }
                "open" => {
                    if let Some(opener) = open_for_notif.borrow().clone() {
                        opener();
                    }
                    if let Some(ctrl) = *ctrl_for_notif.borrow() {
                        ctrl.handle_notification_action(event);
                    }
                }
                _ => {}
            }
        }
    });

    // SNI tray command dispatcher.
    let win_for_tray = Rc::clone(&active_window);
    let ctrl_for_tray = Rc::clone(&active_ctrl);
    let open_for_tray = Rc::clone(&open_window);
    let quit_for_tray = Rc::clone(&quitting);
    let windows_for_tray = use_windows();
    let sync_scope = gds.tasks().owner_scope("Calendar Tray Sync");
    let tx_for_tray = daemon_tx.clone();
    zgui::reactive::spawn_local(async move {
        while let Some(cmd) = tray_ui_rx.recv().await {
            match cmd {
                TrayCommand::ToggleWindow => {
                    if let Some(win) = win_for_tray.borrow().clone() {
                        win.focus();
                    } else if let Some(opener) = open_for_tray.borrow().clone() {
                        opener();
                    }
                }
                TrayCommand::SyncNow => {
                    if let Some(ctrl) = *ctrl_for_tray.borrow() {
                        ctrl.sync_all_accounts();
                    } else if let Some(acct_path) = AccountsRegistry::default_accounts_path() {
                        let root = vdir_root.clone();
                        let reload_tx = tx_for_tray.clone();
                        drop(sync_scope.spawn_cancellable_named(
                            "Background tray account sync",
                            async move {
                                sync_enabled_accounts_once(&root, &acct_path).await;
                                let _ = reload_tx.send(DaemonCommand::ReloadDisk).await;
                            },
                        ));
                    }
                }
                TrayCommand::Quit => {
                    quit_for_tray.set(true);
                    windows_for_tray.quit();
                    break;
                }
            }
        }
    });

    BackgroundBridge {
        active_window,
        active_ctrl,
        quitting,
        ipc_hiding,
        open_window,
        daemon_tx,
        _vdir_sub: vdir_sub,
    }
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
    socket_path: PathBuf,
    auto_caldav_demo: bool,
    open_new_event: bool,
    enable_logs: bool,
}

impl CalendarApp {
    fn boot(args: cli::Cli, process: &Rc<ProcessResources>) -> anyhow::Result<Self> {
        let (prefs, prefs_error) = load_preferences_from_disk();
        let config_path = default_preferences_path();
        let vdir_root = args.vdir.clone().unwrap_or_else(default_vdir_root);
        let socket_path = args.socket.clone().unwrap_or_else(default_socket_path);
        let (repo, store, warnings) = open_vdir(vdir_root, args.demo_seed)?;
        let desktop_appearance = process.desktop_appearance.clone();
        process
            .supervisor
            .block_on_named("Boot GDS Calendar", desktop_appearance.prime())?;
        let language = prefs.language.unwrap_or_else(Language::detect);
        let catalog = catalog(language)?;
        let initial_date = args.initial_date(prefs.display_zone());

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
            initial_date,
            cli_files: args.files,
            socket_path,
            auto_caldav_demo: args.caldav_demo,
            open_new_event: args.new_event,
            enable_logs: args.enable_logs,
        })
    }
}

impl Application for CalendarApp {
    fn event_loop(&self) -> EventLoopConfig {
        EventLoopConfig::new(APP_ID).with_exit_policy(ExitPolicy::Explicit)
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

        let prefs = self.prefs;
        let config_path = self.config_path;
        let repo_root = self.repo.root().to_path_buf();
        let display_tz = prefs.display_zone();
        let repo_slot = Rc::new(RefCell::new(Some(self.repo)));
        let store = self.store;
        let initial_view = self.initial_view;
        let initial_date = self.initial_date;
        let cli_files = Rc::new(RefCell::new(self.cli_files));
        let auto_caldav_demo = Rc::new(Cell::new(self.auto_caldav_demo));
        let open_new_event = Rc::new(Cell::new(self.open_new_event));
        let latest_prefs = Rc::new(RefCell::new(prefs.clone()));
        let windows = use_windows();

        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let bridge = Rc::new(start_background_services(
            gds,
            repo_root.clone(),
            display_tz,
            self.socket_path,
        ));
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let bridge_for_open = Rc::clone(&bridge);
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let _ = (display_tz, self.socket_path);

        let open_main: Rc<dyn Fn()> = Rc::new(move || {
            let options = gds::ui::window::workspace_options(
                gds::i18n::text_untracked("cal-title"),
                Some(APP_ID),
            );
            let prefs_snap = latest_prefs.borrow().clone();
            let config_path = config_path.clone();
            let repo_root = repo_root.clone();
            let repo_slot = Rc::clone(&repo_slot);
            let store = store.clone();
            let files = std::mem::take(&mut *cli_files.borrow_mut());
            let caldav_demo = auto_caldav_demo.replace(false);
            let new_event = open_new_event.replace(false);
            let latest_prefs_win = Rc::clone(&latest_prefs);
            let windows_win = windows.clone();
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            let bridge_win = Rc::clone(&bridge_for_open);

            windows.open(options, move || {
                let prefs_svc = PreferencesService::new(prefs_snap.clone(), config_path.clone());
                let prefs_sig = prefs_svc.signal();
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
                        cli_ics_files: files.clone(),
                        auto_caldav_demo: caldav_demo,
                        open_new_event: new_event,
                        headless: false,
                    },
                );
                let keep_bg = Rc::new(Cell::new(false));
                let keep_bg_close = Rc::clone(&keep_bg);
                let latest_on_close = Rc::clone(&latest_prefs_win);
                let close_guard = zgui::runtime::on_close_request(move || {
                    let snap = prefs_sig.get_untracked();
                    keep_bg_close.set(snap.close_to_background);
                    *latest_on_close.borrow_mut() = snap;
                    zgui::runtime::CloseResponse::Close
                });

                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                {
                    *bridge_win.active_window.borrow_mut() = try_use_window();
                    *bridge_win.active_ctrl.borrow_mut() = Some(controller);
                    let _ = bridge_win.daemon_tx.try_send(DaemonCommand::ReloadDisk);
                    let bridge_cleanup = Rc::clone(&bridge_win);
                    let windows_cleanup = windows_win.clone();
                    zgui::reactive::on_cleanup_local(move || {
                        drop(close_guard);
                        *bridge_cleanup.active_window.borrow_mut() = None;
                        *bridge_cleanup.active_ctrl.borrow_mut() = None;
                        let ipc_hide = bridge_cleanup.ipc_hiding.replace(false);
                        if !bridge_cleanup.quitting.get() && !keep_bg.get() && !ipc_hide {
                            windows_cleanup.quit();
                        }
                    });
                }
                #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
                {
                    let windows_cleanup = windows_win.clone();
                    zgui::reactive::on_cleanup_local(move || {
                        drop(close_guard);
                        if !keep_bg.get() {
                            windows_cleanup.quit();
                        }
                    });
                }

                workspace::mount(controller)
            });
        });

        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            *bridge.open_window.borrow_mut() = Some(Rc::clone(&open_main));
            let _ = &bridge._vdir_sub;
        }
        open_main();
        Ok(())
    }
}
