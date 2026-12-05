//! Local reminder operations share the mailbox identity used by the sync worker.
pub(crate) use crate::entities::inbox::{
    conversation::Location,
    reminders::{Kind, Reminder},
};
use crate::{entities::inbox::Store, shared::data::database_path};
use anyhow::Result;
use chrono::Utc;

pub(crate) fn set(
    account: &str,
    at: &Location,
    kind: Kind,
    due: i64,
    expected: Option<&str>,
) -> Result<String> {
    Store::open(&database_path()?)?.set_reminder(account, at, kind, due, expected)
}
pub(crate) fn list(account: &str) -> Result<Vec<Reminder>> {
    Store::open(&database_path()?)?.reminders(account)
}
pub(crate) fn dismiss(account: &str, revision: &str) -> Result<()> {
    Store::open(&database_path()?)?.dismiss_reminder(account, revision)
}
pub(crate) fn due(account: &str) -> Result<Vec<Reminder>> {
    Ok(Store::open(&database_path()?)?
        .service_reminders(account, Utc::now().timestamp())?
        .0)
}

#[derive(Default)]
pub(crate) struct Delivery {
    pub notices: Vec<(String, Reminder)>,
    pub next: Option<i64>,
    pub errors: Vec<String>,
}

pub(crate) fn tick(accounts: impl IntoIterator<Item = String>) -> Result<Delivery> {
    let now = Utc::now().timestamp();
    let mut db = Store::open(&database_path()?)?;
    let mut result = Delivery::default();
    for key in accounts {
        match db.service_reminders(&key, now) {
            Ok((items, wake)) => {
                if !items.is_empty()
                    && crate::features::workspace::allows(
                        &key,
                        crate::features::workspace::Notice::Reminders,
                    )
                {
                    result
                        .notices
                        .extend(items.into_iter().map(|r| (key.clone(), r)));
                }
                result.next = wake.into_iter().chain(result.next).min();
            }
            Err(error) => result.errors.push(error.to_string()),
        }
    }
    Ok(result)
}
