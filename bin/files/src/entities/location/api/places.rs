use std::path::{Path, PathBuf};

use gds::service::storage::{self, Database, MigrationFile, MigrationSet, Options};
use toasty::models;

#[cfg(test)]
use super::super::model::address::Location;
use super::super::model::places::{Change, Places};
use accessor::{Accessor, TxOutcome, XdgSyncState};
use record::{PlacesMeta, QuickAccessLocation, SavedLocation, ViewSettings};
use user_dirs::{DirProbe, reconcile_probe_paths, seed_probe_paths};

pub(crate) use user_dirs::{LoadedUserDirs, UserDirsSource, XdgUserDirSlot, XdgUserDirs};

mod accessor;
mod record;
mod user_dirs;

const MIGRATIONS: MigrationSet = MigrationSet::new(&[
    MigrationFile::new(
        1,
        "001-places.sql",
        include_str!("places/assets/001-places.sql"),
    ),
    MigrationFile::new(
        2,
        "002-quick-access.sql",
        include_str!("places/assets/002-quick-access.sql"),
    ),
    // Databases created before migrations 001..005 were squashed into 001 already
    // recorded id = 2..5 in `__toasty_migrations`, causing Toasty to skip id = 2.
    // Re-running with IF NOT EXISTS at id = 6 heals those databases idempotently.
    MigrationFile::new(
        6,
        "006-quick-access-compat.sql",
        include_str!("places/assets/006-quick-access-compat.sql"),
    ),
]);

