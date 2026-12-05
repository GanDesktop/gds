//! Retain typed connection outcomes independently from mailbox contents and credentials.
use crate::{
    entities::diagnostics::{Check, Event, Level, Outcome, Store},
    features::transport::{self, Account},
    shared::data::data_dir,
};
use anyhow::Result;

fn journal() -> Result<Store> {
    Store::open(&data_dir()?)
}
pub(crate) fn level() -> Result<Level> {
    journal()?.level()
}
pub(crate) fn set_level(level: Level) -> Result<()> {
    journal()?.set_level(level)
}
pub(crate) fn clear() -> Result<()> {
    journal()?.clear()
}
pub(crate) fn record(check: Check, outcome: Outcome) {
    // Diagnostics must never change whether a server operation succeeds or is retried.
    if let Ok(mut db) = journal() {
        let _ = db.record(Event { check, outcome });
    }
}
pub(crate) fn preview(checks: &[Event]) -> Result<String> {
    journal()?.preview(checks)
}
pub(crate) fn probe(account: &Account) -> Vec<Event> {
    [Check::Imap, Check::Smtp, Check::ImapQuota]
        .into_iter()
        .map(|check| {
            let outcome = transport::diagnostic_probe(account, check);
            Event { check, outcome }
        })
        .collect()
}
