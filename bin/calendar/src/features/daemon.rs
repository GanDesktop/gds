//! Independent headless background daemon (`--daemon`), live `VALARM` reminder actor,
//! XDG `NetworkMonitor` / `Background` autostart portals, and pure-`zbus` SNI tray coordination.
//!
//! Strictly isolated from `crate::features::workspace_state`: depends only on `crate::entities`,
//! `crate::shared`, and `gds::service`.

pub mod autostart;
#[cfg(unix)]
mod ipc_server;
pub mod net_monitor;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use chrono_tz::Tz;
use gds::service::{
    desktop::{
        ActionableNotification, NotificationActionEvent, NotificationButton, NotificationUrgency,
        send_actionable_notification,
        watch::{WatchRequest, shared_hub},
        watch_notification_actions,
    },
    task_manager::Scope,
};
use notify::RecursiveMode;
use tokio::sync::{mpsc, oneshot};

use crate::entities::{
    AccountsRegistry, CalendarStore, CredentialStore, DateWindow, OccurrenceSpan, Reminder,
    ReminderConfig, ReminderKey, ReminderScheduler, ReminderStateStore, TodoRepository,
    VdirRepository, decode_reminder_action_target, encode_open_event_target,
    encode_reminder_action_target, sync_account_headless,
};

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub use crate::entities::TraySummary;

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraySummary {
    pub title: String,
    pub next_event_label: String,
    pub tooltip_body: String,
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
impl Default for TraySummary {
    fn default() -> Self {
        Self {
            title: "GDS Calendar".to_owned(),
            next_event_label: "No upcoming events".to_owned(),
            tooltip_body: "No upcoming events".to_owned(),
        }
    }
}

const DEFAULT_PERIODIC_SYNC_SECS: u64 = 15 * 60;
const PRUNE_RETENTION_DAYS: i64 = 30;

/// Commands accepted by the single-owner reminder actor.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonCommand {
    Tick,
    SyncNow,
    ReloadDisk,
    Snooze { key: ReminderKey, minutes: i64 },
    Dismiss { key: ReminderKey },
    ResumedFromSleep,
    TimezoneChanged(Option<String>),
    NetworkAvailable,
    Shutdown,
}

/// Delivery sink for reminder notifications (portal in production, recorder in tests).
#[allow(dead_code)]
#[derive(Clone)]
pub enum ReminderNotifier {
    Portal,
    Recorder(Arc<Mutex<Vec<ActionableNotification>>>),
}

impl ReminderNotifier {
    async fn deliver(&self, notification: ActionableNotification) {
        match self {
            Self::Portal => send_actionable_notification(notification).await,
            Self::Recorder(log) => {
                let mut guard = log.lock().unwrap_or_else(PoisonError::into_inner);
                guard.push(notification);
            }
        }
    }
}

/// Configuration for [`run_reminder_actor`].
#[derive(Debug, Clone)]
pub struct ReminderActorConfig {
    pub vdir_root: PathBuf,
    pub reminder_state_path: PathBuf,
    pub display_tz: Tz,
    /// Periodic wall-clock re-evaluation interval; `None` disables internal timers for tests.
    pub periodic_tick_secs: Option<u64>,
}