/// Result of syncing persisted Quick Access entries with XDG user directories.
#[derive(Clone, Debug)]
pub(crate) struct SyncResult {
    pub(crate) places: Places,
    pub(crate) changed: bool,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("invalid saved remote location: {0}")]
    Remote(String),
    #[error(transparent)]
    Storage(#[from] storage::Error),
    #[error(transparent)]
    Database(#[from] toasty::Error),
    #[error(transparent)]
    Task(#[from] gds::service::task_manager::Error),
    #[error("invalid places data: {0}")]
    Data(#[from] serde_json::Error),
}

#[derive(Clone)]
pub(crate) struct Store {
    db: Database,
    tasks: gds::service::task_manager::Scope,
}

impl Store {
    async fn probe_dirs(
        tasks: &gds::service::task_manager::Scope,
        paths: Vec<PathBuf>,
    ) -> Result<DirProbe, Error> {
        if paths.is_empty() {
            return Ok(DirProbe::default());
        }
        let probed = tasks
            .spawn_blocking_named("Probe XDG user directories", move || DirProbe::probe(paths))
            .await?;
        Ok(probed)
    }

    /// # Errors
    /// Reports database or migration failures.
    pub(crate) async fn open_at(
        tasks: &gds::service::task_manager::Scope,
        path: &Path,
    ) -> Result<Self, Error> {
        let Some(source) = UserDirsSource::current() else {
            return Self::open_at_with_xdg_dirs(tasks, path, None, &XdgUserDirs::default()).await;
        };
        let load_source = source.clone();
        let LoadedUserDirs {
            dirs: xdg_dirs,
            read_error,
        } = tasks
            .spawn_blocking_named("Load XDG user directories", move || {
                load_source.load_or_fallback()
            })
            .await?;
        if let Some(error) = read_error {
            tracing::warn!(
                path = %source.config_path.display(),
                %error,
                "cannot read XDG user-dirs.dirs; falling back to default names"
            );
        }
        Self::open_at_with_xdg_dirs(tasks, path, Some(source.home.as_path()), &xdg_dirs).await
    }

    /// Open a store and seed or reconcile Quick Access entries using an
    /// explicit XDG user directory snapshot.
    ///
    /// # Errors
    /// Reports database, migration, or serialization failures.
    pub(crate) async fn open_at_with_xdg_dirs(
        tasks: &gds::service::task_manager::Scope,
        path: &Path,
        home: Option<&Path>,
        xdg_dirs: &XdgUserDirs,
    ) -> Result<Self, Error> {
        let mut db = Self::open_database(tasks, path).await?;
        let sync_state = {
            let mut tx = db.transaction().await?;
            let state = Accessor::new(&mut tx).read_xdg_sync_state().await;
            match state {
                Ok(sync_state) => {
                    tx.commit().await?;
                    sync_state
                }
                Err(error) => {
                    tx.rollback().await?;
                    return Err(error);
                }
            }
        };
        let initial_candidates = match sync_state {
            XdgSyncState::Unseeded => seed_probe_paths(xdg_dirs),
            XdgSyncState::Seeded { previous } if previous.as_ref() != Some(xdg_dirs) => {
                reconcile_probe_paths(previous.as_ref(), xdg_dirs, home)
            }
            XdgSyncState::Seeded { .. } => Vec::new(),
        };
        let mut probe = Self::probe_dirs(tasks, initial_candidates).await?;

        loop {
            let mut tx = db
                .transaction_builder()
                .mode(storage::TransactionMode::Immediate)
                .begin()
                .await?;
            match Accessor::new(&mut tx)
                .initialize_with_xdg_dirs(home, xdg_dirs, &probe)
                .await
            {
                Ok(TxOutcome::Done(())) => {
                    tx.commit().await?;
                    return Ok(Self {
                        db,
                        tasks: tasks.clone(),
                    });
                }
                Ok(TxOutcome::NeedsProbe(missing)) => {
                    tx.rollback().await?;
                    let extra = Self::probe_dirs(tasks, missing).await?;
                    probe.merge(extra);
                }
                Err(error) => {
                    tx.rollback().await?;
                    return Err(error);
                }
            }
        }
    }

    /// # Errors
    /// Reports database or migration failures.
    #[cfg(test)]
    pub(crate) async fn open_at_with_quick_access(
        tasks: &gds::service::task_manager::Scope,
        path: &Path,
        default_quick_access: &[Location],
    ) -> Result<Self, Error> {
        let mut db = Self::open_database(tasks, path).await?;
        let mut tx = db
            .transaction_builder()
            .mode(storage::TransactionMode::Immediate)
            .begin()
            .await?;
        if let Err(error) = Accessor::new(&mut tx)
            .initialize(default_quick_access)
            .await
        {
            tx.rollback().await?;
            return Err(error);
        }
        tx.commit().await?;
        Ok(Self {
            db,
            tasks: tasks.clone(),
        })
    }

    async fn open_database(
        tasks: &gds::service::task_manager::Scope,
        path: &Path,
    ) -> Result<Database, Error> {
        let db = Options::new(MIGRATIONS)
            .models(models!(
                SavedLocation,
                QuickAccessLocation,
                PlacesMeta,
                ViewSettings
            ))
            .open(tasks, path)
            .await?;
        Ok(db)
    }

    /// Reconcile tracked XDG user directories against `xdg_dirs` in place.
    ///
    /// # Errors
    /// Reports database or serialization failures; failed edits roll back.
    pub(crate) async fn sync_xdg_user_dirs(
        &self,
        home: Option<&Path>,
        xdg_dirs: &XdgUserDirs,
    ) -> Result<SyncResult, Error> {
        let mut db = self.db.clone();
        let sync_state = {
            let mut tx = db.transaction().await?;
            let state = Accessor::new(&mut tx).read_xdg_sync_state().await;
            match state {
                Ok(sync_state) => {
                    tx.commit().await?;
                    sync_state
                }
                Err(error) => {
                    tx.rollback().await?;
                    return Err(error);
                }
            }
        };
        let initial_candidates = match sync_state {
            XdgSyncState::Seeded { previous } if previous.as_ref() != Some(xdg_dirs) => {
                reconcile_probe_paths(previous.as_ref(), xdg_dirs, home)
            }
            XdgSyncState::Unseeded | XdgSyncState::Seeded { .. } => Vec::new(),
        };
        let mut probe = Self::probe_dirs(&self.tasks, initial_candidates).await?;

        loop {
            let mut tx = db
                .transaction_builder()
                .mode(storage::TransactionMode::Immediate)
                .begin()
                .await?;
            match Accessor::new(&mut tx)
                .sync_xdg_user_dirs(home, xdg_dirs, &probe)
                .await
            {
                Ok(TxOutcome::Done(outcome)) => {
                    tx.commit().await?;
                    return Ok(outcome);
                }
                Ok(TxOutcome::NeedsProbe(missing)) => {
                    tx.rollback().await?;
                    let extra = Self::probe_dirs(&self.tasks, missing).await?;
                    probe.merge(extra);
                }
                Err(error) => {
                    tx.rollback().await?;
                    return Err(error);
                }
            }
        }
    }

    /// # Errors
    /// Reports unavailable storage or invalid persisted records.
    pub(crate) async fn read(&self) -> Result<Places, Error> {
        let mut db = self.db.clone();
        let mut tx = db.transaction().await?;
        let result = Accessor::new(&mut tx).snapshot().await;
        match result {
            Ok(places) => {
                tx.commit().await?;
                Ok(places)
            }
            Err(error) => {
                tx.rollback().await?;
                Err(error)
            }
        }
    }

    /// # Errors
    /// Reports database or serialization failures; failed edits roll back.
    pub(crate) async fn save(&self, changes: Vec<Change>) -> Result<Places, Error> {
        let mut db = self.db.clone();
        let mut tx = db
            .transaction_builder()
            .mode(storage::TransactionMode::Immediate)
            .begin()
            .await?;
        let result = Accessor::new(&mut tx).save(&changes).await;
        match result {
            Ok(places) => {
                tx.commit().await?;
                Ok(places)
            }
            Err(error) => {
                tx.rollback().await?;
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests;
