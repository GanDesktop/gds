//! Pure-Rust detection of the active desktop icon theme across Plasma, GNOME, GTK, Qt, and Portal.

use std::path::{Path, PathBuf};

use directories::BaseDirs;

use crate::appearance::desktop::SessionDesktop;

/// Detects the active desktop icon theme name with an explicit optional Portal value.
#[must_use]
pub fn detect_system_icon_theme_with_portal(portal_icon_theme: Option<&str>) -> String {
    let desktop = SessionDesktop::current();
    let config_dir = BaseDirs::new().map(|dirs| dirs.config_dir().to_path_buf());
    detect_from_sources(desktop, config_dir.as_deref(), portal_icon_theme)
}

/// Configuration files that may change the active desktop icon theme and should be watched.
#[must_use]
pub fn system_theme_watch_paths() -> Vec<PathBuf> {
    let Some(dirs) = BaseDirs::new() else {
        return Vec::new();
    };
    let config = dirs.config_dir();
    vec![
        config.join("kdeglobals"),
        config.join("gtk-4.0/settings.ini"),
        config.join("gtk-3.0/settings.ini"),
        config.join("qt6ct/qt6ct.conf"),
        config.join("qt5ct/qt5ct.conf"),
    ]
}

fn detect_from_sources(
    desktop: Option<SessionDesktop>,
    config_dir: Option<&Path>,
    portal_icon_theme: Option<&str>,
) -> String {
    let portal = || portal_icon_theme.and_then(clean_theme_name);
    let read_cfg = |rel: &str, section: &str, key: &str| {
        config_dir.and_then(|dir| read_ini_value(&dir.join(rel), section, key))
    };
    let kde = || read_cfg("kdeglobals", "Icons", "Theme");
    let gtk4 = || read_cfg("gtk-4.0/settings.ini", "Settings", "gtk-icon-theme-name");
    let gtk3 = || read_cfg("gtk-3.0/settings.ini", "Settings", "gtk-icon-theme-name");
    let qt6 = || read_cfg("qt6ct/qt6ct.conf", "Appearance", "icon_theme");
    let qt5 = || read_cfg("qt5ct/qt5ct.conf", "Appearance", "icon_theme");

    match desktop {
        Some(SessionDesktop::Kde) => kde()
            .or_else(portal)
            .or_else(gtk4)
            .or_else(gtk3)
            .or_else(qt6)
            .or_else(qt5)
            .unwrap_or_else(|| "breeze".to_owned()),
        Some(SessionDesktop::Gnome) | None => portal()
            .or_else(gtk4)
            .or_else(gtk3)
            .or_else(kde)
            .or_else(qt6)
            .or_else(qt5)
            .unwrap_or_else(|| "Adwaita".to_owned()),
    }
}

fn read_ini_value(path: &Path, target_section: &str, target_key: &str) -> Option<String> {
    const MAX_ICON_CONFIG_BYTES: u64 = 512 * 1024;
    let read = crate::persistence::regular_file::read_to_string_bounded(
        path,
        MAX_ICON_CONFIG_BYTES,
        crate::persistence::regular_file::SymlinkPolicy::Follow,
    )
    .ok()?;
    let ini = ini::Ini::load_from_str_opt(
        &read.contents,
        ini::ParseOption {
            enabled_quote: false,
            enabled_escape: false,
            ..Default::default()
        },
    )
    .ok()?;
    ini.get_from(Some(target_section), target_key)
        .and_then(clean_theme_name)
}

fn clean_theme_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'').trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed == "."
        || trimmed == ".."
    {
        return None;
    }
    Some(trimmed.to_owned())
}

#[cfg(test)]
pub(super) fn detect_for_test(
    desktop: &str,
    config_dir: Option<&Path>,
    portal_icon_theme: Option<&str>,
) -> String {
    detect_from_sources(
        SessionDesktop::from_env(desktop),
        config_dir,
        portal_icon_theme,
    )
}
