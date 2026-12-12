#[cfg(any(test, feature = "mail-e2e"))]
pub(super) mod test_support;
use super::{Store, normalized_folder};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct Folder {
    pub name: String,
    pub delimiter: Option<String>,
    pub selectable: bool,
    pub subscribed: Option<bool>,
    pub flags: Vec<String>,
    #[serde(default)]
    pub gmail_all_mail: bool,
}

#[derive(Deserialize)]
pub(crate) struct Header {
    /// JMAP Email.id is shared by every membership of an account.
    #[serde(default)]
    object_identity: Option<String>,
    #[serde(default)]
    object_revision: Option<String>,
    uid: u32,
    #[serde(deserialize_with = "bytes")]
    header: Vec<u8>,
    size: u32,
    flags: Vec<String>,
}
#[derive(Deserialize)]
pub(crate) struct Body {
    uid: u32,
    #[serde(deserialize_with = "bytes")]
    raw: Vec<u8>,
}

fn bytes<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
    STANDARD
        .decode(String::deserialize(deserializer)?)
        .map_err(serde::de::Error::custom)
}

#[derive(Deserialize)]
pub(crate) struct Update {
    pub epoch: u32,
    #[serde(default)]
    pub label_policy: Option<super::labels::Policy>,
    #[serde(default)]
    pub gmail: std::collections::BTreeMap<u32, super::labels::Gmail>,
    pub count: u32,
    older: bool,
    pub page_uids: Vec<u32>,
    pub checkpoint: Option<u32>,
    pub catch_up: Option<u32>,
    flags: HashMap<u32, Vec<String>>,
    deleted: Vec<u32>,
    headers: Vec<Header>,
    bodies: Vec<Body>,
}

/// Read-only server search snapshots carry no checkpoint or deletion claims.
#[derive(Deserialize)]
pub(crate) struct SearchBatch {
    pub epoch: u32,
    pub count: u32,
    pub matched: usize,
    pub truncated: usize,
    headers: Vec<Header>,
}

impl Update {
    pub(crate) fn preserve_history_cursor(&mut self) {
        self.older = true;
    }
    pub(crate) fn body_count(&self) -> usize {
        self.bodies.len()
    }
}

pub(crate) struct CachedItem {
    pub local_id: String,
    pub uid: u32,
    pub raw: Vec<u8>,
    pub complete: bool,
    pub flags: Vec<String>,
}

pub(crate) struct CachedPage {
    pub epoch: u32,
    pub count: u32,
    pub items: Vec<CachedItem>,
    pub older_local: bool,
    pub older_remote: bool,
}

#[derive(Default, Serialize)]
pub(crate) struct Known {
    pub epoch: Option<u32>,
    pub checkpoint: Option<u32>,
    pub known: Vec<u32>,
    pub bodies: Vec<u32>,
    pub object_versions: HashMap<u32, String>,
}

