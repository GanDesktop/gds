//! TOML preference storage backed by `gds::persistence::settings::SettingsStore`.

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use directories::BaseDirs;
use gds::persistence::settings::{SettingsStore, StartupRead as SharedStartupRead};

use super::model::Preferences;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not determine user configuration directory")]
    NoConfigDirectory,
}

/// Resolves the per-user `settings.toml` path for `GDS Images`.
///
/// # Errors
/// Returns [`Error::NoConfigDirectory`] when `XDG_CONFIG_HOME` / home cannot be resolved.
pub(super) fn path() -> Result<PathBuf, Error> {
    let dirs = BaseDirs::new().ok_or(Error::NoConfigDirectory)?;
    Ok(dirs.config_dir().join("gds/app/images/settings.toml"))
}

pub struct StartupRead {
    pub preferences: Preferences,
    pub(super) store: SettingsStore<Preferences>,
    pub notice: Option<String>,
}

/// Reads `settings.toml` exactly once at startup, returning defaults plus a diagnostic notice
/// instead of crashing on unreadable files or overwriting corrupt user configuration on disk.
///
/// # Errors
/// Returns [`Error::NoConfigDirectory`] when `XDG_CONFIG_HOME` / home cannot be resolved.
pub fn read_startup() -> Result<StartupRead, Error> {
    Ok(read_startup_from(path()?))
}

pub(crate) fn read_startup_from(path: PathBuf) -> StartupRead {
    let SharedStartupRead {
        settings,
        store,
        notice,
    } = SettingsStore::read_startup(path);
    StartupRead {
        preferences: settings,
        store,
        notice,
    }
}
