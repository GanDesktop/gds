//! Keep the account lock across remote identity checks, bounded scans and local eviction.
use super::{Account, Protocol, cache::account_lock, worker};
use crate::{
    entities::inbox::{
        Store, Update,
        download::{Candidate, Policy, Settings, Usage},
    },
    shared::data::database_path,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, HashSet};

#[derive(Serialize)]
pub(crate) struct Status {
    pub settings: Settings,
    pub usage: Usage,
}
#[derive(Default, Serialize)]
pub(crate) struct Report {
    pub downloaded: usize,
    pub too_large: usize,
    pub removed: usize,
    pub retained_unverified: usize,
}
#[derive(Deserialize)]
struct Scan {
    update: Update,
    older: bool,
    blocked: Vec<u32>,
    deferred: bool,
}

fn locked<T>(account: &Account, op: impl FnOnce(&str, &mut Store) -> Result<T>) -> Result<T> {
    let path = database_path()?;
    let key = account.incoming_key()?;
    let _lock = account_lock(&path, &key)?;
    op(&key, &mut Store::open(&path)?)
}

pub(crate) fn status(account: &Account, folder: &str) -> Result<Status> {
    locked(account, |key, store| {
        Ok(Status {
            settings: store.download_settings(key, folder)?,
            usage: store.download_usage(key, folder)?,
        })
    })
}

pub(crate) fn set(account: &Account, folder: &str, rule: Option<&Policy>) -> Result<()> {
    locked(account, |key, store| {
        store.set_download_rule(key, folder, rule)
    })
}

pub(crate) fn synchronize(account: &Account, folder: &str) -> Result<Report> {
    locked(account, |key, store| {
        super::cache::refresh_headers(account, key, folder, None, store)?;
        let rule = store.download_settings(key, folder)?.effective;
        let mut report = Report::default();
        scan(account, key, folder, store, &rule, &mut report)?;
        let clean = clean_locked(account, key, store)?;
        report.removed += clean.removed;
        report.retained_unverified = clean.retained_unverified;
        Ok(report)
    })
}

pub(crate) fn clean(account: &Account) -> Result<Report> {
    locked(account, |key, store| clean_locked(account, key, store))
}

pub(super) fn refresh_locked(
    account: &Account,
    key: &str,
    folder: &str,
    store: &mut Store,
) -> Result<Vec<String>> {
    let folder = crate::entities::inbox::normalized_folder(key, folder)?;
    let settings = store.download_settings(key, folder)?;
    let mut report = Report::default();
    let pinned = store.pinned_folders(key)?;
    if settings.overridden || settings.account != Policy::default() {
        scan(
            account,
            key,
            folder,
            store,
            &settings.effective,
            &mut report,
        )?;
    }
    let mut unavailable = Vec::new();
    for name in pinned {
        if name == folder {
            continue;
        }
        let rule = store.download_settings(key, &name)?.effective;
        let synced = super::cache::refresh_headers(account, key, &name, None, store)
            .and_then(|_| scan(account, key, &name, store, &rule, &mut report));
        if synced.is_err() {
            unavailable.push(name);
        }
    }
    clean_locked(account, key, store)?;
    Ok(unavailable)
}

fn scan(
    account: &Account,
    key: &str,
    folder: &str,
    store: &mut Store,
    rule: &Policy,
    report: &mut Report,
) -> Result<()> {
    if !rule.pin && !rule.prefetch {
        return Ok(());
    }
    let mut before = None;
    let folder = crate::entities::inbox::normalized_folder(key, folder)?;
    let position = store.download_scan_position(key, folder)?;
    let mut epoch = position.map(|p| p.0);
    let mut through = position.map_or(0, |p| p.1);
    let mut newest = 0;
    let mut too_large = HashSet::new();
    loop {
        let skip = store.skipped_uids(key, folder, epoch, before)?;
        let req = json!({"folder":folder,"download":true,"days":if rule.pin{None}else{rule.days},
            "before":before,"epoch":epoch,"through":through,"bodies":skip});
        let bytes = worker(account, Protocol::Imap, "sync", &serde_json::to_vec(&req)?)?;
        let result: Scan = serde_json::from_slice(&bytes)?;
        ensure!(
            before.is_none() || epoch == Some(result.update.epoch),
            "Mailbox changed while downloading offline copies. Refresh again."
        );
        let downloaded = result.update.body_count();
        report.downloaded += downloaded;
        too_large.extend(result.blocked);
        if epoch != Some(result.update.epoch) {
            through = 0;
        }
        let next = result.update.page_uids.iter().min().copied();
        newest = newest.max(
            result
                .update
                .page_uids
                .iter()
                .max()
                .copied()
                .unwrap_or_default(),
        );
        epoch = Some(result.update.epoch);
        // The download scan can visit older windows independently of normal incrementals.
        let mut update = result.update;
        update.checkpoint = None;
        // A filtered scan proves nothing about the oldest *header* that can be paged.
        if through > 0 || (!rule.pin && rule.days.is_some_and(|days| days > 0)) {
            update.preserve_history_cursor();
        }
        store.apply_update(key, folder, &update)?;
        if downloaded > 0 && !rule.pin && (rule.days.is_some() || result.deferred) {
            let clean = clean_locked(account, key, store)?;
            report.removed += clean.removed;
            report.retained_unverified = clean.retained_unverified;
        }
        if result.deferred {
            ensure!(downloaded > 0, "Offline download made no progress");
            continue;
        }
        if !result.older
            || next.is_some_and(|uid| uid <= through)
            || (!rule.pin && rule.days.is_none())
        {
            break;
        }
        let next = next.context("Offline download lost its cursor")?;
        ensure!(
            before.is_none_or(|old| next < old),
            "Offline download made no progress"
        );
        before = Some(next);
    }
    if let Some(epoch) = epoch {
        store.finish_download_scan(key, folder, epoch, newest)?;
    }
    report.too_large += too_large.len();
    Ok(())
}

pub(super) fn clean_locked(account: &Account, key: &str, store: &mut Store) -> Result<Report> {
    let mut report = Report::default();
    if !store.has_budgets(key)? {
        return Ok(report);
    }
    let mut folders: BTreeMap<(String, u32), Vec<Candidate>> = BTreeMap::new();
    for candidate in store.eviction_candidates(key)? {
        folders
            .entry((candidate.folder.clone(), candidate.epoch))
            .or_default()
            .push(candidate);
    }
    for ((folder, epoch), items) in folders {
        for batch in items.chunks(200) {
            let request = json!({"folder":folder,"epoch":epoch,"uids":batch.iter().map(|c|c.uid).collect::<Vec<_>>()});
            let reply = worker(
                account,
                Protocol::Imap,
                "download-verify",
                &serde_json::to_vec(&request)?,
            );
            let confirmed: HashSet<u32> = match reply {
                Ok(bytes) => serde_json::from_slice(&bytes)?,
                Err(_) => {
                    report.retained_unverified += batch.len();
                    continue;
                }
            };
            for item in batch {
                if confirmed.contains(&item.uid) {
                    report.removed += usize::from(store.evict_confirmed(key, item)?);
                } else {
                    report.retained_unverified += 1;
                }
            }
        }
    }
    Ok(report)
}