impl Store {
    pub(crate) fn catalogs(&self, account: &str) -> Result<Vec<Folder>> {
        self.db
            .prepare(
                "SELECT folder, delimiter, selectable, flags, subscribed, gmail_all_mail FROM imap_mailboxes
            WHERE account=? ORDER BY folder <> 'INBOX', folder",
            )?
            .query_map([account], |r| {
                let flags: String = r.get(3)?;
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, flags, r.get(4)?, r.get(5)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .map(|(name, delimiter, selectable, flags, subscribed, gmail_all_mail)| {
                Ok(Folder {
                    name,
                    delimiter,
                    selectable,
                    subscribed,
                    gmail_all_mail,
                    flags: serde_json::from_str(&flags)?,
                })
            })
            .collect::<Result<_>>()
    }

    pub(crate) fn replace_catalog(&mut self, account: &str, folders: &[Folder]) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let active: HashSet<&str> = folders
            .iter()
            .filter(|f| f.selectable)
            .map(|f| f.name.as_str())
            .collect();
        let synced = tx
            .prepare("SELECT folder FROM imap_folders WHERE account=?")?
            .query_map([account], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for name in synced {
            if !active.contains(name.as_str()) {
                tx.execute(
                    "DELETE FROM imap_folders WHERE account=? AND folder=?",
                    params![account, name],
                )?;
            }
        }
        tx.execute("DELETE FROM imap_mailboxes WHERE account=?", [account])?;
        for f in folders {
            let name = normalized_folder(account, &f.name)?;
            tx.execute(
                "INSERT INTO imap_mailboxes(account,folder,delimiter,selectable,flags,subscribed,gmail_all_mail) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![
                    account,
                    name,
                    f.delimiter,
                    f.selectable,
                    serde_json::to_string(&f.flags)?,
                    f.subscribed,
                    f.gmail_all_mail
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn known(&self, account: &str, folder: &str) -> Result<Known> {
        let folder = normalized_folder(account, folder)?;
        let tx = self.db.unchecked_transaction()?;
        let metadata = tx.query_row(
            "SELECT uid_validity,synced_through_uid FROM imap_folders WHERE account=? AND folder=?",
            params![account,folder], |r| Ok((r.get::<_,u32>(0)?,r.get::<_,Option<u32>>(1)?))
        ).optional()?;
        let mut result = Known {
            epoch: metadata.map(|(epoch, _)| epoch),
            checkpoint: metadata.and_then(|(_, checkpoint)| checkpoint),
            ..Known::default()
        };
        let mut q = tx.prepare(
            "SELECT h.uid, m.uid IS NOT NULL, v.revision FROM imap_headers h LEFT JOIN imap_messages m
            USING(account,folder,uid_validity,uid) LEFT JOIN imap_object_versions v USING(account,folder,uid_validity,uid)
            WHERE h.account=? AND h.folder=? ORDER BY h.uid",
        )?;
        for row in q.query_map(params![account, folder], |r| {
            Ok((
                r.get::<_, u32>(0)?,
                r.get::<_, bool>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })? {
            let (uid, complete, revision) = row?;
            result.known.push(uid);
            if let Some(revision) = revision {
                result.object_versions.insert(uid, revision);
            }
            if complete {
                result.bodies.push(uid);
            }
        }
        drop(q);
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn apply_update(
        &mut self,
        account: &str,
        folder: &str,
        update: &Update,
    ) -> Result<()> {
        self.commit_update(account, folder, update, false, None)
    }

    pub(crate) fn save_search_batch(
        &mut self,
        account: &str,
        folder: &str,
        batch: SearchBatch,
    ) -> Result<Vec<u32>> {
        let uids = batch.headers.iter().map(|h| h.uid).collect();
        let update = Update {
            epoch: batch.epoch,
            count: batch.count,
            headers: batch.headers,
            older: true,
            page_uids: Vec::new(),
            checkpoint: None,
            catch_up: None,
            deleted: Vec::new(),
            bodies: Vec::new(),
            flags: HashMap::new(),
            label_policy: None,
            gmail: Default::default(),
        };
        self.commit_update(account, folder, &update, true, None)?;
        Ok(uids)
    }

    pub(crate) fn receive_update(
        &mut self,
        account: &str,
        folder: &str,
        update: &Update,
        after: Option<u32>,
    ) -> Result<()> {
        self.commit_update(account, folder, update, false, after)
    }

    fn commit_update(
        &mut self,
        account: &str,
        folder: &str,
        update: &Update,
        sparse: bool,
        arrivals_after: Option<u32>,
    ) -> Result<()> {
        let folder = normalized_folder(account, folder)?;
        ensure!(update.epoch != 0, "Missing IMAP UIDVALIDITY");
        let epoch = update.epoch;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM imap_folders WHERE account=? AND folder=? AND uid_validity<>?",
            params![account, folder, epoch],
        )?;
        tx.execute(
            "INSERT INTO imap_folders(account,folder,uid_validity,server_count) VALUES (?,?,?,?)
            ON CONFLICT(account,folder) DO UPDATE SET server_count=excluded.server_count",
            params![account, folder, epoch, update.count],
        )?;
        tx.execute("INSERT INTO imap_mailboxes(account,folder,delimiter,selectable,flags) VALUES(?,?,NULL,1,'[]') ON CONFLICT(account,folder) DO NOTHING", params![account,folder])?;
        if update.count == 0 {
            tx.execute(
                "DELETE FROM imap_headers WHERE account=? AND folder=?",
                params![account, folder],
            )?;
            tx.execute(
                "DELETE FROM imap_messages WHERE account=? AND folder=?",
                params![account, folder],
            )?;
            tx.execute(
                "UPDATE imap_folders SET earliest_uid=NULL WHERE account=? AND folder=?",
                params![account, folder],
            )?;
        }
        for uid in &update.deleted {
            tx.execute("DELETE FROM imap_messages WHERE account=? AND folder=? AND uid_validity=? AND uid=?",
                params![account, folder, epoch, uid])?;
            tx.execute("DELETE FROM imap_headers WHERE account=? AND folder=? AND uid_validity=? AND uid=?",
                params![account, folder, epoch, uid])?;
        }
        for (uid, flags) in &update.flags {
            let flags = serde_json::to_string(flags)?;
            tx.execute("UPDATE imap_headers SET flags=?5 WHERE account=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4 AND flags<>?5",
                params![account, folder, epoch, uid, flags])?;
        }
        for header in &update.headers {
            let isolated = sparse && !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM imap_headers WHERE account=? AND folder=? AND uid_validity=? AND uid=?)",
                params![account,folder,epoch,header.uid], |r| r.get::<_,bool>(0))?;
            tx.execute("INSERT INTO imap_headers VALUES(?,?,?,?,?,?,?) ON CONFLICT(account,folder,uid_validity,uid)
                DO UPDATE SET header=excluded.header, size=excluded.size, flags=excluded.flags",
                params![account, folder, epoch, header.uid, header.header, header.size, serde_json::to_string(&header.flags)?])?;
            if let Some(object) = &header.object_identity {
                tx.execute("UPDATE imap_memberships SET local_id=?5 WHERE account=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4 AND local_id<>?5",
                    params![account,folder,epoch,header.uid,object])?;
            }
            if let Some(revision) = &header.object_revision {
                let changed = tx.execute(
                    "INSERT INTO imap_object_versions VALUES(?,?,?,?,?) ON CONFLICT(account,folder,uid_validity,uid)
                     DO UPDATE SET revision=excluded.revision WHERE revision<>excluded.revision",
                    params![account, folder, epoch, header.uid, revision],
                )?;
                if changed != 0 {
                    let location = params![account, folder, epoch, header.uid];
                    tx.execute("DELETE FROM imap_messages WHERE account=? AND folder=? AND uid_validity=? AND uid=?", location)?;
                    tx.execute("DELETE FROM imap_download_cost WHERE account=? AND folder=? AND uid_validity=? AND uid=?", location)?;
                    tx.execute("UPDATE imap_download_scans SET through_uid=?4-1 WHERE account=?1 AND folder=?2 AND uid_validity=?3 AND through_uid>=?4", location)?;
                }
            }
            if isolated {
                tx.execute(
                    "INSERT INTO imap_search_sparse VALUES(?,?,?,?)",
                    params![account, folder, epoch, header.uid],
                )?;
            }
        }
        for uid in &update.page_uids {
            tx.execute("DELETE FROM imap_search_sparse WHERE account=? AND folder=? AND uid_validity=? AND uid=?",
                params![account,folder,epoch,uid])?;
        }
        super::labels::ingest(
            &tx,
            account,
            folder,
            epoch,
            update.label_policy.as_ref(),
            &update.gmail,
        )?;
        for body in &update.bodies {
            tx.execute("INSERT INTO imap_messages VALUES(?,?,?,?,?) ON CONFLICT(account,folder,uid_validity,uid)
                DO UPDATE SET raw=excluded.raw WHERE imap_messages.raw<>excluded.raw", params![account,folder,epoch,body.uid,body.raw])?;
        }
        if !update.older {
            // An empty historical request also proves that no remote UID precedes its cursor.
            // This matters when another client has removed the old end of the mailbox.
            tx.execute(
                "UPDATE imap_folders SET earliest_uid=COALESCE(?3,(
                    SELECT min(uid) FROM imap_headers WHERE account=?1 AND folder=?2
                 )) WHERE account=?1 AND folder=?2",
                params![account, folder, update.page_uids.iter().min()],
            )?;
        }
        if let Some(checkpoint) = update.checkpoint {
            tx.execute(
                "UPDATE imap_folders SET synced_through_uid=? WHERE account=? AND folder=?",
                params![checkpoint, account, folder],
            )?;
        }
        if let Some(after) = arrivals_after
            && folder == "INBOX"
        {
            super::rules::incoming(&tx, account, epoch, after, &update.page_uids)?;
            super::junk::incoming(&tx, account, epoch, after, &update.page_uids)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn cached_page(
        &self,
        account: &str,
        folder: &str,
        before: Option<u32>,
        limit: usize,
    ) -> Result<Option<CachedPage>> {
        let folder = normalized_folder(account, folder)?;
        let upper = before.map_or(i64::from(u32::MAX) + 1, i64::from);
        let tx = self.db.unchecked_transaction()?;
        let meta = tx.query_row("SELECT uid_validity,server_count,earliest_uid FROM imap_folders WHERE account=? AND folder=?",
            params![account, folder], |r| Ok((r.get::<_,u32>(0)?,r.get::<_,u32>(1)?,r.get::<_,Option<u32>>(2)?))).optional()?;
        let Some((epoch, count, earliest)) = meta else {
            return Ok(None);
        };
        let items = tx.prepare("SELECT h.uid,COALESCE(m.raw,h.header), m.uid IS NOT NULL,h.flags,i.local_id FROM imap_effective_headers h
            JOIN imap_memberships i USING(account,folder,uid_validity,uid)
            LEFT JOIN imap_messages m USING(account,folder,uid_validity,uid) WHERE h.account=? AND h.folder=?
            AND h.uid < ? ORDER BY h.uid DESC LIMIT ?")?.query_map(params![account,folder,upper,i64::try_from(limit)?.checked_add(1).context("Invalid page size")?], |r| {
            Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?))
        })?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut items = items
            .into_iter()
            .map(|(uid, raw, complete, flags, local_id)| {
                Ok(CachedItem {
                    local_id,
                    uid,
                    raw,
                    complete,
                    flags: serde_json::from_str(&flags)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let older_local = items.len() > limit;
        items.truncate(limit);
        let older_remote = items
            .last()
            .is_some_and(|last| earliest.is_none_or(|first| last.uid > first))
            && count as usize > items.len();
        tx.commit()?;
        Ok(Some(CachedPage {
            epoch,
            count,
            items,
            older_local,
            older_remote,
        }))
    }

    pub(crate) fn raw_body(
        &self,
        account: &str,
        folder: &str,
        epoch: u32,
        uid: u32,
    ) -> Result<Option<Vec<u8>>> {
        Ok(self.db.query_row("SELECT raw FROM imap_messages WHERE account=? AND folder=? AND uid_validity=? AND uid=?",
            params![account,normalized_folder(account,folder)?,epoch,uid], |r|r.get(0)).optional()?)
    }

    pub(crate) fn object_revision(
        &self,
        account: &str,
        folder: &str,
        epoch: u32,
        uid: u32,
    ) -> Result<Option<String>> {
        Ok(self.db.query_row("SELECT revision FROM imap_object_versions WHERE account=? AND folder=? AND uid_validity=? AND uid=?",
            params![account,normalized_folder(account,folder)?,epoch,uid], |r| r.get(0)).optional()?)
    }

    pub(crate) fn save_body(
        &mut self,
        account: &str,
        folder: &str,
        epoch: u32,
        uid: u32,
        raw: &[u8],
    ) -> Result<()> {
        let changed=self.db.execute("INSERT INTO imap_messages(account,folder,uid_validity,uid,raw)
            SELECT account,folder,uid_validity,uid,?5 FROM imap_headers WHERE account=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4
            ON CONFLICT(account,folder,uid_validity,uid) DO UPDATE SET raw=excluded.raw", params![account,normalized_folder(account,folder)?,epoch,uid,raw])?;
        ensure!(changed == 1, "Message or mailbox generation has changed");
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn containing_history(
        &self,
        account: &str,
        folder: &str,
        epoch: u32,
        uid: u32,
        page_size: usize,
    ) -> Result<Vec<Option<u32>>> {
        let folder = normalized_folder(account, folder)?;
        let page_size = i64::try_from(page_size)?;
        ensure!(page_size > 0, "Invalid mailbox page size");
        let tx = self.db.unchecked_transaction()?;
        let present: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM imap_headers WHERE account=? AND folder=? AND uid_validity=? AND uid=?)",
            params![account, folder, epoch, uid], |row| row.get(0),
        )?;
        ensure!(
            present,
            "The cached message or mailbox generation has changed"
        );
        let mut history = vec![None];
        // Collect only page boundaries. Newer can then go back one page at a time even
        // when the search opened a result several pages into a cached folder.
        let boundaries = tx
            .prepare(
                "SELECT uid FROM (SELECT uid, row_number() OVER (ORDER BY uid DESC) AS position
             FROM imap_headers WHERE account=?1 AND folder=?2 AND uid_validity=?3 AND uid>?4)
             WHERE position % ?5 = 0 ORDER BY position",
            )?
            .query_map(params![account, folder, epoch, uid, page_size], |row| {
                row.get(0)
            })?
            .collect::<rusqlite::Result<Vec<u32>>>()?;
        history.extend(boundaries.into_iter().map(Some));
        tx.commit()?;
        Ok(history)
    }
}