/// Formats a `VALARM` [`Reminder`] into an actionable XDG desktop notification.
#[must_use]
pub fn build_reminder_notification(reminder: &Reminder, display_tz: Tz) -> ActionableNotification {
    let time_part = match reminder.occurrence.span {
        OccurrenceSpan::AllDay { .. } => "All day".to_owned(),
        OccurrenceSpan::Timed { start, end } => {
            format!(
                "{}–{}",
                start.with_timezone(&display_tz).format("%H:%M"),
                end.with_timezone(&display_tz).format("%H:%M")
            )
        }
    };
    let location = reminder.occurrence.event.location.trim();
    let body = if location.is_empty() {
        time_part
    } else {
        format!("{time_part} · {location}")
    };

    let mut buttons = vec![
        NotificationButton {
            label: "Snooze 10m".to_owned(),
            action: "snooze".to_owned(),
            target: Some(encode_reminder_action_target(&reminder.key, 10)),
        },
        NotificationButton {
            label: "Dismiss".to_owned(),
            action: "dismiss".to_owned(),
            target: Some(encode_reminder_action_target(&reminder.key, 0)),
        },
    ];
    if let Some(url) = reminder
        .occurrence
        .event
        .conference_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        buttons.push(NotificationButton {
            label: "Join".to_owned(),
            action: "join".to_owned(),
            target: Some(url.to_owned()),
        });
    }

    ActionableNotification {
        id: reminder.key.notification_id(),
        title: reminder.occurrence.event.summary.clone(),
        body,
        urgency: NotificationUrgency::High,
        default_action: Some("open".to_owned()),
        default_action_target: Some(encode_open_event_target(
            &reminder.occurrence.event.uid,
            reminder.key.occurrence,
        )),
        buttons,
    }
}

/// Builds a concise tray tooltip/header summary from the next upcoming occurrence in `store`.
#[must_use]
pub fn build_tray_summary(
    store: &CalendarStore,
    display_tz: Tz,
    now: DateTime<Utc>,
) -> TraySummary {
    let today = now.with_timezone(&display_tz).date_naive();
    let window = DateWindow::new(today, today + ChronoDuration::days(7));
    let next = store
        .occurrences(window, display_tz)
        .into_iter()
        .find(|occ| occ.span.end_utc(display_tz) > now);
    match next {
        Some(occ) => {
            let label = match occ.span {
                OccurrenceSpan::AllDay { .. } => occ.event.summary.clone(),
                OccurrenceSpan::Timed { start, .. } => format!(
                    "{} {}",
                    start.with_timezone(&display_tz).format("%H:%M"),
                    occ.event.summary
                ),
            };
            TraySummary {
                title: "GDS Calendar".to_owned(),
                tooltip_body: format!("Next: {label}"),
                next_event_label: label,
            }
        }
        None => TraySummary::default(),
    }
}

