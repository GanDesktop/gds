//! UI-independent async host trait bridging JS plugin APIs to the Files workspace.

use std::{ffi::OsString, future::Future, path::PathBuf, pin::Pin};

use tokio_util::sync::CancellationToken;

use crate::service::{context_actions::CloseOnExit, task_manager::Scope};

/// Boxed `Send` future used by [`PluginHost`] so implementations stay free of proc-macro overhead.
pub type HostFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Notification severity exposed via `api.ui.notify`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NotifyLevel {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

/// Parameters for `api.ui.confirm`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfirmRequest {
    pub title: String,
    pub message: String,
    pub confirm_label: Option<String>,
    pub cancel_label: Option<String>,
    pub destructive: bool,
}

/// Parameters for `api.ui.prompt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptRequest {
    pub title: String,
    pub message: Option<String>,
    pub placeholder: Option<String>,
    pub default_value: Option<String>,
    pub password: bool,
    pub confirm_label: Option<String>,
}

/// Parameters for `api.ui.terminal`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalRequest {
    pub title: String,
    pub argv: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub close_on_exit: CloseOnExit,
}

/// Host capabilities supplied by a Files window (or a mock in unit tests) to one running JS action.
pub trait PluginHost: Send + Sync {
    /// Background task scope owning child I/O and spawned subprocesses.
    fn scope(&self) -> Scope;

    /// Report a window/toast notification (and optional unfocused desktop notification).
    fn notify(&self, message: String, level: NotifyLevel, desktop: bool);

    /// Show a modal confirmation dialog, resolving to `false` on cancel/dismiss/abort.
    fn confirm<'a>(
        &'a self,
        request: ConfirmRequest,
        cancel: CancellationToken,
    ) -> HostFuture<'a, bool>;

    /// Show a modal text/password input prompt, resolving to `None` on cancel/dismiss/abort.
    fn prompt<'a>(
        &'a self,
        request: PromptRequest,
        cancel: CancellationToken,
    ) -> HostFuture<'a, Option<String>>;

    /// Launch a direct command inside the embedded Terminal Dock.
    fn open_terminal<'a>(&'a self, request: TerminalRequest) -> HostFuture<'a, Result<(), String>>;

    /// Update the active background task label in the workspace footer.
    fn set_task_label(&self, label: String);

    /// Update the active background task detail line in the workspace footer.
    fn set_task_detail(&self, detail: Option<String>);

    /// Refresh the active workspace tab.
    fn refresh(&self) -> HostFuture<'_, Result<(), String>>;

    /// Navigate the active tab to a local path or canonical location URI.
    fn navigate<'a>(&'a self, location: String) -> HostFuture<'a, Result<(), String>>;

    /// Open a local path or canonical URI in a new tab.
    fn open_tab<'a>(
        &'a self,
        location: String,
        activate: bool,
    ) -> HostFuture<'a, Result<(), String>>;

    /// Reveal and select local paths in the workspace.
    fn select_paths<'a>(
        &'a self,
        paths: Vec<PathBuf>,
        reveal_hidden: bool,
    ) -> HostFuture<'a, Result<(), String>>;

    /// Open a local file via the system handler or explicit app chooser.
    fn open_file<'a>(
        &'a self,
        path: PathBuf,
        choose_app: bool,
    ) -> HostFuture<'a, Result<(), String>>;

    /// Open an external URI via the desktop OpenURI portal/handler.
    fn open_uri<'a>(&'a self, uri: String) -> HostFuture<'a, Result<(), String>>;

    /// Move local paths to the FreeDesktop Trash.
    fn trash_paths<'a>(&'a self, paths: Vec<PathBuf>) -> HostFuture<'a, Result<(), String>>;

    /// Read plain text from the system clipboard.
    fn read_clipboard_text(&self) -> HostFuture<'_, Result<Option<String>, String>>;

    /// Write plain text to the system clipboard.
    fn write_clipboard_text<'a>(&'a self, text: String) -> HostFuture<'a, Result<(), String>>;

    /// Write local file paths to the multi-MIME Files clipboard (`cut == false` for copy).
    fn write_clipboard_files<'a>(
        &'a self,
        paths: Vec<PathBuf>,
        cut: bool,
    ) -> HostFuture<'a, Result<(), String>>;

    /// Read Baloo/KIO tags on a local path.
    fn get_tags<'a>(&'a self, path: PathBuf) -> HostFuture<'a, Result<Vec<String>, String>>;

    /// Replace Baloo/KIO tags on a local path.
    fn set_tags<'a>(
        &'a self,
        path: PathBuf,
        tags: Vec<String>,
    ) -> HostFuture<'a, Result<(), String>>;

    /// Launch a detached process or external terminal via `Desktop::spawn_command`.
    fn spawn_detached<'a>(
        &'a self,
        argv: Vec<OsString>,
        cwd: PathBuf,
        env: Vec<(OsString, OsString)>,
        external_terminal: bool,
    ) -> HostFuture<'a, Result<(), String>>;
}
