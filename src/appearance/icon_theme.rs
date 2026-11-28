//! Pure-Rust FreeDesktop Icon Theme Specification (0.13) index and system theme detection.
//!
//! Resolves icon names across `$HOME/.icons`, `$XDG_DATA_HOME/icons`, `$XDG_DATA_DIRS/icons`,
//! and `/usr/share/pixmaps` using an immutable in-memory inverted index per active theme chain,
//! avoiding per-lookup filesystem `stat` storms during directory browsing.

mod detect;
mod index;
#[cfg(test)]
mod tests;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub use detect::{
    detect_system_icon_theme, detect_system_icon_theme_with_portal, system_theme_watch_paths,
};
pub use index::{
    IconFormat, IconStyle, IconThemeIndex, IconThemeSummary, ResolvedIcon, available_themes,
    available_themes_in_roots,
};

/// Source category shown in settings separately from a chosen custom theme ID.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SourceKind {
    #[default]
    Lucide,
    System,
    Custom,
}

/// Persisted icon theme selection across the built-in GDS Lucide set and desktop icon themes.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Use GDS's built-in monochrome Lucide vector icon theme (default).
    #[default]
    Lucide,
    /// Follow the active desktop icon theme, falling back to GDS Lucide for missing icons.
    System,
    /// Use an explicitly selected installed FreeDesktop icon theme ID (e.g. `"breeze-dark"`).
    Custom(String),
}

impl Source {
    #[must_use]
    pub fn is_default(&self) -> bool {
        matches!(self, Self::Lucide)
    }

    #[must_use]
    pub fn kind(&self) -> SourceKind {
        match self {
            Self::System => SourceKind::System,
            Self::Lucide => SourceKind::Lucide,
            Self::Custom(_) => SourceKind::Custom,
        }
    }
}

impl From<&Source> for SourceKind {
    fn from(source: &Source) -> Self {
        source.kind()
    }
}

/// Resolves standard XDG icon theme search directories in specification precedence order,
/// ignoring relative `XDG_DATA_HOME` and `XDG_DATA_DIRS` entries per the XDG Base Directory Spec.
#[must_use]
pub fn xdg_icon_search_roots() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    let data_dirs = std::env::var_os("XDG_DATA_DIRS");
    xdg_icon_search_roots_from(home.as_deref(), data_home.as_deref(), data_dirs.as_deref())
}

/// Resolves fallback legacy pixmap directories (`$XDG_DATA_HOME/pixmaps`, `$XDG_DATA_DIRS/pixmaps`,
/// and `/usr/share/pixmaps`).
#[must_use]
pub fn xdg_pixmap_search_roots() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    let data_dirs = std::env::var_os("XDG_DATA_DIRS");
    xdg_pixmap_search_roots_from(home.as_deref(), data_home.as_deref(), data_dirs.as_deref())
}

pub(crate) fn xdg_icon_search_roots_from(
    home: Option<&std::path::Path>,
    xdg_data_home: Option<&std::path::Path>,
    xdg_data_dirs: Option<&std::ffi::OsStr>,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    // Legacy user root defined by Icon Theme Spec §Directory Layout.
    if let Some(home_dir) = home.filter(|path| path.is_absolute()) {
        push_unique(&mut roots, home_dir.join(".icons"));
    }
    if let Some(data_home) = xdg_data_home.filter(|path| path.is_absolute()) {
        push_unique(&mut roots, data_home.join("icons"));
    } else if let Some(home_dir) = home.filter(|path| path.is_absolute()) {
        push_unique(&mut roots, home_dir.join(".local/share/icons"));
    }
    let mut added_system = false;
    if let Some(raw_dirs) = xdg_data_dirs {
        for dir in std::env::split_paths(raw_dirs) {
            if dir.is_absolute() {
                push_unique(&mut roots, dir.join("icons"));
                added_system = true;
            }
        }
    }
    if !added_system {
        push_unique(&mut roots, PathBuf::from("/usr/local/share/icons"));
        push_unique(&mut roots, PathBuf::from("/usr/share/icons"));
    }
    roots
}

pub(crate) fn xdg_pixmap_search_roots_from(
    home: Option<&std::path::Path>,
    xdg_data_home: Option<&std::path::Path>,
    xdg_data_dirs: Option<&std::ffi::OsStr>,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(data_home) = xdg_data_home.filter(|path| path.is_absolute()) {
        push_unique(&mut roots, data_home.join("pixmaps"));
    } else if let Some(home_dir) = home.filter(|path| path.is_absolute()) {
        push_unique(&mut roots, home_dir.join(".local/share/pixmaps"));
    }
    let mut added_system = false;
    if let Some(raw_dirs) = xdg_data_dirs {
        for dir in std::env::split_paths(raw_dirs) {
            if dir.is_absolute() {
                push_unique(&mut roots, dir.join("pixmaps"));
                added_system = true;
            }
        }
    }
    if !added_system {
        push_unique(&mut roots, PathBuf::from("/usr/local/share/pixmaps"));
        push_unique(&mut roots, PathBuf::from("/usr/share/pixmaps"));
    } else {
        push_unique(&mut roots, PathBuf::from("/usr/share/pixmaps"));
    }
    roots
}

fn push_unique(list: &mut Vec<PathBuf>, candidate: PathBuf) {
    if !list.iter().any(|existing| existing == &candidate) {
        list.push(candidate);
    }
}
