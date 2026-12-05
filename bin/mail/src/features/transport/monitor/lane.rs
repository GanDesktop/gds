use super::{
    Account, Failure, Preferences, backoff, cause,
    control::{Control, ReadJob},
    revision,
};
use crate::{
    entities::inbox::{Store, sync::Receipt},
    features::transport,
    shared::data::database_path,
};
use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::json;
use std::{
    sync::{Arc, Condvar, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Phase {
    Queued,
    Syncing,
    Negotiating,
    Idle,
    Polling,
    Ready,
    Offline,
    Failed,
    Authentication,
    Cancelled,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Snapshot {
    pub key: String,
    pub account: String,
    pub account_revision: i64,
    pub folder: String,
    pub phase: Phase,
    pub last_success: Option<i64>,
    pub pages: u32,
    pub examined: u32,
    pub current_folder: String,
    pub unavailable_pins: Vec<String>,
    pub next_retry: Option<u64>,
    pub failures: u32,
    pub detail: String,
    pub completed: u64,
    pub arrivals: u64,
    pub new_messages: u32,
    pub preferences: Preferences,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Work {
    Sync(Option<u32>),
    Probe,
    Idle,
}
struct Data {
    view: Snapshot,
    stopped: bool,
    generation: u64,
    queued: Option<(SystemTime, Work)>,
    running: Option<(Work, Control)>,
    last_before: Option<u32>,
    receipt: Receipt,
}
pub(super) struct Lane {
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    pub revision: i64,
    account: Account,
    key: String,
    folder: String,
    data: Mutex<Data>,
    wake: Condvar,
    changed: watch::Sender<u64>,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
impl Lane {
    pub fn start(
        scope: &gds::service::task_manager::Scope,
        account: Account,
        key: String,
        folder: String,
        online: bool,
        changed: watch::Sender<u64>,
    ) -> Result<Arc<Self>> {
        let view = Snapshot {
            key: key.clone(),
            account: account.identity().unwrap_or_default(),
            account_revision: revision(&account),
            folder: folder.clone(),
            phase: if online {
                Phase::Queued
            } else {
                Phase::Cancelled
            },
            last_success: None,
            pages: 0,
            examined: 0,
            current_folder: folder.clone(),
            unavailable_pins: Vec::new(),
            next_retry: None,
            failures: 0,
            detail: String::new(),
            completed: 0,
            arrivals: 0,
            new_messages: 0,
            preferences: Preferences::default(),
        };
        let lane = Arc::new(Self {
            thread: Mutex::default(),
            revision: revision(&account),
            account,
            key,
            folder,
            data: Mutex::new(Data {
                view,
                stopped: false,
                generation: 0,
                queued: online.then(|| (SystemTime::now(), Work::Sync(None))),
                running: None,
                last_before: None,
                receipt: Receipt::default(),
            }),
            wake: Condvar::new(),
            changed,
        });
        let runner = lane.clone();
        let thread = scope.spawn_thread_named(
            "Synchronize mail folder",
            std::thread::Builder::new().name("mail-folder-sync".into()),
            move || runner.run(),
        )?;
        *lane.thread.lock().expect("sync worker") = Some(thread);
        Ok(lane)
    }
    fn publish(&self) {
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
        self.wake.notify_all();
    }
    pub fn snapshot(&self) -> Snapshot {
        self.data.lock().expect("sync state").view.clone()
    }
    fn interrupt(d: &mut Data) {
        d.generation = d.generation.wrapping_add(1);
        if let Some((_, task)) = &d.running {
            task.cancel();
        }
    }
    fn queue(d: &mut Data, work: Work, delay: Duration, phase: Phase) {
        d.queued = Some((SystemTime::now() + delay, work));
        d.view.phase = phase;
        d.view.next_retry = (!delay.is_zero()).then(|| now() + delay.as_secs());
    }
    pub fn request(&self, before: Option<u32>) {
        let mut d = self.data.lock().expect("sync state");
        if d.running
            .as_ref()
            .is_some_and(|(w, c)| *w == Work::Sync(before) && !c.stopped())
        {
            return;
        }
        Self::interrupt(&mut d);
        d.last_before = before;
        d.view.failures = 0;
        d.view.detail.clear();
        Self::queue(&mut d, Work::Sync(before), Duration::ZERO, Phase::Queued);
        self.publish();
    }
    pub fn retry(&self) {
        let before = self.data.lock().expect("sync state").last_before;
        self.request(before);
    }
    pub fn pause(&self) {
        let mut d = self.data.lock().expect("sync state");
        Self::interrupt(&mut d);
        d.queued = None;
        d.view.next_retry = None;
        d.view.phase = Phase::Cancelled;
        d.view.detail.clear();
        self.publish();
    }
    pub fn join(&self) {
        if let Some(t) = self.thread.lock().expect("sync worker").take() {
            let _ = t.join();
        }
    }
    pub fn finished(&self) -> bool {
        self.thread
            .lock()
            .expect("sync worker")
            .as_ref()
            .is_none_or(|t| t.is_finished())
    }
    pub fn stop(&self) {
        let mut d = self.data.lock().expect("sync state");
        d.stopped = true;
        Self::interrupt(&mut d);
        self.wake.notify_all();
    }
    pub fn wake(&self) {
        let d = self.data.lock().expect("sync state");
        if matches!(
            d.view.phase,
            Phase::Cancelled | Phase::Authentication | Phase::Syncing | Phase::Queued
        ) || (self.folder != "INBOX" && d.queued.is_none())
        {
            return;
        }
        let before = d.last_before;
        drop(d);
        self.request(before);
    }
    pub fn configure(&self, p: Preferences) {
        let mut d = self.data.lock().expect("sync state");
        d.view.preferences = p;
        drop(d);
        self.wake();
        self.publish();
    }
    fn run(self: Arc<Self>) {
        if let Ok(store) = database_path().and_then(|p| Store::open(&p)) {
            let mut d = self.data.lock().expect("sync state");
            d.view.last_success = store.last_sync(&self.key, &self.folder).ok().flatten();
            if let Ok(prefs) = store.monitor_preferences(&self.key) {
                d.view.preferences = prefs;
            }
            self.publish();
        }
        loop {
            let mut d = self.data.lock().expect("sync state");
            let work = loop {
                if d.stopped {
                    return;
                }
                if let Some((at, work)) = d.queued {
                    if let Ok(delay) = at.duration_since(SystemTime::now())
                        && !delay.is_zero()
                    {
                        d = self.wake.wait_timeout(d, delay).expect("sync wait").0;
                        continue;
                    }
                    d.queued = None;
                    break work;
                }
                d = self.wake.wait(d).expect("sync wait");
            };
            let generation = d.generation;
            let weak = Arc::downgrade(&self);
            let task = Control::new(move |folder, count| {
                if let Some(lane) = weak.upgrade() {
                    let mut d = lane.data.lock().expect("sync state");
                    if d.generation == generation && !d.stopped {
                        d.view.current_folder = folder.to_owned();
                        d.view.pages += 1;
                        d.view.examined += count;
                        lane.publish();
                    }
                }
            });
            d.running = Some((work, task.clone()));
            d.view.next_retry = None;
            d.view.phase = match work {
                Work::Sync(_) => {
                    d.view.pages = 0;
                    d.view.examined = 0;
                    d.view.current_folder = self.folder.clone();
                    Phase::Syncing
                }
                Work::Probe => Phase::Negotiating,
                Work::Idle => Phase::Idle,
            };
            let receipt = d.receipt;
            drop(d);
            self.publish();
            let result = self.execute(ReadJob::monitored(&self.account, &task), work, receipt);
            let mut d = self.data.lock().expect("sync state");
            d.running = None;
            if d.stopped {
                return;
            }
            if generation != d.generation {
                continue;
            }
            match result {
                Ok(Outcome::Synced(receipt, unavailable)) => {
                    d.view.unavailable_pins = unavailable;
                    d.receipt = receipt;
                    d.view.last_success = Some(receipt.at);
                    d.view.completed += 1;
                    d.view.new_messages = receipt.new;
                    d.view.arrivals += u64::from(receipt.new);
                    d.view.failures = 0;
                    d.view.detail.clear();
                    if self.folder == "INBOX" {
                        d.last_before = None;
                        if d.view.preferences.push {
                            Self::queue(&mut d, Work::Probe, Duration::ZERO, Phase::Negotiating);
                        } else {
                            Self::poll(&mut d);
                        }
                    } else {
                        d.view.phase = Phase::Ready;
                    }
                }
                Ok(Outcome::Observe(mode)) => match mode.as_str() {
                    "idle" => Self::queue(&mut d, Work::Idle, Duration::ZERO, Phase::Idle),
                    "changed" | "renew" => {
                        Self::queue(&mut d, Work::Sync(None), Duration::ZERO, Phase::Queued)
                    }
                    _ => Self::poll(&mut d),
                },
                Err(err) => {
                    d.view.failures = d.view.failures.saturating_add(1);
                    d.view.detail = format!("{err:#}");
                    if cause(&err) == Failure::Authentication {
                        d.view.phase = Phase::Authentication;
                        d.queued = None;
                    } else {
                        let delay = backoff(d.view.failures);
                        let before = d.last_before;
                        Self::queue(
                            &mut d,
                            Work::Sync(before),
                            delay,
                            if cause(&err) == Failure::Offline {
                                Phase::Offline
                            } else {
                                Phase::Failed
                            },
                        );
                    }
                }
            }
            self.publish();
        }
    }
    fn poll(d: &mut Data) {
        let delay = Duration::from_secs(d.view.preferences.interval_seconds.into());
        Self::queue(d, Work::Sync(None), delay, Phase::Polling);
    }
    fn execute(&self, job: ReadJob<'_>, work: Work, previous: Receipt) -> Result<Outcome> {
        if let Work::Sync(before) = work {
            let page = transport::cache::refresh(job, &self.folder, before)?;
            job.check()?;
            return Ok(Outcome::Synced(
                Store::open(&database_path()?)?.complete_sync(
                    &self.key,
                    &self.folder,
                    before.is_none(),
                    before.is_none()
                        && self.folder == "INBOX"
                        && crate::entities::workspace::Store::open(
                            &crate::shared::data::data_dir()?
                        )
                        .and_then(|s| s.notices(&self.key))
                        .is_ok_and(|n| n.allows(crate::entities::workspace::Notice::Arrivals)),
                )?,
                page.unavailable_pins,
            ));
        }
        let req = json!({"probe":work==Work::Probe,"folder":self.folder,"epoch":previous.epoch,"high":previous.high,"count":previous.count,"seconds":25*60});
        let raw = job.read("observe", &serde_json::to_vec(&req)?)?;
        Ok(Outcome::Observe(
            serde_json::from_slice(&raw).context("Invalid IMAP monitoring response")?,
        ))
    }
}
enum Outcome {
    Synced(Receipt, Vec<String>),
    Observe(String),
}
