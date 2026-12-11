//! Download rules and costs apply only to remote IMAP originals.
use super::{Store, evict::retained_headers, normalized_folder};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, hash_map::Entry};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(crate) struct Policy {
    /// None keeps the normal latest-page prefetch, zero means all dates.
    pub days: Option<u16>,
    pub prefetch: bool,
    pub body_budget: Option<i64>,
    pub attachment_budget: Option<i64>,
    pub pin: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            days: None,
            prefetch: true,
            body_budget: None,
            attachment_budget: None,
            pin: false,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Settings {
    pub account: Policy,
    pub effective: Policy,
    pub overridden: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Candidate {
    pub folder: String,
    pub epoch: u32,
    pub uid: u32,
    body: i64,
    attachment: i64,
}

#[derive(Clone, Default, Serialize)]
pub(crate) struct Usage {
    pub messages: usize,
    pub body: i64,
    pub attachment: i64,
}

impl Usage {
    fn add(&mut self, item: &Candidate) {
        self.messages += 1;
        self.body += item.body;
        self.attachment += item.attachment;
    }

    fn remove(&mut self, item: &Candidate) {
        self.messages -= 1;
        self.body -= item.body;
        self.attachment -= item.attachment;
    }

    fn over(&self, rule: &Policy, item: &Candidate) -> bool {
        (item.body > 0 && rule.body_budget.is_some_and(|budget| self.body > budget))
            || (item.attachment > 0
                && rule
                    .attachment_budget
                    .is_some_and(|budget| self.attachment > budget))
    }
}

fn scope<'a>(account: &str, folder: &'a str) -> Result<&'a str> {
    ensure!(!account.is_empty(), "Missing account");
    if folder.is_empty() {
        Ok(folder)
    } else {
        normalized_folder(account, folder)
    }
}