/// Lock-free single-owner actor evaluating `VALARM` deadlines, persisting reminder states, and
/// updating the optional system tray summary callback.
pub async fn run_reminder_actor(
    config: ReminderActorConfig,
    mut cmd_rx: mpsc::Receiver<DaemonCommand>,
    notifier: ReminderNotifier,
    clock: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>,
    on_summary: Option<Arc<dyn Fn(TraySummary) + Send + Sync>>,
) {
    let mut display_tz = config.display_tz;
    let mut store = load_vdir_store(&config.vdir_root);
    let mut persisted = ReminderStateStore::load(&config.reminder_state_path).unwrap_or_default();
    let mut scheduler = ReminderScheduler::new(ReminderConfig::default());
    persisted.apply_to_scheduler(&mut scheduler);

    if let Some(cb) = &on_summary {
        cb(build_tray_summary(&store, display_tz, clock()));
    }

    let mut next_wakeup: Option<DateTime<Utc>> = None;

    loop {
        let cmd = match config.periodic_tick_secs {
            Some(secs) => {
                let now = clock();
                let wait_secs = next_wakeup
                    .and_then(|target| u64::try_from((target - now).num_seconds()).ok())
                    .map_or_else(|| secs.max(1), |delta| delta.clamp(1, secs.max(1)));
                tokio::select! {
                    maybe_cmd = cmd_rx.recv() => match maybe_cmd {
                        Some(cmd) => cmd,
                        None => return,
                    },
                    () = tokio::time::sleep(Duration::from_secs(wait_secs)) => DaemonCommand::Tick,
                }
            }
            None => match cmd_rx.recv().await {
                Some(cmd) => cmd,
                None => return,
            },
        };

        match cmd {
            DaemonCommand::Shutdown => return,
            DaemonCommand::SyncNow | DaemonCommand::NetworkAvailable => {}
            DaemonCommand::ReloadDisk => {
                store = load_vdir_store(&config.vdir_root);
                if let Ok(disk_state) = ReminderStateStore::load(&config.reminder_state_path) {
                    disk_state.apply_to_scheduler(&mut scheduler);
                    persisted = disk_state;
                }
                if let Some(cb) = &on_summary {
                    cb(build_tray_summary(&store, display_tz, clock()));
                }
            }
            DaemonCommand::TimezoneChanged(next_tz) => {
                if let Some(raw) = next_tz
                    && let Ok(parsed) = raw.parse::<Tz>()
                {
                    display_tz = parsed;
                }
                store = load_vdir_store(&config.vdir_root);
                let now = clock();
                next_wakeup = evaluate_and_notify(
                    &store,
                    display_tz,
                    now,
                    &mut scheduler,
                    &mut persisted,
                    &config.reminder_state_path,
                    &notifier,
                )
                .await;
                if let Some(cb) = &on_summary {
                    cb(build_tray_summary(&store, display_tz, now));
                }
            }
            DaemonCommand::ResumedFromSleep => {
                store = load_vdir_store(&config.vdir_root);
                let now = clock();
                next_wakeup = evaluate_and_notify(
                    &store,
                    display_tz,
                    now,
                    &mut scheduler,
                    &mut persisted,
                    &config.reminder_state_path,
                    &notifier,
                )
                .await;
                if let Some(cb) = &on_summary {
                    cb(build_tray_summary(&store, display_tz, now));
                }
            }
            DaemonCommand::Tick => {
                let now = clock();
                next_wakeup = evaluate_and_notify(
                    &store,
                    display_tz,
                    now,
                    &mut scheduler,
                    &mut persisted,
                    &config.reminder_state_path,
                    &notifier,
                )
                .await;
                if let Some(cb) = &on_summary {
                    cb(build_tray_summary(&store, display_tz, now));
                }
            }
            DaemonCommand::Snooze { key, minutes } => {
                let now = clock();
                let until = now + ChronoDuration::minutes(minutes.max(1));
                scheduler.snooze(&key, until);
                save_scheduler_state(&scheduler, &mut persisted, &config.reminder_state_path, now);
            }
            DaemonCommand::Dismiss { key } => {
                let now = clock();
                scheduler.dismiss(&key);
                save_scheduler_state(&scheduler, &mut persisted, &config.reminder_state_path, now);
            }
        }
    }
}

fn load_vdir_store(vdir_root: &Path) -> CalendarStore {
    VdirRepository::new(vdir_root.to_path_buf())
        .load()
        .map(|loaded| loaded.store)
        .unwrap_or_default()
}

async fn evaluate_and_notify(
    store: &CalendarStore,
    display_tz: Tz,
    now: DateTime<Utc>,
    scheduler: &mut ReminderScheduler,
    persisted: &mut ReminderStateStore,
    state_path: &Path,
    notifier: &ReminderNotifier,
) -> Option<DateTime<Utc>> {
    let window = scheduler.window(now, display_tz);
    let occs = store.occurrences(window, display_tz);
    let plan = scheduler.evaluate(&occs, display_tz, now);
    let fired = !plan.due.is_empty();
    for reminder in plan.due {
        notifier
            .deliver(build_reminder_notification(&reminder, display_tz))
            .await;
        scheduler.mark_notified(&reminder.key);
    }
    if fired {
        save_scheduler_state(scheduler, persisted, state_path, now);
    }
    plan.next_wakeup
}

fn save_scheduler_state(
    scheduler: &ReminderScheduler,
    persisted: &mut ReminderStateStore,
    state_path: &Path,
    now: DateTime<Utc>,
) {
    persisted.sync_from_scheduler(scheduler, now);
    let _ = persisted.prune_older_than(now - ChronoDuration::days(PRUNE_RETENTION_DAYS));
    if let Err(error) = persisted.save(state_path) {
        tracing::warn!(path = %state_path.display(), %error, "failed to persist reminder states");
    }
}

