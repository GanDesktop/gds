pub(crate) mod server;
use anyhow::Result;
use std::collections::HashMap;

use super::transport::Account;
use crate::entities::saved_search::{Definition, Origin};

pub(crate) use crate::entities::inbox::search::{Coverage, Criteria, Hit, Progress, Scope};
use crate::{entities::inbox::Store, shared::data::database_path};

pub(crate) fn find(
    query: &str,
    scope: &Scope,
    limit: usize,
    offset: usize,
    rebuild: bool,
    progress: impl FnMut(Progress) -> bool,
) -> Result<Vec<Hit>> {
    Store::open(&database_path()?)?.find(query, scope, limit, offset, rebuild, progress)
}

/// Maps current incoming endpoints to their profile without accessing the keyring.
pub(crate) fn sources() -> Result<HashMap<String, Account>> {
    let mut available: Vec<Account> = super::accounts::registry()?
        .list()?
        .into_iter()
        .filter(|p| p.enabled)
        .map(|p| Account::Saved(p.into()))
        .collect();
    if Account::Environment.has_incoming() {
        available.push(Account::Environment);
    }
    available
        .into_iter()
        .map(|account| Ok((account.incoming_key()?, account)))
        .collect()
}

fn labels(accounts: &HashMap<String, Account>) -> HashMap<String, String> {
    let mut counts = HashMap::<String, usize>::new();
    for name in accounts.values().filter_map(Account::identity) {
        *counts.entry(name).or_default() += 1;
    }
    accounts
        .iter()
        .map(|(key, account)| {
            let mut name = account.identity().unwrap_or_default();
            if counts.get(&name).copied().unwrap_or(0) > 1 {
                match account {
                    Account::Environment => name.push_str(" (env)"),
                    Account::Saved(profile) => {
                        name.push_str(&format!(" ({})", &profile.id.to_string()[..8]))
                    }
                }
            }
            (key.clone(), name)
        })
        .collect()
}

pub(crate) struct Results {
    pub hits: Vec<Hit>,
    pub names: HashMap<String, String>,
    pub scoped_account: Option<String>,
    pub unread: u64,
    pub coverage: Coverage,
}

pub(crate) fn page(
    definition: &Definition,
    unified: bool,
    limit: usize,
    offset: usize,
    rebuild: bool,
    progress: impl FnMut(Progress) -> bool,
) -> Result<Results> {
    page_with_server(
        definition,
        unified,
        limit,
        offset,
        rebuild,
        &server::Snapshot::default(),
        progress,
    )
}

pub(crate) fn page_with_server(
    definition: &Definition,
    unified: bool,
    limit: usize,
    offset: usize,
    rebuild: bool,
    snapshot: &server::Snapshot,
    progress: impl FnMut(Progress) -> bool,
) -> Result<Results> {
    let available = sources()?;
    let names = labels(&available);
    let scope = scope(definition, &available, unified)?;
    let accounts = scope.accounts.as_deref().unwrap_or_default();
    let scoped_account = match definition.origin {
        Origin::All { .. } => None,
        Origin::Account { .. } => Some(
            accounts
                .first()
                .and_then(|key| names.get(key))
                .cloned()
                .unwrap_or_default(),
        ),
    };
    let mut store = Store::open(&database_path()?)?;
    let hits = if snapshot.keys.is_empty() {
        store.find(&definition.phrase, &scope, limit, offset, rebuild, progress)?
    } else if store.index_search(&scope, rebuild, progress)? {
        store.search_with_server(&scope, &definition.phrase, limit, offset, &snapshot.keys)?
    } else {
        Vec::new()
    };
    let unread = if unified {
        store.inbox_unread(accounts)?
    } else {
        0
    };
    Ok(Results {
        hits,
        names,
        scoped_account,
        unread,
        coverage: store.search_coverage(&scope)?,
    })
}

pub(crate) fn library() -> Result<crate::entities::saved_search::Library> {
    crate::entities::saved_search::Library::open(
        &crate::shared::data::data_dir()?.join("saved-searches.sqlite3"),
    )
}

fn scope(query: &Definition, available: &HashMap<String, Account>, list: bool) -> Result<Scope> {
    let (accounts, folder) = match &query.origin {
        Origin::All { folder } => (available.keys().cloned().collect(), folder.clone()),
        Origin::Account { profile, folder } => {
            let mut keys = Vec::new();
            for (key, account) in available {
                if account.profile_key()? == *profile {
                    keys.push(key.clone());
                }
            }
            (keys, folder.clone())
        }
    };
    Ok(Scope {
        accounts: Some(accounts),
        folder,
        filters: query.criteria.filters()?,
        list,
    })
}

/// An explicit refresh covers the enabled sources and subscribed folders of this search.
pub(crate) fn refresh(query: &Definition) -> Result<Vec<String>> {
    let accounts = sources()?;
    let labels = labels(&accounts);
    let scope = scope(query, &accounts, false)?;
    let mut failures = Vec::new();
    for key in scope.accounts.unwrap_or_default() {
        let account = &accounts[&key];
        let folders = match &scope.folder {
            Some(folder) => vec![folder.clone()],
            None => match super::transport::folders(account, true) {
                Ok(catalog) => {
                    let mut names = vec!["INBOX".to_owned()];
                    names.extend(
                        catalog
                            .into_iter()
                            .filter(|folder| {
                                folder.selectable
                                    && folder.subscribed != Some(false)
                                    && !folder.name.eq_ignore_ascii_case("INBOX")
                            })
                            .map(|folder| folder.name),
                    );
                    names
                }
                Err(error) => {
                    failures.push(format!("{} · {error:#}", labels[&key]));
                    vec!["INBOX".into()]
                }
            },
        };
        for folder in folders {
            if let Err(error) = super::transport::refresh_folder(account, &folder, None) {
                failures.push(format!("{} · {folder} · {error:#}", labels[&key]));
            }
        }
    }
    Ok(failures)
}