impl Store {
    pub(crate) fn download_scan_position(
        &self,
        account: &str,
        folder: &str,
    ) -> Result<Option<(u32, u32)>> {
        Ok(self.db.query_row("SELECT f.uid_validity,coalesce(s.through_uid,0) FROM imap_folders f LEFT JOIN imap_download_scans s
            USING(account,folder,uid_validity) WHERE f.account=? AND f.folder=?", params![account,folder], |r|Ok((r.get(0)?,r.get(1)?))).optional()?)
    }
    pub(crate) fn finish_download_scan(
        &mut self,
        account: &str,
        folder: &str,
        epoch: u32,
        through: u32,
    ) -> Result<()> {
        self.db.execute("INSERT INTO imap_download_scans VALUES(?,?,?,?) ON CONFLICT(account,folder,uid_validity)
            DO UPDATE SET through_uid=max(through_uid,excluded.through_uid)",params![account,folder,epoch,through])?;
        Ok(())
    }
    pub(crate) fn has_budgets(&self, account: &str) -> Result<bool> {
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM imap_download_policy WHERE account=? AND (body_budget IS NOT NULL OR attachment_budget IS NOT NULL))",[account], |r|r.get(0))?)
    }

    fn own_rule(&self, account: &str, folder: &str) -> Result<Option<Policy>> {
        Ok(self.db.query_row("SELECT days,prefetch,body_budget,attachment_budget,pin FROM imap_download_policy WHERE account=? AND folder=?",params![account,scope(account,folder)?], |r| {
            let days:i32=r.get(0)?;
            Ok(Policy{days:u16::try_from(days).ok(), prefetch:r.get(1)?,body_budget:r.get(2)?,attachment_budget:r.get(3)?,pin:r.get(4)?})
        }).optional()?)
    }

    pub(crate) fn download_settings(&self, account: &str, folder: &str) -> Result<Settings> {
        let global = self.own_rule(account, "")?.unwrap_or_default();
        let local = if folder.is_empty() {
            None
        } else {
            self.own_rule(account, folder)?
        };
        Ok(Settings {
            overridden: local.is_some(),
            effective: local.unwrap_or_else(|| global.clone()),
            account: global,
        })
    }

    pub(crate) fn set_download_rule(
        &mut self,
        account: &str,
        folder: &str,
        rule: Option<&Policy>,
    ) -> Result<()> {
        let folder = scope(account, folder)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(rule) = rule {
            ensure!(!rule.pin || !folder.is_empty(), "Pin individual folders");
            ensure!(
                rule.body_budget.is_none_or(|v| v >= 0)
                    && rule.attachment_budget.is_none_or(|v| v >= 0),
                "Cache budgets must be non-negative"
            );
            tx.execute(
                "INSERT OR REPLACE INTO imap_download_policy VALUES(?,?,?,?,?,?,?)",
                params![
                    account,
                    folder,
                    rule.days.map_or(-1, i32::from),
                    rule.prefetch,
                    rule.body_budget,
                    rule.attachment_budget,
                    rule.pin
                ],
            )?;
        } else {
            tx.execute(
                "DELETE FROM imap_download_policy WHERE account=? AND folder=?",
                params![account, folder],
            )?;
        }
        tx.execute(
            "DELETE FROM imap_download_scans WHERE account=?1 AND (?2='' OR folder=?2)",
            params![account, folder],
        )?;
        // A changed policy can admit older messages that an earlier quota excluded.
        tx.execute(
            "UPDATE imap_download_cost SET evicted=0 WHERE account=?1 AND (?2='' OR folder=?2)",
            params![account, folder],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn pinned_folders(&self, account: &str) -> Result<Vec<String>> {
        Ok(self
            .db
            .prepare(
                "SELECT folder FROM imap_download_policy WHERE account=? AND pin=1 ORDER BY folder",
            )?
            .query_map([account], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn skipped_uids(
        &self,
        account: &str,
        folder: &str,
        epoch: Option<u32>,
        before: Option<u32>,
    ) -> Result<Vec<u32>> {
        Ok(self.db.prepare("SELECT h.uid FROM imap_headers h LEFT JOIN imap_messages m USING(account,folder,uid_validity,uid)
            LEFT JOIN imap_download_cost c USING(account,folder,uid_validity,uid) WHERE h.account=?1 AND h.folder=?2 AND h.uid_validity=?3 AND (?4 IS NULL OR h.uid<?4)
            AND (m.uid IS NOT NULL OR c.evicted=1) ORDER BY h.uid DESC LIMIT 20")?.query_map(params![account,folder,epoch,before],|r|r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    fn measure(&mut self, account: &str) -> Result<()> {
        loop {
            let ids=self.db.prepare("SELECT m.folder,m.uid_validity,m.uid FROM imap_messages m LEFT JOIN imap_download_cost c USING(account,folder,uid_validity,uid)
            WHERE m.account=? AND c.uid IS NULL LIMIT 32")?.query_map([account],|r|Ok((r.get::<_,String>(0)?,r.get::<_,u32>(1)?,r.get::<_,u32>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            if ids.is_empty() {
                break;
            }
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            for (folder, epoch, uid) in ids {
                let raw:Option<Vec<u8>>=tx.query_row("SELECT raw FROM imap_messages WHERE account=? AND folder=? AND uid_validity=? AND uid=?",params![account,folder,epoch,uid],|r|r.get(0)).optional()?;
                if let Some(raw) = raw {
                    let attachment = crate::entities::message::x::inbox::mime::parse(&raw)
                        .map(|m| crate::entities::message::x::inbox::wire_bytes(&m.root))
                        .unwrap_or(0);
                    tx.execute(
                        "INSERT OR IGNORE INTO imap_download_cost VALUES(?,?,?,?,?,?,0)",
                        params![
                            account,
                            folder,
                            epoch,
                            uid,
                            i64::try_from(raw.len() - attachment)?,
                            i64::try_from(attachment)?
                        ],
                    )?;
                }
            }
            tx.commit()?;
        }
        Ok(())
    }

    fn costs(&mut self, account: &str) -> Result<Vec<Candidate>> {
        self.measure(account)?;
        Ok(self.db.prepare("SELECT c.folder,c.uid_validity,c.uid,c.body,c.attachment FROM imap_download_cost c JOIN imap_messages USING(account,folder,uid_validity,uid) WHERE c.account=? ORDER BY c.uid,c.folder")?
            .query_map([account],|r|Ok(Candidate{folder:r.get(0)?,epoch:r.get(1)?,uid:r.get(2)?,body:r.get(3)?,attachment:r.get(4)?}))?.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn download_usage(&mut self, account: &str, folder: &str) -> Result<Usage> {
        let folder = scope(account, folder)?;
        let mut usage = Usage::default();
        for item in self.costs(account)? {
            if folder.is_empty() || folder == item.folder {
                usage.add(&item);
            }
        }
        Ok(usage)
    }

    pub(crate) fn eviction_candidates(&mut self, account: &str) -> Result<Vec<Candidate>> {
        let items = self.costs(account)?;
        let global = self.download_settings(account, "")?.account;
        let mut total = Usage::default();
        let mut folders = HashMap::new();
        for item in &items {
            total.add(item);
            let bucket = match folders.entry(item.folder.clone()) {
                Entry::Occupied(saved) => saved.into_mut(),
                Entry::Vacant(slot) => slot.insert((
                    self.download_settings(account, &item.folder)?.effective,
                    Usage::default(),
                )),
            };
            bucket.1.add(item);
        }
        let mut victims = Vec::new();
        let mut remaining = Vec::new();
        for item in items {
            let (rule, usage) = folders
                .get_mut(&item.folder)
                .context("Missing measured folder")?;
            if rule.pin {
                continue;
            }
            if usage.over(rule, &item) {
                total.remove(&item);
                usage.remove(&item);
                victims.push(item);
            } else {
                remaining.push(item);
            }
        }
        for item in remaining {
            if total.over(&global, &item) {
                total.remove(&item);
                victims.push(item);
            }
        }
        Ok(victims)
    }

    /// Caller has rechecked the UID and generation online under the account lock.
    pub(crate) fn evict_confirmed(&mut self, account: &str, item: &Candidate) -> Result<bool> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let args = params![account, item.folder, item.epoch, item.uid];
        let value=tx.query_row("SELECT raw, header FROM imap_messages JOIN imap_headers USING(account,folder,uid_validity,uid) WHERE account=? AND folder=? AND uid_validity=? AND uid=?",args,|r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,Vec<u8>>(1)?))).optional()?;
        let Some((raw, header)) = value else {
            return Ok(false);
        };
        let header = retained_headers(&raw, &header)?;
        tx.execute("UPDATE imap_headers SET header=?5 WHERE account=?1 AND folder=?2 AND uid_validity=?3 AND uid=?4",params![account,item.folder,item.epoch,item.uid,header])?;
        tx.execute("UPDATE imap_download_cost SET evicted=1 WHERE account=? AND folder=? AND uid_validity=? AND uid=?",args)?;
        let changed = tx.execute(
            "DELETE FROM imap_messages WHERE account=? AND folder=? AND uid_validity=? AND uid=?",
            args,
        )?;
        tx.commit()?;
        Ok(changed != 0)
    }
}