/// Runs one headless sync pass over all enabled accounts configured in `accounts_path`.
pub async fn sync_enabled_accounts_once(vdir_root: &Path, accounts_path: &Path) {
    let Ok(registry) = AccountsRegistry::load(accounts_path) else {
        return;
    };
    let enabled: Vec<_> = registry
        .accounts
        .into_iter()
        .filter(|acct| acct.enabled)
        .collect();
    if enabled.is_empty() {
        return;
    }
    let mut store = load_vdir_store(vdir_root);
    let mut todos = TodoRepository::load_from_vdir(vdir_root).unwrap_or_default();
    let creds = CredentialStore::system();
    let now = Utc::now();
    for account in &enabled {
        match sync_account_headless(account, vdir_root, &mut store, &mut todos, &creds, now).await {
            Ok(summary) => tracing::info!(account = %account.id, "{summary}"),
            Err(error) => {
                tracing::warn!(account = %account.id, %error, "daemon account sync failed");
            }
        }
    }
}

/// Runs the standalone headless reminder, portal watcher, SNI tray, and account sync daemon
/// until `SIGINT`/`SIGTERM` or a tray `Quit` command arrives.
///
/// # Errors
///
/// Currently returns `Ok(())` after graceful shutdown.
pub async fn run_headless_daemon(
    vdir_root: PathBuf,
    accounts_path: Option<PathBuf>,
    reminder_state_path: PathBuf,
    display_tz: Tz,
    socket_path: PathBuf,
    scope: Scope,
) -> anyhow::Result<()> {
    let (cmd_tx, cmd_rx) = mpsc::channel::<DaemonCommand>(64);
    let (sync_tx, mut sync_rx) = mpsc::unbounded_channel::<()>();
    let (quit_tx, quit_rx) = oneshot::channel::<()>();
    let quit_tx = Arc::new(Mutex::new(Some(quit_tx)));

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    let tray_summary_cb: Option<Arc<dyn Fn(TraySummary) + Send + Sync>> = {
        match crate::entities::register_session_tray().await {
            Ok((tray_handle, mut tray_rx)) => {
                let cmd_for_tray = cmd_tx.clone();
                let sync_for_tray = sync_tx.clone();
                let quit_for_tray = Arc::clone(&quit_tx);
                drop(
                    scope.spawn_cancellable_named("Daemon SNI tray commands", async move {
                        while let Some(cmd) = tray_rx.recv().await {
                            match cmd {
                                crate::entities::TrayCommand::ToggleWindow => {
                                    launch_or_focus_gui().await;
                                }
                                crate::entities::TrayCommand::SyncNow => {
                                    let _ = sync_for_tray.send(());
                                }
                                crate::entities::TrayCommand::Quit => {
                                    let _ = cmd_for_tray.try_send(DaemonCommand::Shutdown);
                                    if let Some(tx) = quit_for_tray
                                        .lock()
                                        .unwrap_or_else(PoisonError::into_inner)
                                        .take()
                                    {
                                        let _ = tx.send(());
                                    }
                                    break;
                                }
                            }
                        }
                    }),
                );
                Some(Arc::new(move |summary| {
                    tray_handle.update_summary(summary);
                }))
            }
            Err(error) => {
                tracing::debug!(%error, "SNI tray registration unavailable in daemon");
                None
            }
        }
    };
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    let tray_summary_cb: Option<Arc<dyn Fn(TraySummary) + Send + Sync>> = None;

    let clock: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync> = Arc::new(Utc::now);
    let actor_cfg = ReminderActorConfig {
        vdir_root: vdir_root.clone(),
        reminder_state_path: reminder_state_path.clone(),
        display_tz,
        periodic_tick_secs: Some(60),
    };
    drop(
        scope.spawn_cancellable_named("Daemon reminder actor", async move {
            run_reminder_actor(
                actor_cfg,
                cmd_rx,
                ReminderNotifier::Portal,
                clock,
                tray_summary_cb,
            )
            .await;
        }),
    );

    // Initial evaluation right after actor startup.
    let _ = cmd_tx.try_send(DaemonCommand::Tick);

    // Watch notification action invocations.
    let (notif_tx, mut notif_rx) = mpsc::unbounded_channel::<NotificationActionEvent>();
    let (_notif_shutdown_tx, notif_shutdown_rx) = oneshot::channel::<()>();
    drop(scope.spawn_cancellable_named(
        "Daemon notification actions",
        watch_notification_actions(notif_tx, notif_shutdown_rx),
    ));
    let cmd_for_notif = cmd_tx.clone();
    drop(
        scope.spawn_cancellable_named("Dispatch daemon notification actions", async move {
            while let Some(event) = notif_rx.recv().await {
                handle_daemon_notification_action(event, &cmd_for_notif).await;
            }
        }),
    );

    // Watch login1.PrepareForSleep & timedate1 plus NetworkMonitor on Linux/FreeBSD.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    let (_sys_shutdown_tx, sys_shutdown_rx) = oneshot::channel::<()>();
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        let (sys_tx, mut sys_rx) = mpsc::unbounded_channel::<crate::entities::SystemClockEvent>();
        drop(
            scope.spawn_cancellable_named("Daemon system bus watcher", async move {
                let _ = crate::entities::watch_system_bus(sys_tx, sys_shutdown_rx).await;
            }),
        );
        let cmd_for_sys = cmd_tx.clone();
        drop(
            scope.spawn_cancellable_named("Forward daemon system bus events", async move {
                while let Some(ev) = sys_rx.recv().await {
                    let cmd = match ev {
                        crate::entities::SystemClockEvent::ResumedFromSleep => {
                            DaemonCommand::ResumedFromSleep
                        }
                        crate::entities::SystemClockEvent::TimezoneChanged(tz) => {
                            DaemonCommand::TimezoneChanged(tz)
                        }
                    };
                    if cmd_for_sys.send(cmd).await.is_err() {
                        break;
                    }
                }
            }),
        );
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    let (_net_shutdown_tx, net_shutdown_rx) = oneshot::channel::<()>();
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        let (net_tx, mut net_rx) = mpsc::unbounded_channel::<()>();
        drop(scope.spawn_cancellable_named(
            "Daemon NetworkMonitor watcher",
            net_monitor::watch_network_available(net_tx, net_shutdown_rx),
        ));
        let sync_for_net = sync_tx.clone();
        let cmd_for_net = cmd_tx.clone();
        drop(
            scope.spawn_cancellable_named("Forward daemon network events", async move {
                while net_rx.recv().await.is_some() {
                    let _ = cmd_for_net.try_send(DaemonCommand::NetworkAvailable);
                    if sync_for_net.send(()).is_err() {
                        break;
                    }
                }
            }),
        );
    }

    // Watch vdir directory for external .ics edits.
    let vdir_sub = spawn_vdir_reload_forwarder(&scope, vdir_root.clone(), cmd_tx.clone());

    // Start Unix-domain socket JSON-RPC 2.0 IPC server.
    #[cfg(unix)]
    let (ipc_shutdown_tx, ipc_shutdown_rx) = oneshot::channel::<()>();
    #[cfg(unix)]
    ipc_server::spawn_daemon_ipc_server(
        &scope,
        socket_path,
        vdir_root.clone(),
        accounts_path.clone(),
        reminder_state_path,
        display_tz,
        cmd_tx.clone(),
        accounts_path.as_ref().map(|_| sync_tx.clone()),
        ipc_shutdown_rx,
    );
    #[cfg(not(unix))]
    let _ = (socket_path, reminder_state_path);

    // Periodic + on-demand account sync loop.
    if let Some(acct_path) = accounts_path {
        let cmd_for_sync = cmd_tx.clone();
        drop(scope.spawn_cancellable_named("Daemon account sync loop", async move {
            loop {
                tokio::select! {
                    maybe = sync_rx.recv() => {
                        if maybe.is_none() {
                            break;
                        }
                    }
                    () = tokio::time::sleep(Duration::from_secs(DEFAULT_PERIODIC_SYNC_SECS)) => {}
                }
                sync_enabled_accounts_once(&vdir_root, &acct_path).await;
                let _ = cmd_for_sync.send(DaemonCommand::ReloadDisk).await;
            }
        }));
    } else {
        drop(sync_tx);
    }

    wait_for_shutdown(quit_rx).await;
    #[cfg(unix)]
    let _ = ipc_shutdown_tx.send(());
    drop(vdir_sub);
    let _ = cmd_tx.try_send(DaemonCommand::Shutdown);
    scope.cancel();
    Ok(())
}

