//! Pure-Rust detection of the active desktop icon theme across Plasma, GNOME, GTK, Qt, and Portal.

use std::path::{Path, PathBuf};

use directories::BaseDirs;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DesktopHint {
    Kde,
    Gnome,
    Other,
}

impl DesktopHint {
    fn from_env_str(raw: &str) -> Self {
        for item in raw.split(':') {
            if item.eq_ignore_ascii_case("KDE") {
                return Self::Kde;
            }
            if item.eq_ignore_ascii_case("GNOME") {
                return Self::Gnome;
            }
        }
        Self::Other
    }
}

/// Detects the active desktop icon theme name using the cached XDG Portal snapshot (when primed)
/// and standard user desktop configuration files.
#[must_use]
pub fn detect_system_icon_theme() -> String {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    let portal_theme = crate::appearance::portal::snapshot().icon_theme;
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    let portal_theme: Option<String> = None;

    detect_system_icon_theme_with_portal(portal_theme.as_deref())
}

/// Detects the active desktop icon theme name with an explicit optional Portal value.
#[must_use]
pub fn detect_system_icon_theme_with_portal(portal_icon_theme: Option<&str>) -> String {
    let desktop =
        DesktopHint::from_env_str(&std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default());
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
    desktop: DesktopHint,
    config_dir: Option<&Path>,
    portal_icon_theme: Option<&str>,
) -> String {
    let portal = portal_icon_theme.and_then(clean_theme_name);
    let kde = config_dir.and_then(|dir| read_ini_value(&dir.join("kdeglobals"), "Icons", "Theme"));
    let gtk4 = config_dir.and_then(|dir| {
        read_ini_value(
            &dir.join("gtk-4.0/settings.ini"),
            "Settings",
            "gtk-icon-theme-name",
        )
    });
    let gtk3 = config_dir.and_then(|dir| {
        read_ini_value(
            &dir.join("gtk-3.0/settings.ini"),
            "Settings",
            "gtk-icon-theme-name",
        )
    });
    let qt6 = config_dir
        .and_then(|dir| read_ini_value(&dir.join("qt6ct/qt6ct.conf"), "Appearance", "icon_theme"));
    let qt5 = config_dir
        .and_then(|dir| read_ini_value(&dir.join("qt5ct/qt5ct.conf"), "Appearance", "icon_theme"));

    match desktop {
        DesktopHint::Kde => kde
            .or(portal)
            .or(gtk4)
            .or(gtk3)
            .or(qt6)
            .or(qt5)
            .unwrap_or_else(|| "breeze".to_owned()),
        DesktopHint::Gnome => portal
            .or(gtk4)
            .or(gtk3)
            .or(kde)
            .or(qt6)
            .or(qt5)
            .unwrap_or_else(|| "Adwaita".to_owned()),
        DesktopHint::Other => portal
            .or(gtk4)
            .or(gtk3)
            .or(kde)
            .or(qt6)
            .or(qt5)
            .unwrap_or_else(|| "Adwaita".to_owned()),
    }
}

fn read_ini_value(path: &Path, target_section: &str, target_key: &str) -> Option<String> {
    const MAX_ICON_CONFIG_BYTES: u64 = 512 * 1024;
    let (contents, _) = crate::persistence::regular_file::read_to_string_bounded(
        path,
        MAX_ICON_CONFIG_BYTES,
        crate::persistence::regular_file::SymlinkPolicy::Follow,
    )
    .ok()?;
    parse_ini_value(&contents, target_section, target_key)
}

pub(super) fn parse_ini_value(
    contents: &str,
    target_section: &str,
    target_key: &str,
) -> Option<String> {
    let mut in_section = false;
    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(section) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            in_section = section.trim() == target_section;
            continue;
        }
        if in_section
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == target_key
        {
            return clean_theme_name(value);
        }
    }
    None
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
        DesktopHint::from_env_str(desktop),
        config_dir,
        portal_icon_theme,
    )
}
