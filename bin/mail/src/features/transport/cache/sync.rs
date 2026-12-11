//! Commit each reconnect window together with the high-water UID, so an interrupted
//! refresh resumes from the last committed batch rather than losing intermediate arrivals.
use crate::entities::inbox::{Store, Update};
use anyhow::{Context, Result, ensure};
use serde_json::json;

pub(super) fn sync_pages(
    store: &mut Store,
    account: &str,
    folder: &str,
    before: Option<u32>,
    fetch: impl Fn(&[u8]) -> Result<Vec<u8>>,
    committed_page: impl Fn(u32) -> Result<()>,
) -> Result<Option<u32>> {
    let known = store.known(account, folder)?;
    let settings = store.download_settings(account, folder)?;
    let prefetch = !settings.overridden && settings.account == Default::default();
    let request = json!({"prefetch":prefetch,"folder":folder,"before":before,"epoch":known.epoch,"high":known.checkpoint,
        "known":known.known,"bodies":known.bodies,"object_versions":known.object_versions});
    let mut update: Update = serde_json::from_slice(&fetch(&serde_json::to_vec(&request)?)?)?;
    let recent = update.page_uids.clone();
    loop {
        let after = known
            .checkpoint
            .filter(|_| before.is_none() && known.epoch == Some(update.epoch));
        store.receive_update(account, folder, &update, after)?;
        committed_page(update.page_uids.len() as u32)?;
        let Some(target) = update.catch_up else {
            break;
        };
        let after = update
            .checkpoint
            .context("Missing IMAP synchronization cursor")?;
        ensure!(after < target, "Invalid IMAP synchronization range");
        let request = json!({"folder":folder,"epoch":update.epoch,"after":after,"target":target,"skip":recent});
        let next: Update = serde_json::from_slice(&fetch(&serde_json::to_vec(&request)?)?)?;
        ensure!(
            next.epoch != update.epoch || next.checkpoint.is_some_and(|position| position > after),
            "IMAP synchronization made no progress"
        );
        update = next;
    }
    Ok(before.filter(|_| known.epoch.is_none_or(|epoch| epoch == update.epoch)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn wire(checkpoint: u32, target: Option<u32>, uid: u32) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&json!({
            "epoch":7, "count":60, "older":true, "page_uids":[uid],
            "checkpoint":checkpoint, "catch_up":target, "deleted":[], "flags":{},
            "headers":[{"uid":uid,"header":"U3ViamVjdDogQQ0KDQo=","size":47,"flags":[]}],
            "bodies":[]
        }))?)
    }

    #[test]
    fn interruption_resumes_at_the_last_committed_delta_batch() {
        let data = tempfile::tempdir().unwrap();
        let path = data.path().join("mail");
        let mut store = Store::open(&path).unwrap();
        let first: Update = serde_json::from_slice(&wire(1, None, 1).unwrap()).unwrap();
        store.apply_update("home", "Archive", &first).unwrap();
        let interrupted = sync_pages(
            &mut store,
            "home",
            "Archive",
            None,
            |bytes| {
                let request: serde_json::Value = serde_json::from_slice(bytes)?;
                match request["after"].as_u64() {
                    None => wire(1, Some(60), 60),
                    Some(1) => wire(21, Some(60), 21),
                    _ => anyhow::bail!("test disconnect"),
                }
            },
            |_| Ok(()),
        );
        assert!(interrupted.is_err());
        drop(store);
        let mut store = Store::open(&path).unwrap();
        let saved = store.known("home", "Archive").unwrap();
        assert_eq!(saved.checkpoint, Some(21));
        assert!(saved.known.contains(&21));
        let batches = RefCell::new(Vec::new());
        sync_pages(
            &mut store,
            "home",
            "Archive",
            None,
            |bytes| {
                let request: serde_json::Value = serde_json::from_slice(bytes)?;
                let after = request["after"].as_u64();
                batches.borrow_mut().push(after);
                match after {
                    None => {
                        assert_eq!(request["high"], 21);
                        wire(21, Some(60), 60)
                    }
                    Some(21) => wire(41, Some(60), 41),
                    Some(41) => wire(60, None, 60),
                    _ => anyhow::bail!("unexpected cursor"),
                }
            },
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(batches.into_inner(), vec![None, Some(21), Some(41)]);
        assert_eq!(store.known("home", "Archive").unwrap().checkpoint, Some(60));
    }
}
