//! Desktop preferences shared by startup, the UI root and its background jobs.
use std::sync::{Arc, RwLock};
use zgui::canvas::zgui_color::Color;

use super::theme::{Contrast, Mode};

/// One desktop session's most recent successful appearance read. Clones share updates.
#[must_use = "Keep this handle to share desktop preferences with background jobs"]
#[derive(Clone, Debug, Default)]
pub struct DesktopAppearance(Arc<RwLock<DesktopSnapshot>>);

impl DesktopAppearance {
    /// Read the initial preferences asynchronously. A failed read can be retried.
    pub async fn prime(&self) {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        super::portal::prime(self, zbus::Connection::session()).await;
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub(super) fn write(&self) -> std::sync::RwLockWriteGuard<'_, DesktopSnapshot> {
        self.0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Capture a consistent set of preferences for a synchronous or background operation.
    pub fn snapshot(&self) -> DesktopSnapshot {
        self.0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

/// Desktop inputs used together when resolving one palette or icon theme.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DesktopSnapshot {
    pub(crate) color_scheme: Option<Mode>,
    pub(crate) accent_color: Option<Color>,
    pub(crate) contrast: Contrast,
    pub(crate) icon_theme: Option<String>,
    pub(crate) primed: bool,
    pub(crate) reduced_motion: bool,
}

impl DesktopSnapshot {
    pub(crate) fn current() -> Self {
        crate::app::Gds::try_current()
            .map(|gds| gds.appearance().desktop().snapshot())
            .unwrap_or_default()
    }

    pub fn mode(&self) -> Mode {
        self.color_scheme.unwrap_or(Mode::Dark)
    }

    pub fn contrast(&self) -> Contrast {
        self.contrast
    }

    pub fn icon_theme(&self) -> Option<&str> {
        self.icon_theme.as_deref()
    }
}

/// Primary desktop environment identified from `XDG_CURRENT_DESKTOP`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionDesktop {
    Kde,
    Gnome,
}

impl SessionDesktop {
    /// Detects the active desktop environment from `XDG_CURRENT_DESKTOP`.
    pub(crate) fn current() -> Option<Self> {
        Self::from_env(&current_desktop_env().unwrap_or_default())
    }

    /// Parses a colon-separated `XDG_CURRENT_DESKTOP` value for KDE or GNOME.
    pub(crate) fn from_env(desktop: &str) -> Option<Self> {
        desktop_entries(desktop).find_map(|name| {
            if name.eq_ignore_ascii_case("KDE") {
                Some(Self::Kde)
            } else if name.eq_ignore_ascii_case("GNOME") {
                Some(Self::Gnome)
            } else {
                None
            }
        })
    }
}

/// Reads the raw `XDG_CURRENT_DESKTOP` environment variable, if set.
pub(crate) fn current_desktop_env() -> Option<String> {
    std::env::var("XDG_CURRENT_DESKTOP").ok()
}

/// Splits a raw `XDG_CURRENT_DESKTOP` value into trimmed, non-empty desktop identifiers.
pub(crate) fn desktop_entries(raw: &str) -> impl Iterator<Item = &str> {
    raw.split(':')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
}