/// Subscribes to `vdir_root` filesystem changes and forwards debounced `ReloadDisk` commands.
pub fn spawn_vdir_reload_forwarder(
    scope: &Scope,
    vdir_root: PathBuf,
    cmd_tx: mpsc::Sender<DaemonCommand>,
) -> Option<gds::service::desktop::watch::WatchSubscription> {
    let (raw_tx, mut raw_rx) = mpsc::channel::<()>(8);
    let mut subscription = shared_hub().subscribe(move |res| {
        let Ok(event) = res else {
            return;
        };
        let relevant = event.paths.iter().any(|path| {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('.') {
                return false;
            }
            path.extension().and_then(|e| e.to_str()) == Some("ics")
                || matches!(name, "displayname" | "color" | "description" | "order")
        });
        if relevant {
            let _ = raw_tx.try_send(());
        }
    });
    if subscription
        .replace_watches(vec![WatchRequest {
            path: vdir_root,
            mode: RecursiveMode::Recursive,
            required: false,
        }])
        .is_err()
    {
        return None;
    }
    drop(
        scope.spawn_cancellable_named("Debounce daemon vdir events", async move {
            while raw_rx.recv().await.is_some() {
                tokio::time::sleep(Duration::from_millis(250)).await;
                while raw_rx.try_recv().is_ok() {}
                if cmd_tx.send(DaemonCommand::ReloadDisk).await.is_err() {
                    break;
                }
            }
        }),
    );
    Some(subscription)
}

