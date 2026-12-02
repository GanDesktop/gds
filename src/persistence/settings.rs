//! Generic atomic TOML settings storage with compare-and-swap conflict reconciliation.

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use serde::{Serialize, de::DeserializeOwned};

use super::{Error as PersistenceError, File};

/// Maximum compare-and-swap reconciliation rounds when concurrent writers race.
const MAX_CONFLICT_RETRIES: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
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
    #[error("could not serialize settings: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error(transparent)]
    Persistence(#[from] PersistenceError),
}

pub struct StartupRead<T> {
    pub settings: T,
    pub store: SettingsStore<T>,
    pub notice: Option<String>,
}

enum Baseline<T> {
    /// Disk was absent or parsed cleanly at the last sync point.
    Synced {
        expected: Option<Vec<u8>>,
        disk: T,
        local: T,
    },
    /// Disk could not be read or parsed when this store started; every save
    /// re-checks disk so corrupt or unreadable files are never overwritten while
    /// recovering automatically once the file is repaired or removed.
    Unreadable { local: T },
}

/// Optimistic compare-and-swap TOML settings store backed by [`File`].
pub struct SettingsStore<T> {
    file: File,
    baseline: Baseline<T>,
}

impl<T> SettingsStore<T> {
    fn synced(file: File, expected: Option<Vec<u8>>, disk: T, local: T) -> Self {
        Self {
            file,
            baseline: Baseline::Synced {
                expected,
                disk,
                local,
            },
        }
    }

    fn unreadable(file: File, local: T) -> Self {
        Self {
            file,
            baseline: Baseline::Unreadable { local },
        }
    }

    pub fn path(&self) -> &Path {
        self.file.path()
    }

    /// Update the local baseline used as the origin snapshot for subsequent 3-way merges.
    pub fn set_local_baseline(&mut self, local: T) {
        match &mut self.baseline {
            Baseline::Synced { local: base, .. } | Baseline::Unreadable { local: base } => {
                *base = local;
            }
        }
    }
}

impl<T: Default + Clone + DeserializeOwned> SettingsStore<T> {
    /// Read a TOML settings file once at startup, returning defaults plus a diagnostic notice
    /// instead of overwriting corrupt or unreadable user configuration on disk.
    pub fn read_startup(path: PathBuf) -> StartupRead<T> {
        let file = File::new(path);
        let bytes = match file.read() {
            Ok(bytes) => bytes,
            Err(error) => {
                let settings = T::default();
                return StartupRead {
                    store: Self::unreadable(file, settings.clone()),
                    settings,
                    notice: Some(SettingsError::from(error).to_string()),
                };
            }
        };
        let Some(bytes) = bytes else {
            let settings = T::default();
            return StartupRead {
                store: Self::synced(file, None, settings.clone(), settings.clone()),
                settings,
                notice: None,
            };
        };
        match parse_toml::<T>(file.path(), &bytes) {
            Ok(settings) => StartupRead {
                store: Self::synced(file, Some(bytes), settings.clone(), settings.clone()),
                settings,
                notice: None,
            },
            Err(error) => {
                let settings = T::default();
                StartupRead {
                    store: Self::unreadable(file, settings.clone()),
                    settings,
                    notice: Some(error.to_string()),
                }
            }
        }
    }
}

impl<T: Clone + DeserializeOwned> SettingsStore<T> {
    /// Initialize a store against `path` using `local` as the local baseline snapshot.
    pub fn for_path(path: PathBuf, local: T) -> Self {
        let file = File::new(path);
        match file.read() {
            Ok(Some(bytes)) => match parse_toml(file.path(), &bytes) {
                Ok(disk) => Self::synced(file, Some(bytes), disk, local),
                Err(_) => Self::unreadable(file, local),
            },
            Ok(None) => Self::synced(file, None, local.clone(), local),
            Err(_) => Self::unreadable(file, local),
        }
    }
}

impl<T: Default + Clone + Serialize + DeserializeOwned> SettingsStore<T> {
    /// Save `settings` atomically, retrying up to 8 compare-and-swap rounds when concurrent
    /// writers modify the file externally.
    ///
    /// `merge` receives `(local_base, desired_local, current_disk)` and produces the reconciled
    /// value to persist.
    ///
    /// # Errors
    /// Returns serialization, corrupt external file parse/UTF-8, destination protection,
    /// busy, conflict, or filesystem write errors.
    pub fn save_with_merge(
        &mut self,
        settings: &T,
        merge: impl Fn(&T, &T, &T) -> T,
    ) -> Result<(), SettingsError> {
        if let Baseline::Synced {
            expected,
            disk,
            local,
        } = &self.baseline
        {
            let target = merge(local, settings, disk);
            let contents = toml::to_string_pretty(&target)?.into_bytes();
            match self.file.write(expected.as_deref(), &contents) {
                Ok(()) => {
                    self.baseline = Baseline::Synced {
                        expected: Some(contents),
                        disk: target,
                        local: settings.clone(),
                    };
                    return Ok(());
                }
                Err(PersistenceError::Conflict(_)) => {}
                Err(error) => return Err(error.into()),
            }
        }

        self.reconcile_and_save(settings, merge)
    }

    /// Save `settings` atomically using last-write semantics on valid files while still
    /// protecting corrupt or unreadable files from being clobbered.
    ///
    /// # Errors
    /// Returns serialization, corrupt external file parse/UTF-8, destination protection,
    /// busy, conflict, or filesystem write errors.
    pub fn save(&mut self, settings: &T) -> Result<(), SettingsError> {
        self.save_with_merge(settings, |_base, desired, _disk| desired.clone())
    }

    fn reconcile_and_save(
        &mut self,
        settings: &T,
        merge: impl Fn(&T, &T, &T) -> T,
    ) -> Result<(), SettingsError> {
        let local_base = match &self.baseline {
            Baseline::Synced { local, .. } | Baseline::Unreadable { local } => local.clone(),
        };

        for _ in 0..MAX_CONFLICT_RETRIES {
            let disk_bytes = self.file.read()?;
            let disk_settings = match &disk_bytes {
                Some(bytes) => parse_toml(self.path(), bytes)?,
                None => T::default(),
            };
            let merged = merge(&local_base, settings, &disk_settings);
            let contents = toml::to_string_pretty(&merged)?.into_bytes();
            match self.file.write(disk_bytes.as_deref(), &contents) {
                Ok(()) => {
                    self.baseline = Baseline::Synced {
                        expected: Some(contents),
                        disk: merged,
                        local: settings.clone(),
                    };
                    return Ok(());
                }
                Err(PersistenceError::Conflict(_)) => continue,
                Err(error) => return Err(error.into()),
            }
        }

        Err(SettingsError::Persistence(PersistenceError::Conflict(
            self.path().to_owned(),
        )))
    }
}

fn parse_toml<T: DeserializeOwned>(path: &Path, bytes: &[u8]) -> Result<T, SettingsError> {
    let contents = std::str::from_utf8(bytes).map_err(|source| SettingsError::Utf8 {
        path: path.to_owned(),
        source,
    })?;
    toml::from_str(contents).map_err(|source| SettingsError::Parse {
        path: path.to_owned(),
        source,
    })
}
