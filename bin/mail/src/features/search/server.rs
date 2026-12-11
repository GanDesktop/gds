//! Network coverage of an explicit search. Folder failures leave local matches usable.
use super::{Scope, labels, scope, sources};
use crate::{
    entities::{inbox::search::ServerKeys, saved_search::Definition},
    features::transport,
};
use anyhow::{Result, ensure};
use serde::Serialize;

pub(crate) const DEFAULT_LIMIT: usize = 200;
pub(crate) const MAX_LIMIT: usize = 2000;

#[derive(Clone, Default, Serialize)]
pub(crate) struct Snapshot {
    pub requested: bool,
    pub offline: bool,
    pub attachments_unsupported: bool,
    pub searched: Vec<(String, String)>,
    pub failures: Vec<String>,
    pub matched: usize,
    pub truncated: usize,
    #[serde(skip)]
    pub keys: Vec<ServerKeys>,
    #[serde(skip)]
    query: Option<Definition>,
    #[serde(skip)]
    limit: usize,
}

impl Snapshot {
    pub(crate) fn reusable(&self, query: &Definition, offline: bool, limit: usize) -> bool {
        self.query.as_ref() == Some(query) && self.offline == offline && self.limit == limit
    }
}

pub(crate) fn collect(
    query: &Definition,
    offline: bool,
    limit: usize,
    running: impl Fn() -> bool,
) -> Result<Snapshot> {
    ensure!(
        (1..=MAX_LIMIT).contains(&limit),
        "Invalid IMAP search limit"
    );
    let mut snapshot = Snapshot {
        requested: true,
        query: Some(query.clone()),
        limit,
        offline,
        ..Default::default()
    };
    if offline {
        return Ok(snapshot);
    }
    let available = sources()?;
    let names = labels(&available);
    let Scope {
        accounts,
        folder,
        filters,
        ..
    } = scope(query, &available, false)?;
    ensure!(
        !query.phrase.trim().is_empty() || filters != Default::default(),
        "Enter a search phrase or filter"
    );
    if filters.attachments {
        snapshot.attachments_unsupported = true;
        return Ok(snapshot);
    }
    for key in accounts.unwrap_or_default() {
        if !running() {
            break;
        }
        let account = &available[&key];
        let folders = match &folder {
            Some(name) => vec![name.clone()],
            None => match transport::server_search::folders(account) {
                Ok(folder_list) => folder_list
                    .into_iter()
                    .filter(|f| f.selectable)
                    .map(|f| f.name)
                    .collect(),
                Err(error) => {
                    snapshot
                        .failures
                        .push(format!("{} · LIST · {error:#}", names[&key]));
                    vec!["INBOX".into()]
                }
            },
        };
        for folder in folders {
            if !running() {
                return Ok(snapshot);
            }
            match transport::server_search::query(account, &folder, &query.phrase, &filters, limit)
            {
                Ok(batch) => {
                    snapshot.matched += batch.matched;
                    snapshot.truncated += batch.truncated;
                    snapshot
                        .searched
                        .push((key.clone(), batch.keys.folder.clone()));
                    snapshot.keys.push(batch.keys);
                }
                Err(error) => snapshot
                    .failures
                    .push(format!("{} · {folder} · {error:#}", names[&key])),
            }
        }
    }
    Ok(snapshot)
}
