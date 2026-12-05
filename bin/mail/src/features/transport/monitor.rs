//! Independent IMAP folder tasks share the transport's durable UID checkpoints.
pub(super) mod control;
mod lane;
mod system;
use super::Account;
pub(crate) use crate::entities::inbox::sync::Preferences;
use crate::{
    entities::inbox::{Store, normalized_folder},
    shared::data::database_path,
};
use anyhow::{Context, Result};
use lane::Lane;
pub(crate) use lane::{Phase, Snapshot};
use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    sync::{Arc, Mutex, Once},
    time::Duration,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Failure {
    Offline,
    Authentication,
    Server,
}
#[derive(Debug)]
struct WorkerFailure(Option<i32>, String);
impl fmt::Display for WorkerFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.1)
    }
}
impl std::error::Error for WorkerFailure {}
pub(super) fn failure(code: Option<i32>, message: &str) -> anyhow::Error {
    WorkerFailure(code, message.to_owned()).into()
}
pub(super) fn worker_code(err: &anyhow::Error) -> Option<i32> {
    err.downcast_ref::<WorkerFailure>().and_then(|e| e.0)
}
fn cause(err: &anyhow::Error) -> Failure {
    match worker_code(err) {
        Some(75 | 79 | 81) => Failure::Offline,
        Some(76 | 80) => Failure::Authentication,
        _ => Failure::Server,
    }
}

type Lanes = BTreeMap<(String, String), Arc<Lane>>;
pub(crate) struct Hub {
    scope: gds::service::task_manager::Scope,
    shutdown: CancellationToken,
    listener: Once,
    retired: Mutex<Vec<Arc<Lane>>>,
    lanes: Mutex<Lanes>,
    changed: watch::Sender<u64>,
}
impl Hub {
    pub(crate) fn new(scope: gds::service::task_manager::Scope) -> Self {
        Self {
            scope,
            shutdown: CancellationToken::new(),
            listener: Once::new(),
            retired: Mutex::default(),
            lanes: Mutex::default(),
            changed: watch::channel(0).0,
        }
    }
    /// The process scope owns the system listener independently of individual windows.
    pub(crate) fn listen(self: &Arc<Self>) {
        self.listener.call_once(|| {
            drop(self.scope.spawn_cancellable_named(
                "Listen for network recovery and resume",
                system::listen(Arc::downgrade(self), self.shutdown.clone()),
            ))
        });
    }
    pub(crate) fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }
    pub(crate) fn list(&self) -> Vec<Snapshot> {
        self.lanes
            .lock()
            .expect("sync tasks")
            .values()
            .map(|l| l.snapshot())
            .collect()
    }
    pub(crate) fn reconcile(
        &self,
        accounts: &HashMap<String, Account>,
        online: bool,
    ) -> Result<()> {
        let mut lanes = self.lanes.lock().expect("sync tasks");
        if self.shutdown.is_cancelled() {
            return Ok(());
        }
        let mut retired = self.retired.lock().expect("retired sync workers");
        retired.retain(|lane| {
            if lane.finished() {
                lane.join();
                return false;
            }
            true
        });
        let mut resume = Vec::new();
        lanes.retain(|(key, folder), lane| {
            let keep = accounts
                .get(key)
                .is_some_and(|a| lane.revision == revision(a));
            if !keep {
                let snapshot = lane.snapshot();
                lane.stop();
                retired.push(lane.clone());
                if let Some(current) = accounts.get(key) {
                    resume.push((
                        key.clone(),
                        folder.clone(),
                        current.clone(),
                        online && snapshot.phase != Phase::Cancelled,
                    ));
                }
            }
            keep
        });
        for (key, folder, account, online) in resume {
            lanes.insert(
                (key.clone(), folder.clone()),
                Lane::start(
                    &self.scope,
                    account,
                    key,
                    folder,
                    online,
                    self.changed.clone(),
                )?,
            );
        }
        for (key, account) in accounts {
            let id = (key.clone(), "INBOX".to_owned());
            if let std::collections::btree_map::Entry::Vacant(slot) = lanes.entry(id) {
                slot.insert(Lane::start(
                    &self.scope,
                    account.clone(),
                    key.clone(),
                    "INBOX".into(),
                    online,
                    self.changed.clone(),
                )?);
            }
        }
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
        Ok(())
    }
    fn lane(&self, key: &str, folder: &str) -> Result<Arc<Lane>> {
        self.lanes
            .lock()
            .expect("sync tasks")
            .get(&(key.to_owned(), normalized_folder(key, folder)?.to_owned()))
            .cloned()
            .context("The folder synchronization task is unavailable")
    }
    pub(crate) fn request(
        &self,
        account: &Account,
        folder: &str,
        before: Option<u32>,
    ) -> Result<()> {
        let key = account.incoming_key()?;
        let folder = normalized_folder(&key, folder)?.to_owned();
        let mut lanes = self.lanes.lock().expect("sync tasks");
        anyhow::ensure!(
            !self.shutdown.is_cancelled(),
            "The synchronization service has closed"
        );
        let id = (key.clone(), folder.clone());
        if let Some(lane) = lanes.get(&id) {
            lane.request(before);
            return Ok(());
        }
        let lane = Lane::start(
            &self.scope,
            account.clone(),
            key,
            folder,
            false,
            self.changed.clone(),
        )?;
        lane.request(before);
        lanes.insert(id, lane);
        Ok(())
    }
    pub(crate) fn cancel(&self, key: &str, folder: &str) -> Result<()> {
        self.lane(key, folder)?.pause();
        Ok(())
    }
    pub(crate) fn retry(&self, key: &str, folder: &str) -> Result<()> {
        self.lane(key, folder)?.retry();
        Ok(())
    }
    pub(crate) fn wake(&self) {
        for lane in self.lanes.lock().expect("sync tasks").values() {
            lane.wake();
        }
    }
    pub(crate) fn stop(&self) {
        self.shutdown.cancel();
        for lane in self.lanes.lock().expect("sync tasks").values() {
            lane.stop();
        }
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
    }
    pub(crate) fn join(&self) {
        let mut lanes = self
            .lanes
            .lock()
            .expect("sync tasks")
            .values()
            .cloned()
            .collect::<Vec<_>>();
        lanes.extend(
            self.retired
                .lock()
                .expect("retired sync workers")
                .iter()
                .cloned(),
        );
        for lane in lanes {
            lane.join();
        }
    }
    pub(crate) fn configure(&self, key: &str, preferences: Preferences) -> Result<()> {
        Store::open(&database_path()?)?.save_monitor_preferences(key, preferences)?;
        for ((account, _), lane) in self.lanes.lock().expect("sync tasks").iter() {
            if account == key {
                lane.configure(preferences);
            }
        }
        Ok(())
    }
}
impl Drop for Hub {
    fn drop(&mut self) {
        self.stop();
        self.join();
    }
}
fn revision(account: &Account) -> i64 {
    match account {
        Account::Saved(p) => p.revision,
        Account::Environment => 0,
    }
}
pub(crate) fn preferences(account: &Account) -> Result<Preferences> {
    Store::open(&database_path()?)?.monitor_preferences(&account.incoming_key()?)
}
pub(crate) fn save_preferences(account: &Account, p: Preferences) -> Result<()> {
    Store::open(&database_path()?)?.save_monitor_preferences(&account.incoming_key()?, p)
}

pub(super) fn backoff(attempt: u32) -> Duration {
    Duration::from_secs((2u64 << attempt.saturating_sub(1).min(8)).min(300))
}

#[cfg(test)]
mod tests;