async fn handle_daemon_notification_action(
    event: NotificationActionEvent,
    cmd_tx: &mpsc::Sender<DaemonCommand>,
) {
    match event.action.as_str() {
        "snooze" => {
            if let Some(target) = event.target.as_deref()
                && let Some((key, mins)) = decode_reminder_action_target(target)
            {
                let _ = cmd_tx
                    .send(DaemonCommand::Snooze {
                        key,
                        minutes: mins.max(1),
                    })
                    .await;
            }
        }
        "dismiss" => {
            if let Some(target) = event.target.as_deref()
                && let Some((key, _)) = decode_reminder_action_target(target)
            {
                let _ = cmd_tx.send(DaemonCommand::Dismiss { key }).await;
            }
        }
        "join" => {
            if let Some(url) = event.target.as_deref() {
                let _ = open::that_detached(url);
            }
        }
        "open" => {
            launch_or_focus_gui().await;
        }
        _ => {}
    }
}

async fn launch_or_focus_gui() {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if matches!(
        crate::entities::try_delegate_to_running_instance(&[], None, None).await,
        Ok(crate::entities::DelegateOutcome::Forwarded)
    ) {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).spawn();
    }
}

async fn wait_for_shutdown(mut quit_rx: oneshot::Receiver<()>) {
    #[cfg(unix)]
    {
        let mut sigterm =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
        tokio::select! {
            _ = &mut quit_rx => {}
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(stream) = sigterm.as_mut() {
                    let _ = stream.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        tokio::select! {
            _ = &mut quit_rx => {}
            _ = tokio::signal::ctrl_c() => {}
        }
    }
}
