//! Preferences storage for the current application.
//!
//! Every application owns its configuration file; there is no suite-wide
//! settings store.

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use directories::BaseDirs;
use gds::persistence::settings::{SettingsError, SettingsStore, StartupRead as GenericStartupRead};

use super::model::Preferences;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not determine the user's configuration directory")]
    NoConfigDirectory,
    #[error("invalid UTF-8 configuration in {path}: {source}")]
    Utf8 {
        path: PathBuf,
        #[source]
        source: std::str::Utf8Error,
    },
    #[error("invalid configuration in {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("could not serialize preferences: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error(transparent)]
    Persistence(#[from] gds::persistence::Error),
}

impl From<SettingsError> for Error {
    fn from(error: SettingsError) -> Self {
        match error {
            SettingsError::Utf8 { path, source } => Self::Utf8 { path, source },
            SettingsError::Parse { path, source } => Self::Parse { path, source },
            SettingsError::Serialize(source) => Self::Serialize(source),
            SettingsError::Persistence(source) => Self::Persistence(source),
        }
    }
}

/// Locate this application's preferences file using the platform's XDG configuration directory.
///
/// # Errors
/// Returns `NoConfigDirectory` if the user's configuration directory is unavailable.
pub fn path() -> Result<PathBuf, Error> {
    let directories = BaseDirs::new().ok_or(Error::NoConfigDirectory)?;
    Ok(directories.config_dir().join("gds/app/files/settings.toml"))
}

pub struct StartupRead {
    pub preferences: Preferences,
    pub(super) store: Store,
    pub notice: Option<String>,
}

/// Reads `settings.toml` once at startup, returning defaults plus a diagnostic notice
/// instead of overwriting corrupt or unreadable user configuration on disk.
///
/// # Errors
/// Returns [`Error::NoConfigDirectory`] if the user's configuration directory is unavailable.
pub fn read_startup() -> Result<StartupRead, Error> {
    Ok(read_startup_from(path()?))
}

pub(super) fn read_startup_from(path: PathBuf) -> StartupRead {
    let GenericStartupRead {
        settings,
        store,
        notice,
    } = SettingsStore::<Preferences>::read_startup(path);
    StartupRead {
        preferences: settings,
        store: Store(store),
        notice,
    }
}

pub(super) struct Store(SettingsStore<Preferences>);

impl Store {
    #[cfg(any(test, feature = "files-e2e"))]
    pub(super) fn for_path(path: PathBuf, local: Preferences) -> Self {
        Self(SettingsStore::for_path(path, local))
    }

    pub(super) fn set_local_baseline(&mut self, local: Preferences) {
        self.0.set_local_baseline(local);
    }

    /// # Errors
    /// Returns serialization, corrupt external file parse/UTF-8, destination
    /// protection, busy, conflict, or filesystem write errors.
    pub(super) fn save(&mut self, preferences: &Preferences) -> Result<(), Error> {
        self.0
            .save_with_merge(preferences, Preferences::merge)
            .map_err(Error::from)
    }
}
