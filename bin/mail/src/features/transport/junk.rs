use super::{
    Account,
    cache::account_lock,
    roles::{self, Role},
};
pub(crate) use crate::entities::inbox::junk::{Held, Status, Verdict};
use crate::{
    entities::{
        archive::{Archive, Stored},
        inbox::{Store, actions::Entry},
    },
    shared::data::{archive_path, database_path},
};
use anyhow::{Result, ensure};
fn locked<T>(
    connection: &Account,
    operation: impl FnOnce(&str, &mut Store) -> Result<T>,
) -> Result<T> {
    let key = connection.incoming_key()?;
    let path = database_path()?;
    let _guard = account_lock(&path, &key)?;
    operation(&key, &mut Store::open(&path)?)
}
pub(super) fn destination(
    connection: &Account,
    key: &str,
    store: &Store,
) -> Result<Option<String>> {
    Ok(roles::resolve(
        &roles::load(connection)?,
        &store.catalogs(key)?,
        Role::Junk,
    ))
}
pub(crate) fn status(connection: &Account) -> Result<Status> {
    locked(connection, |account, store| store.junk_status(account))
}
pub(crate) fn enable(connection: &Account, on: bool) -> Result<Status> {
    locked(connection, |account, store| {
        if on {
            ensure!(
                destination(connection, account, store)?.is_some(),
                "Choose a Junk folder in folder management before enabling automatic filtering"
            );
        }
        store.junk_enable(account, on)?;
        store.junk_status(account)
    })
}
pub(crate) fn trust(connection: &Account, value: &str, on: bool) -> Result<Status> {
    locked(connection, |account, store| {
        store.junk_trust(account, value, on)?;
        store.junk_status(account)
    })
}
pub(crate) fn train(
    connection: &Account,
    folder: &str,
    epoch: u32,
    uids: &[u32],
    value: Verdict,
) -> Result<Vec<Entry>> {
    locked(connection, |account, store| {
        let dest = destination(connection, account, store)?;
        store.junk_mark(account, folder, epoch, uids, value, dest.as_deref())
    })
}
pub(super) fn preserve(
    job: super::ReadJob<'_>,
    account: &str,
    store: &mut Store,
    entry: &Entry,
) -> Result<()> {
    let mut spool =
        super::archive_body::spool_for_read(job, &entry.folder, entry.epoch, entry.uid, true)?;
    store.junk_save_original(account, entry.id, spool.as_file_mut())
}
pub(crate) fn recover(connection: &Account, id: i64, name: &str) -> Result<Stored> {
    locked(connection, |key, store| {
        let mut original = store.junk_original(key, id)?;
        let mut local = Archive::open(&archive_path()?)?;
        let folder = if let Some(folder) = local
            .folders()?
            .into_iter()
            .find(|folder| folder.name == name)
        {
            folder.id
        } else {
            local.create(name)?
        };
        let source = serde_json::to_string(&("quarantine", key, id))?;
        local.put(&folder, &mut original, "Quarantine", Some(&source), &|| {
            true
        })
    })
}
