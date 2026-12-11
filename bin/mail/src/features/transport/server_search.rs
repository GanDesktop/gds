//! Query one selected IMAP mailbox. Reconcile its epoch and persist only headers.
use anyhow::Result;
use serde_json::json;

use super::{Account, Protocol, cache::account_lock, worker};
use crate::{
    entities::inbox::{
        Folder, SearchBatch, Store,
        search::{Filters, ServerKeys},
    },
    shared::data::database_path,
};

pub(crate) struct Matches {
    pub keys: ServerKeys,
    pub matched: usize,
    pub truncated: usize,
}

/// LIST is only used to choose a scope; a search does not prune unrelated local folders.
pub(crate) fn folders(connection: &Account) -> Result<Vec<Folder>> {
    Ok(serde_json::from_slice(&worker(
        connection,
        Protocol::Imap,
        "folders",
        b"{}",
    )?)?)
}

pub(crate) fn query(
    connection: &Account,
    folder: &str,
    phrase: &str,
    filters: &Filters,
    limit: usize,
) -> Result<Matches> {
    let account = connection.incoming_key()?;
    let path = database_path()?;
    let mut store = Store::open(&path)?;
    let _guard = account_lock(&path, &account)?;
    let request =
        json!({"folder":folder, "phrase":phrase.trim(), "filters":filters, "limit":limit});
    let batch: SearchBatch = serde_json::from_slice(&worker(
        connection,
        Protocol::Imap,
        "server-search",
        &serde_json::to_vec(&request)?,
    )?)?;
    let (epoch, matched, truncated) = (batch.epoch, batch.matched, batch.truncated);
    let folder = crate::entities::inbox::normalized_folder(&account, folder)?.to_owned();
    let uids = store.save_search_batch(&account, &folder, batch)?;
    Ok(Matches {
        keys: ServerKeys {
            account,
            folder,
            epoch,
            uids,
        },
        matched,
        truncated,
    })
}
