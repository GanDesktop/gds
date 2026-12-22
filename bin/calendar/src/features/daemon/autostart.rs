//! Background login-autostart management via `org.freedesktop.portal.Background` (when
//! sandboxed) or an XDG autostart `.desktop` entry.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

const AUTOSTART_FILENAME: &str = "io.github.GanDesktop.GdsCalendar.daemon.desktop";

/// Result of toggling background login autostart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutostartOutcome {
    PortalConfigured { autostart: bool, background: bool },
    XdgDesktopFile { path: PathBuf, enabled: bool },
}

/// Returns `$XDG_CONFIG_HOME/autostart` (falling back to `~/.config/autostart`).
#[must_use]
pub fn xdg_autostart_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir).join("autostart"));
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| PathBuf::from(home).join(".config/autostart"))
}

/// Standard XDG autostart `.desktop` file payload launching `gds-calendar --daemon`.
#[must_use]
pub fn autostart_desktop_content() -> &'static str {
    "[Desktop Entry]\n\
Type=Application\n\
Name=GDS Calendar Daemon\n\
Exec=gds-calendar --daemon\n\
Icon=io.github.GanDesktop.GdsCalendar\n\
Terminal=false\n\
X-GNOME-Autostart-enabled=true\n"
}

/// Atomically writes or removes the daemon XDG autostart `.desktop` file in `autostart_dir`.
///
/// # Errors
///
/// Returns any filesystem error encountered while creating, writing, syncing, or removing the file.
pub fn write_xdg_autostart_desktop(
    autostart_dir: &Path,
    enabled: bool,
) -> std::io::Result<PathBuf> {
    let path = autostart_dir.join(AUTOSTART_FILENAME);
    if !enabled {
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        return Ok(path);
    }

    fs::create_dir_all(autostart_dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(autostart_dir)?;
    tmp.write_all(autostart_desktop_content().as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(&path).map_err(|err| err.error)?;
    if let Ok(dir) = File::open(autostart_dir) {
        let _ = dir.sync_all();
    }
    Ok(path)
}

/// Returns `true` if the daemon autostart `.desktop` file currently exists in `autostart_dir`.
#[allow(dead_code)]
#[must_use]
pub fn is_xdg_autostart_enabled(autostart_dir: &Path) -> bool {
    autostart_dir.join(AUTOSTART_FILENAME).is_file()
}

/// Enables or disables login autostart for `gds-calendar --daemon`.
///
/// Uses `org.freedesktop.portal.Background` when sandboxed, and falls back to an XDG autostart
/// `.desktop` file otherwise.
///
/// # Errors
///
/// Returns a descriptive error message when the portal or filesystem operation fails.
pub async fn set_autostart_enabled(enabled: bool) -> Result<AutostartOutcome, String> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if ashpd::is_sandboxed() {
        let response = ashpd::desktop::background::Background::request()
            .reason("Run GDS Calendar reminders and background sync")
            .auto_start(enabled)
            .command(["gds-calendar", "--daemon"])
            .dbus_activatable(false)
            .send()
            .await
            .map_err(|err| format!("Background portal request failed: {err}"))?
            .response()
            .map_err(|err| format!("Background portal declined request: {err}"))?;
        return Ok(AutostartOutcome::PortalConfigured {
            autostart: response.auto_start(),
            background: response.run_in_background(),
        });
    }

    let dir = xdg_autostart_dir()
        .ok_or_else(|| "could not determine XDG autostart directory".to_owned())?;
    let path = write_xdg_autostart_desktop(&dir, enabled).map_err(|err| {
        format!(
            "failed to update autostart entry at {}: {err}",
            dir.display()
        )
    })?;
    Ok(AutostartOutcome::XdgDesktopFile { path, enabled })
}
