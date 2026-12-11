//! Folder-wide stable ordering over cached, decoded headers. Only the selected
//! page materializes MIME; protocol history remains a separate UID-based action.
use super::{
    Store,
    mailboxes::{CachedItem, CachedPage},
    normalized_folder,
};
use anyhow::{Context, Result, ensure};
use mailparse::{MailAddr, MailHeaderMap};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Column {
    #[default]
    Date,
    Subject,
    Sender,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Order {
    pub column: Column,
    pub descending: bool,
}
impl Default for Order {
    fn default() -> Self {
        Self {
            column: Column::Date,
            descending: true,
        }
    }
}
impl Order {
    fn key(self) -> &'static str {
        match self.column {
            Column::Date => "list_date",
            Column::Subject => "list_subject",
            Column::Sender => "list_sender",
        }
    }
    pub(crate) fn choose(self, column: Column) -> Self {
        Self {
            column,
            descending: if self.column == column {
                !self.descending
            } else {
                column == Column::Date
            },
        }
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Position {
    pub start: usize,
    pub anchor: Option<(u32, u32)>,
    pub require_anchor: bool,
}
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Range {
    pub start: usize,
    pub total: usize,
    pub remote_before: Option<u32>,
}
fn sender_key(from: &str) -> String {
    if let Ok(addresses) = mailparse::addrparse(from)
        && let [MailAddr::Single(s)] = &addresses[..]
    {
        return match s
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(name) => format!("{}\t{}", name.to_lowercase(), s.addr.to_lowercase()),
            None => s.addr.trim().to_lowercase(),
        };
    }
    from.trim().to_lowercase()
}
fn keys(raw: &[u8]) -> (String, String, i64) {
    let hdr = mailparse::parse_headers(raw)
        .map(|(h, _)| h)
        .unwrap_or_default();
    let subject = hdr
        .get_first_value("Subject")
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let sender = sender_key(&hdr.get_first_value("From").unwrap_or_default());
    let date = hdr
        .get_first_value("Date")
        .and_then(|d| mailparse::dateparse(&d).ok())
        .unwrap_or(i64::MIN);
    (subject, sender, date)
}
impl Store {
    fn index_list_headers(&mut self, account: &str, folder: &str) -> Result<()> {
        loop {
            let pending: bool = self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM imap_list_entries
                  WHERE account=? AND folder=? AND list_subject IS NULL)",
                params![account, folder],
                |row| row.get(0),
            )?;
            if !pending {
                return Ok(());
            }
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let batch = tx.prepare(
                "SELECT d.id, CASE WHEN length(h.header)>0 THEN h.header ELSE substr(m.raw,1,131072) END
                 FROM imap_list_entries d JOIN imap_headers h
                   ON (h.account,h.folder,h.uid_validity,h.uid)=(d.account,d.folder,d.epoch,d.uid)
                 LEFT JOIN imap_messages m
                   ON (m.account,m.folder,m.uid_validity,m.uid)=(d.account,d.folder,d.epoch,d.uid)
                 WHERE d.account=? AND d.folder=? AND d.list_subject IS NULL LIMIT 512",
            )?.query_map(params![account, folder], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, Option<Vec<u8>>>(1)?.unwrap_or_default()))
            })?.collect::<rusqlite::Result<Vec<_>>>()?;
            {
                let mut save = tx.prepare(
                    "UPDATE imap_list_entries SET list_subject=?,list_sender=?,list_date=? WHERE id=?",
                )?;
                for (id, raw) in batch {
                    let (subject, sender, date) = keys(&raw);
                    save.execute(params![subject, sender, date, id])?;
                }
            }
            tx.commit()?;
        }
    }

    pub(crate) fn ordered_page(
        &mut self,
        account: &str,
        folder: &str,
        order: Order,
        pos: Position,
        limit: usize,
    ) -> Result<Option<(CachedPage, Range)>> {
        ensure!(limit > 0, "Invalid page size");
        let folder = normalized_folder(account, folder)?;
        // If a writer invalidates more headers between preparation and this read
        // transaction, re-index them before answering from a consistent snapshot.
        loop {
            self.index_list_headers(account, folder)?;
            let tx = self.db.unchecked_transaction()?;
            let meta = tx.query_row(
                "SELECT uid_validity,server_count,earliest_uid FROM imap_folders WHERE account=? AND folder=?",
                params![account,folder],
                |row| Ok((row.get::<_,u32>(0)?, row.get::<_,u32>(1)?, row.get::<_,Option<u32>>(2)?)),
            ).optional()?;
            let Some((epoch, count, earliest)) = meta else {
                ensure!(!pos.require_anchor, "Mailbox no longer cached");
                return Ok(None);
            };
            let scope = params![account, folder, epoch];
            let pending: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM imap_list_entries
                  WHERE account=? AND folder=? AND epoch=? AND list_subject IS NULL)",
                scope,
                |row| row.get(0),
            )?;
            if pending {
                drop(tx);
                continue;
            }
            let cached_total = usize::try_from(tx.query_row(
                "SELECT COUNT(*) FROM imap_headers WHERE account=? AND folder=? AND uid_validity=?",
                scope,
                |r| r.get::<_, i64>(0),
            )?)?;
            let lowest: Option<u32> = tx.query_row(
                "SELECT MIN(h.uid) FROM imap_headers h LEFT JOIN imap_search_sparse s
                   USING(account,folder,uid_validity,uid) WHERE h.account=? AND h.folder=? AND h.uid_validity=? AND s.uid IS NULL",
                scope,
                |r| r.get(0),
            )?;
            let remote_before = lowest.or(Some(u32::MAX)).filter(|low| {
                cached_total < count as usize && earliest.is_none_or(|first| *low > first)
            });
            // An explicit search result can open its original during a snooze.
            let reveal = pos
                .anchor
                .filter(|(e, _)| pos.require_anchor && *e == epoch)
                .map(|(_, u)| u)
                .unwrap_or(0);
            let hidden:i64 = tx.query_row("SELECT count(*) FROM mail_snoozed WHERE account=?1 AND folder=?2 AND epoch=?3 AND uid<>?4",
                params![account,folder,epoch,reveal], |r| r.get(0))?;
            let total = cached_total.saturating_sub(usize::try_from(hidden)?);
            let visible = if hidden == 0 {
                String::new()
            } else {
                format!(
                    "AND uid NOT IN (SELECT uid FROM mail_snoozed WHERE account=?1 AND folder=?2 AND epoch=?3 AND uid<>{reveal})"
                )
            };
            let key = order.key();
            let cmp = if order.descending { ">" } else { "<" };
            let direction = if order.descending { "DESC" } else { "ASC" };
            let mut start = pos.start.min(total.saturating_sub(1)) / limit * limit;
            if let Some((expected, uid)) = pos.anchor {
                let exists = expected == epoch
                    && tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM imap_headers
                      WHERE account=? AND folder=? AND uid_validity=? AND uid=?)",
                        params![account, folder, epoch, uid],
                        |row| row.get::<_, bool>(0),
                    )?;
                ensure!(
                    exists || !pos.require_anchor,
                    "The cached message or mailbox generation has changed"
                );
                if expected != epoch {
                    start = 0;
                }
                if exists {
                    let sql = format!(
                        "SELECT COUNT(*) FROM imap_list_entries WHERE account=?1 AND folder=?2 AND epoch=?3 {visible} AND ({key},uid) {cmp}
                          (SELECT {key},uid FROM imap_list_entries WHERE account=?1 AND folder=?2 AND epoch=?3 AND uid=?4)"
                    );
                    let rank = usize::try_from(tx.query_row(
                        &sql,
                        params![account, folder, epoch, uid],
                        |r| r.get::<_, i64>(0),
                    )?)?;
                    start = rank / limit * limit;
                }
            }
            let sql = format!(
                "SELECT uid FROM imap_list_entries WHERE account=?1 AND folder=?2 AND epoch=?3 {visible}
                  ORDER BY {key} {direction},uid {direction} LIMIT ? OFFSET ?"
            );
            let uids = tx
                .prepare(&sql)?
                .query_map(
                    params![
                        account,
                        folder,
                        epoch,
                        i64::try_from(limit)?,
                        i64::try_from(start)?
                    ],
                    |r| r.get::<_, u32>(0),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut items = Vec::with_capacity(uids.len());
            {
                let mut lookup = tx.prepare(
                    "SELECT i.local_id,COALESCE(m.raw,h.header),m.uid IS NOT NULL,h.flags
                     FROM imap_effective_headers h JOIN imap_memberships i USING(account,folder,uid_validity,uid)
                     LEFT JOIN imap_messages m USING(account,folder,uid_validity,uid)
                     WHERE h.account=? AND h.folder=? AND h.uid_validity=? AND h.uid=?",
                )?;
                for uid in uids {
                    let (local_id, raw, complete, flags): (String, Vec<u8>, bool, String) = lookup
                        .query_row(params![account, folder, epoch, uid], |r| {
                            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                        })
                        .context("Missing cached message")?;
                    items.push(CachedItem {
                        local_id,
                        uid,
                        raw,
                        complete,
                        flags: serde_json::from_str(&flags)?,
                    });
                }
            }
            tx.commit()?;
            return Ok(Some((
                CachedPage {
                    epoch,
                    count,
                    items,
                    older_local: start.saturating_add(limit) < total,
                    older_remote: remote_before.is_some(),
                },
                Range {
                    start,
                    total,
                    remote_before,
                },
            )));
        }
    }
}

#[cfg(test)]
mod tests;
