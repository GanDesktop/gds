//! Secondary diagnostic log-viewer window lifecycle and state registry.

use std::cell::Cell;
use std::rc::Rc;

use zgui::prelude::Signal;
use zgui::reactive::on_cleanup_local;
use zgui::runtime::{try_use_window, try_use_windows};
use zgui::view;
#[cfg(test)]
use zgui::vocab::{Key, Modifiers};

use super::LogViewerProps;
use crate::app::{
    Gds,
    ui::{LogWindowEntry, set_pending_log_options},
};
use crate::i18n;
use crate::service::logs::Store;
use crate::ui::feedback::notifications::NotificationHostProps;
use crate::ui::frame::FrameProps;
use crate::ui::interaction::keytips::KeytipHostProps;
use crate::ui::window::{TitleBarProps, workspace_options};

pub(crate) const INITIAL_WIDTH: f32 = 1_000.0;
pub(crate) const INITIAL_HEIGHT: f32 = 720.0;
pub(crate) const MIN_WIDTH: f32 = 520.0;
pub(crate) const MIN_HEIGHT: f32 = 340.0;

/// Marker type representing the open-logs command.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct OpenLogs;

/// Startup configuration for the opt-in diagnostic viewer window.
#[derive(Clone, Debug)]
pub struct Options {
    pub app_id: Option<String>,
    pub app_name: String,
    pub ignored_contexts: &'static [&'static str],
}

impl Default for Options {
    fn default() -> Self {
        Self {
            app_id: None,
            app_name: "GDS".to_owned(),
            ignored_contexts: &[],
        }
    }
}

#[must_use]
pub(crate) fn format_window_title(app_name: &str, logs_title: &str) -> String {
    let trimmed = app_name.trim();
    let host = if trimmed.is_empty() { "GDS" } else { trimmed };
    format!("{host} · {logs_title}")
}

/// Configure diagnostic viewer window [`Options`] on [`Gds::ui`](crate::app::Gds::ui).
///
/// This records window metadata only and never enables logging or fabricates a duplicate
/// [`Store`] when the application started without `--enable-logs`.
pub fn init(options: Options) {
    if let Some(gds) = Gds::try_current() {
        gds.ui().logs().init(options);
    } else {
        set_pending_log_options(options);
    }
}

/// Return whether diagnostic log collection is enabled on [`Gds::ui`](crate::app::Gds::ui).
#[must_use]
pub fn is_enabled() -> bool {
    Gds::try_current().is_some_and(|gds| gds.ui().logs().is_enabled())
}

/// Return the shared diagnostic [`Store`] from [`Gds::ui`](crate::app::Gds::ui) when enabled.
#[must_use]
pub fn store() -> Option<Store> {
    Gds::try_current().and_then(|gds| gds.ui().logs().store())
}

/// Return `true` when `key` + `modifiers` match the global `Ctrl+Shift+L` / `Cmd+Shift+L` toggle.
#[cfg(test)]
#[must_use]
pub(crate) fn is_open_shortcut(key: &Key, modifiers: Modifiers) -> bool {
    let chord = Modifiers::PRIMARY | Modifiers::SHIFT;
    modifiers == chord && matches!(key, Key::Character(ch) if ch.eq_ignore_ascii_case("l"))
}

/// Open the singleton secondary diagnostic viewer window, or focus it if already open.
pub fn open() {
    let Some(gds) = Gds::try_current() else {
        return;
    };
    let logs = gds.ui().logs();
    if !logs.is_enabled() {
        return;
    }

    if let Some(existing) = logs.active_window()
        && (existing.pending_open || existing.handle.is_open())
    {
        if existing.handle.is_open() {
            existing.handle.focus();
        }
        return;
    }

    let Some(windows) = try_use_windows() else {
        tracing::warn!("logs window requested outside an active zgui windows context");
        return;
    };

    let viewer_options = logs.options();
    let app_name = viewer_options.app_name;
    let initial_title = format_window_title(&app_name, &i18n::text_untracked("logs-title"));
    let options = workspace_options(initial_title, viewer_options.app_id.as_deref())
        .with_size(INITIAL_WIDTH, INITIAL_HEIGHT)
        .with_min_size(MIN_WIDTH, MIN_HEIGHT);

    let window_id = logs.alloc_window_id();
    let mounted = Rc::new(Cell::new(false));
    let mounted_in_builder = Rc::clone(&mounted);
    let closed = Rc::new(Cell::new(false));
    let closed_in_builder = Rc::clone(&closed);
    let gds_for_window = gds.clone();
    let handle = windows.open(options, move || {
        mounted_in_builder.set(true);
        gds_for_window.ui().logs().mark_window_mounted(window_id);
        let gds_for_cleanup = gds_for_window.clone();
        let closed_for_cleanup = Rc::clone(&closed_in_builder);
        on_cleanup_local(move || {
            closed_for_cleanup.set(true);
            gds_for_cleanup.ui().logs().clear_window_if(window_id);
        });
        let title_sig = Signal::derive_local({
            let app_name = app_name.clone();
            move || format_window_title(&app_name, &i18n::text("logs-title"))
        });
        view! {
            KeytipHost {
                NotificationHost {
                    Frame(without_sidebar = true, class = "gds-debug-frame") {
                        TitleBar(title = title_sig)
                        LogViewer()
                    }
                }
            }
        }
    });
    if !closed.get() {
        logs.set_window(Some(LogWindowEntry {
            id: window_id,
            handle,
            pending_open: !mounted.get(),
        }));
    }
}

pub(crate) fn close_active() {
    if let Some(window) = try_use_window() {
        window.close();
        return;
    }
    if let Some(gds) = Gds::try_current()
        && let Some(handle) = gds.ui().logs().take_window()
        && handle.is_open()
    {
        handle.close();
    }
}
