//! Shared presentation services independent of native window ownership.
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Mutex;

use zgui::reactive::{Owner, enter_non_reactive_zone, on_cleanup_local, spawn_local};
use zgui::runtime::WindowHandle;
use zgui::view::{HostHandle, current_host};
use zgui_ui::overlay::OverlayState;

use super::task_manager::Tasks;
#[cfg(feature = "desktop")]
use crate::service::desktop::{Desktop, OpenContext};
use crate::service::logs::Store;
use crate::ui::IconThemeRegistry;
use crate::ui::logs::Options as LogsOptions;
use crate::ui::notifications::{self, Level, Report};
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

struct TransientEntry {
    id: u64,
    host: Option<HostHandle>,
    dismiss: Rc<dyn Fn()>,
}

thread_local! {
    static NEXT_TRANSIENT_ID: Cell<u64> = const { Cell::new(1) };
    static TRANSIENT_DISMISSERS: RefCell<Vec<TransientEntry>> = const { RefCell::new(Vec::new()) };
}

/// Token guard unregistering a window-scoped transient dismissal callback when dropped.
pub struct TransientDismissGuard {
    id: u64,
}

impl Drop for TransientDismissGuard {
    fn drop(&mut self) {
        let id = self.id;
        TRANSIENT_DISMISSERS.with(|list| {
            list.borrow_mut().retain(|entry| entry.id != id);
        });
    }
}

/// Registers a window-scoped callback invoked automatically when a modal dialog opens.
///
/// The returned [`TransientDismissGuard`] unregisters the callback when dropped.
#[must_use]
pub fn register_transient_dismissal(dismiss: impl Fn() + 'static) -> TransientDismissGuard {
    let id = NEXT_TRANSIENT_ID.with(|cell| {
        let id = cell.get();
        cell.set(id.saturating_add(1));
        id
    });
    let host = current_host();
    TRANSIENT_DISMISSERS.with(|list| {
        list.borrow_mut().push(TransientEntry {
            id,
            host,
            dismiss: Rc::new(dismiss),
        });
    });
    TransientDismissGuard { id }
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
    let current = current_host();
    let callbacks: Vec<Rc<dyn Fn()>> = TRANSIENT_DISMISSERS.with(|list| {
        list.borrow()
            .iter()
            .filter(|entry| match (&entry.host, &current) {
                (Some(a), Some(b)) => a.ptr_eq(b),
                (None, None) => true,
                _ => false,
            })
            .map(|entry| Rc::clone(&entry.dismiss))
            .collect()
    });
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
    clock: ClockState,
    icon_theme: IconThemeRegistry,
    #[cfg(feature = "desktop")]
    desktop: Desktop,
    url_opener: RefCell<Option<UrlOpener>>,
}

impl Ui {
    pub(super) fn new(store: Option<Store>, owner: Owner, tasks: Tasks) -> Self {
        let clock = ClockState::new(owner.clone(), tasks.clone());
        #[cfg(feature = "desktop")]
        let desktop = Desktop::new(tasks.scope());
        let logs = Logs::new(store);
        let icon_theme = IconThemeRegistry::new(owner.clone(), tasks.clone());
        Self {
            owner,
            tasks,
            logs,
            clock,
            icon_theme,
            #[cfg(feature = "desktop")]
            desktop,
            url_opener: RefCell::new(None),
        }
    }

    pub fn logs(&self) -> &Logs {
        &self.logs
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

        if !scope.has_runtime() {
            if let Some(opener) = custom_opener {
                let target = url.clone();
                self.owner.with(|| {
                    spawn_local(async move {
                        if let Err(error) = opener(target.clone()).await {
                            report_url_open_error(&target, error);
                        }
                    });
                });
            } else {
                report_url_open_error(&url, "application background runtime is unavailable".into());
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
                    Ok(Err(error)) => report_url_open_error(&target, error),
                    Err(crate::service::task_manager::Error::Closed(_)) => {}
                    Err(error) => report_url_open_error(&target, error.to_string()),
                }
            });
        });
    }
}

fn report_url_open_error(url: &str, error: String) {
    tracing::warn!(%error, url, "failed to launch external URL");
    notifications::report(Report::new(Level::Error, format!("Cannot open {url}")).detail(error));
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

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    let mut command = {
        let mut cmd = Command::new("xdg-open");
        cmd.arg(&url);
        cmd
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut cmd = Command::new("open");
        cmd.arg(&url);
        cmd
    };
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "start", "", &url]);
        cmd
    };

    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(false);

    let mut child = command
        .spawn()
        .map_err(|error| format!("failed to start URL opener: {error}"))?;

    tokio::select! {
        status = child.wait() => {
            let status = status.map_err(|error| format!("failed waiting for URL opener: {error}"))?;
            if status.success() {
                Ok(())
            } else {
                Err(format!("URL opener exited with status {status}"))
            }
        }
        () = tokio::time::sleep(STARTUP_PROBE_WINDOW) => {
            drop(scope.spawn_cancellable_named("Reap external URL opener", async move {
                let _ = child.wait().await;
            }));
            Ok(())
        }
    }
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
