//! Shared presentation services independent of native window ownership.
pub(crate) mod host;

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Mutex;

use zgui::reactive::{Owner, enter_non_reactive_zone, on_cleanup_local, spawn_local};
use zgui::runtime::WindowHandle;
use zgui_ui::overlay::OverlayState;

use super::task_manager::Tasks;
#[cfg(feature = "desktop")]
use crate::service::desktop::{Desktop, OpenContext};
use crate::service::logs::Store;
use crate::ui::IconThemeRegistry;
use crate::ui::logs::Options as LogsOptions;
use crate::ui::metadata::DesktopIcons;
use crate::ui::notifications::{Level, Notifications, Report};
use crate::ui::time::ClockState;

/// Asynchronous external URL opener registered on [`Ui`].
pub type UrlOpener = Rc<dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>>>;

static PENDING_LOG_OPTIONS: Mutex<Option<LogsOptions>> = Mutex::new(None);

pub(crate) fn set_pending_log_options(options: LogsOptions) {
    if let Ok(mut slot) = PENDING_LOG_OPTIONS.lock() {
        *slot = Some(options);
    }
}

fn take_pending_log_options() -> Option<LogsOptions> {
    PENDING_LOG_OPTIONS
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
}

type Dismiss = Rc<dyn Fn()>;

#[derive(Clone, Default)]
struct Transients(Rc<RefCell<Vec<Dismiss>>>);

/// Unregisters one callback from its own window, even when dropped outside a view context.
pub struct TransientDismissGuard {
    callbacks: std::rc::Weak<RefCell<Vec<Dismiss>>>,
    dismiss: std::rc::Weak<dyn Fn()>,
}

impl Drop for TransientDismissGuard {
    fn drop(&mut self) {
        if let Some(callbacks) = self.callbacks.upgrade() {
            callbacks
                .borrow_mut()
                .retain(|entry| !self.dismiss.ptr_eq(&Rc::downgrade(entry)));
        }
    }
}

/// Registers a callback until its guard is dropped or the current window closes.
#[must_use]
pub fn register_transient_dismissal(dismiss: impl Fn() + 'static) -> TransientDismissGuard {
    let dismiss: Dismiss = Rc::new(dismiss);
    let host = host::state::<Transients>();
    let guard = TransientDismissGuard {
        callbacks: host
            .as_ref()
            .map(|h| Rc::downgrade(&h.0))
            .unwrap_or_default(),
        dismiss: Rc::downgrade(&dismiss),
    };
    if let Some(host) = host {
        host.0.borrow_mut().push(dismiss);
    }
    guard
}

/// Registers an [`OverlayState`] (menu, popover, or tooltip) for automatic dismissal when a modal
/// dialog opens in the same window, cleaning up when the current reactive scope unmounts.
pub fn register_transient_overlay(overlay: OverlayState) {
    let guard = register_transient_dismissal(move || {
        if overlay.is_open_untracked() {
            overlay.close();
        }
    });
    if Owner::current().is_some() {
        on_cleanup_local(move || drop(guard));
    } else {
        drop(guard);
    }
}

/// Dismisses every registered open transient overlay belonging to the current window.
pub fn dismiss_transients() {
    let Some(host) = host::state::<Transients>() else {
        return;
    };
    let callbacks = host.0.borrow().clone();
    let _non_reactive = enter_non_reactive_zone();
    for dismiss in callbacks {
        dismiss();
    }
}

/// Application UI service registry anchored to [`Gds`](super::Gds).
pub struct Ui {
    owner: Owner,
    tasks: Tasks,
    logs: Logs,
    notifications: Notifications,
    clock: ClockState,
    icon_theme: IconThemeRegistry,
    pub(crate) desktop_icons: DesktopIcons,
    #[cfg(feature = "desktop")]
    desktop: Desktop,
    url_opener: RefCell<Option<UrlOpener>>,
}

impl Ui {
    pub(super) fn new(
        store: Option<Store>,
        owner: Owner,
        tasks: Tasks,
        desktop_appearance: crate::appearance::DesktopAppearance,
    ) -> Self {
        let clock = ClockState::new(owner.clone(), tasks.clone());
        #[cfg(feature = "desktop")]
        let desktop = Desktop::new(tasks.scope());
        let logs = Logs::new(store);
        let icon_theme = IconThemeRegistry::new(owner.clone(), tasks.clone(), desktop_appearance);
        Self {
            owner,
            tasks,
            logs,
            notifications: Notifications::new(),
            clock,
            icon_theme,
            desktop_icons: DesktopIcons::default(),
            #[cfg(feature = "desktop")]
            desktop,
            url_opener: RefCell::new(None),
        }
    }

    pub fn logs(&self) -> &Logs {
        &self.logs
    }

    pub fn notifications(&self) -> &Notifications {
        &self.notifications
    }

    pub fn icon_theme(&self) -> &IconThemeRegistry {
        &self.icon_theme
    }

    pub(crate) fn clock(&self) -> &ClockState {
        &self.clock
    }

    /// Registers a custom supervised asynchronous external URL opener for shared views such as
    /// [`crate::ui::about::About`].
    pub fn set_url_opener(&self, opener: UrlOpener) {
        *self.url_opener.borrow_mut() = Some(opener);
    }

    /// Opens an external URL asynchronously under the application task scope, reaping any helper
    /// process cleanly and reporting failures via [`crate::ui::notifications::report`].
    pub fn open_url(&self, url: impl Into<String>) {
        let url = url.into();
        let custom_opener = self.url_opener.borrow().clone();
        let scope = self.tasks.scope();
        let destination = self.notifications.destination();
        let report_error = move |url: &str, error: String| {
            tracing::warn!(%error, url, "failed to launch external URL");
            destination
                .report(Report::new(Level::Error, format!("Cannot open {url}")).detail(error));
        };

        if !scope.has_runtime() {
            if let Some(opener) = custom_opener {
                let target = url.clone();
                self.owner.with(|| {
                    spawn_local(async move {
                        if let Err(error) = opener(target.clone()).await {
                            report_error(&target, error);
                        }
                    });
                });
            } else {
                report_error(&url, "application background runtime is unavailable".into());
            }
            return;
        }

        let work: Pin<Box<dyn Future<Output = Result<(), String>> + Send>> =
            if let Some(opener) = custom_opener {
                opener(url.clone())
            } else {
                #[cfg(feature = "desktop")]
                {
                    let desktop = self.desktop.clone();
                    let target = url.clone();
                    Box::pin(async move {
                        desktop
                            .open_uri_with_context(&target, OpenContext::default())
                            .await
                            .map(|_| ())
                            .map_err(|error| error.to_string())
                    })
                }
                #[cfg(not(feature = "desktop"))]
                {
                    let target = url.clone();
                    let child_scope = scope.clone();
                    Box::pin(async move { open_url_supervised(child_scope, target).await })
                }
            };

        let task = scope.spawn_cancellable_named("Open external URL", work);
        let target = url;
        self.owner.with(|| {
            spawn_local(async move {
                match task.await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => report_error(&target, error),
                    Err(crate::service::task_manager::Error::Closed(_)) => {}
                    Err(error) => report_error(&target, error.to_string()),
                }
            });
        });
    }
}

#[cfg(not(feature = "desktop"))]
async fn open_url_supervised(
    scope: crate::service::task_manager::Scope,
    url: String,
) -> Result<(), String> {
    use std::process::Stdio;
    use std::time::Duration;

    use tokio::process::Command;

    const STARTUP_PROBE_WINDOW: Duration = Duration::from_millis(200);
    let retry_on_nonzero_exit = !cfg!(any(target_os = "macos", target_os = "windows"));

    let mut first_exit_error: Option<String> = None;
    let mut last_spawn_error: Option<String> = None;

    for std_command in open::commands(&url) {
        let mut command = Command::from(std_command);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(false);

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                last_spawn_error = Some(format!("failed to start URL opener: {error}"));
                continue;
            }
        };

        tokio::select! {
            status = child.wait() => {
                let status = status.map_err(|error| format!("failed waiting for URL opener: {error}"))?;
                if status.success() {
                    return Ok(());
                }
                let error = format!("URL opener exited with status {status}");
                if !retry_on_nonzero_exit {
                    return Err(error);
                }
                first_exit_error.get_or_insert(error);
            }
            () = tokio::time::sleep(STARTUP_PROBE_WINDOW) => {
                drop(scope.spawn_cancellable_named("Reap external URL opener", async move {
                    let _ = child.wait().await;
                }));
                return Ok(());
            }
        }
    }

    Err(first_exit_error
        .or(last_spawn_error)
        .unwrap_or_else(|| "no URL opener command available".to_owned()))
}

#[derive(Clone)]
pub(crate) struct LogWindowEntry {
    pub(crate) id: u64,
    pub(crate) handle: WindowHandle,
    pub(crate) pending_open: bool,
}

/// Access to the process-wide diagnostic log collector and viewer window state when enabled.
pub struct Logs {
    store: Option<Store>,
    options: RefCell<LogsOptions>,
    next_window_id: Cell<u64>,
    window: RefCell<Option<LogWindowEntry>>,
}

impl Logs {
    fn new(store: Option<Store>) -> Self {
        let options = take_pending_log_options().unwrap_or_default();
        Self {
            store,
            options: RefCell::new(options),
            next_window_id: Cell::new(1),
            window: RefCell::new(None),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.store.is_some()
    }

    pub fn store(&self) -> Option<Store> {
        self.store.clone()
    }

    /// Configures metadata options for the diagnostic log viewer without fabricating a store when
    /// logging is disabled.
    pub fn init(&self, options: LogsOptions) {
        *self.options.borrow_mut() = options;
    }

    pub(crate) fn options(&self) -> LogsOptions {
        self.options.borrow().clone()
    }

    pub(crate) fn active_window(&self) -> Option<LogWindowEntry> {
        self.window.borrow().clone()
    }

    pub(crate) fn alloc_window_id(&self) -> u64 {
        let id = self.next_window_id.get();
        self.next_window_id.set(id.saturating_add(1));
        id
    }

    pub(crate) fn set_window(&self, entry: Option<LogWindowEntry>) {
        *self.window.borrow_mut() = entry;
    }

    pub(crate) fn mark_window_mounted(&self, id: u64) {
        if let Some(entry) = self.window.borrow_mut().as_mut()
            && entry.id == id
        {
            entry.pending_open = false;
        }
    }

    pub(crate) fn clear_window_if(&self, id: u64) {
        let mut slot = self.window.borrow_mut();
        if slot.as_ref().is_some_and(|entry| entry.id == id) {
            *slot = None;
        }
    }

    pub(crate) fn take_window(&self) -> Option<WindowHandle> {
        self.window.borrow_mut().take().map(|entry| entry.handle)
    }
}
