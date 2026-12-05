//! Offline full-text search over decoded MIME. Message identity stays in the mailbox database
//! so a deletion or UIDVALIDITY change invalidates search results in the same transaction.
use anyhow::{Result, ensure};
use mailparse::MailHeaderMap;
use rusqlite::{TransactionBehavior, functions::FunctionFlags, named_params, params};
use serde::{Deserialize, Serialize};

use super::Store;
use crate::entities::message::x::inbox::{Document, decoded_body, mime};

mod coverage;
mod criteria;
pub(crate) use coverage::Coverage;
pub(crate) use criteria::Criteria;

const INDEX_BATCH: usize = 12;

#[derive(Clone, Debug, Default)]
pub(crate) struct Scope {
    /// None includes retained caches. A present, empty list matches no accounts.
    pub accounts: Option<Vec<String>>,
    pub folder: Option<String>,
    pub filters: Filters,
    pub list: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Filters {
    pub sender: String,
    pub recipient: String,
    pub subject: String,
    pub since: Option<i64>,
    pub before: Option<i64>,
    pub unread: bool,
    pub attachments: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ServerKeys {
    pub account: String,
    pub folder: String,
    pub epoch: u32,
    pub uids: Vec<u32>,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Hit {
    pub account: String,
    pub folder: String,
    pub uid_validity: u32,
    pub uid: u32,
    pub sender: String,
    pub subject: String,
    pub excerpt: String,
    pub labels: Vec<super::labels::Tag>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub server_match: bool,
    pub body_cached: bool,
    pub unread: bool,
    pub sent_at: Option<i64>,
    pub has_attachment: Option<bool>,
}

#[derive(Clone, Copy)]
pub(crate) struct Progress {
    pub done: usize,
    pub pending: usize,
}

struct Fields {
    recipients: String,
    attachment: bool,
    sender: String,
    subject: String,
    text: String,
    sent_at: Option<i64>,
}

fn fields(raw: &[u8]) -> Fields {
    let decoded = mime::parse(raw).ok().map(|p| p.root);
    let get = |name| decoded.as_ref()?.headers.get_first_value(name);
    let text = decoded.as_ref().and_then(|mail| {
        decoded_body(mail, "text/plain", &mut Vec::new())
            .map(|(_, text)| text)
            .or_else(|| {
                let html = decoded_body(mail, "text/html", &mut Vec::new())?.1;
                Some(Document::parse(&html).plain())
            })
    });
    Fields {
        recipients: decoded
            .as_ref()
            .map(|mail| {
                ["To", "Cc", "Bcc"]
                    .into_iter()
                    .flat_map(|name| mail.headers.get_all_values(name))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default(),
        attachment: decoded
            .as_ref()
            .is_some_and(crate::entities::message::x::inbox::has_file),
        sender: get("From").unwrap_or_default(),
        subject: get("Subject").unwrap_or_default(),
        sent_at: get("Date").and_then(|s| mailparse::dateparse(&s).ok()),
        text: text.unwrap_or_default(),
    }
}

// Build excerpts on decoded Unicode text; matching and display may use different case.
fn excerpt(body: &str, query: &str) -> String {
    let location = body.find(query).or_else(|| {
        let folded = body.to_lowercase();
        let offset = folded.find(&query.to_lowercase())?;
        let mut folded_bytes = 0;
        for (i, c) in body.char_indices() {
            if folded_bytes >= offset {
                return Some(i);
            }
            folded_bytes += c.to_lowercase().map(char::len_utf8).sum::<usize>();
        }
        None
    });
    let start = location.map_or(0, |at| {
        body[..at]
            .char_indices()
            .rev()
            .nth(23)
            .map_or(0, |(i, _)| i)
    });
    let mut line = body[start..].chars();
    let snippet: String = line.by_ref().take(112).collect();
    let mut snippet = snippet.split_whitespace().collect::<Vec<_>>().join(" ");
    if start > 0 {
        snippet.insert(0, '…');
    }
    if line.next().is_some() {
        snippet.push('…');
    }
    snippet
}

impl Store {
    pub(crate) fn find(
        &mut self,
        query: &str,
        scope: &Scope,
        limit: usize,
        offset: usize,
        rebuild: bool,
        progress: impl FnMut(Progress) -> bool,
    ) -> Result<Vec<Hit>> {
        if !self.index_search(scope, rebuild, progress)? {
            return Ok(Vec::new());
        }
        self.search(scope, query, limit, offset)
    }

    fn prepare_search(&mut self) -> Result<()> {
        if self.db.table_exists(None, "mail_search_properties")? {
            return Ok(());
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !tx.table_exists(None, "mail_search_keys")? {
            tx.execute_batch(include_str!("search.sql"))?;
        }
        if !tx.table_exists(None, "mail_search_properties")? {
            tx.execute_batch(include_str!("search/properties.sql"))?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Process pending MIME in short transactions. A cancellation leaves all committed batches
    /// usable on the next invocation. No pending body is fetched from the network here.
    pub(crate) fn index_search(
        &mut self,
        scope: &Scope,
        rebuild: bool,
        mut progress: impl FnMut(Progress) -> bool,
    ) -> Result<bool> {
        self.prepare_search()?;
        let filter = "(:accounts IS NULL OR account IN (SELECT value FROM json_each(:accounts))) AND (:folder IS NULL OR folder = :folder)";
        let accounts = scope
            .accounts
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let args = named_params! { ":accounts": accounts, ":folder": scope.folder };
        if rebuild {
            self.db.execute(
                &format!("UPDATE mail_search_keys SET indexed = 0 WHERE indexed = 1 AND {filter}"),
                args,
            )?;
        }
        let pending = usize::try_from(self.db.query_row(
            &format!("SELECT count(*) FROM mail_search_keys WHERE indexed = 0 AND {filter}"),
            args,
            |r| r.get::<_, i64>(0),
        )?)?;
        let mut done = 0;
        loop {
            if !progress(Progress { done, pending }) {
                return Ok(false);
            }
            if pending == 0 {
                return Ok(true);
            }
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let batch: Vec<i64> = tx.prepare_cached(&format!(
                "SELECT id FROM mail_search_keys WHERE indexed = 0 AND {filter} ORDER BY id LIMIT {INDEX_BATCH}"
            ))?.query_map(args, |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            if batch.is_empty() {
                return Ok(true);
            }
            {
                let mut raw = tx.prepare_cached("SELECT coalesce(m.raw,h.header),m.uid IS NOT NULL FROM mail_search_keys k
                    LEFT JOIN imap_messages m USING(account,folder,uid_validity,uid)
                    LEFT JOIN imap_headers h USING(account,folder,uid_validity,uid) WHERE k.id = ?1")?;
                let mut insert = tx.prepare_cached(
                    "INSERT INTO mail_search_text(rowid,sender,subject,body) VALUES (?1,?2,?3,?4)",
                )?;
                let mut finish = tx.prepare_cached(
                    "UPDATE mail_search_keys SET indexed = 1,sent_at = ?2 WHERE id = ?1",
                )?;
                let mut properties = tx.prepare_cached("INSERT INTO mail_search_properties(id,recipients,attachment)
                    VALUES(?1,?2,?3) ON CONFLICT(id) DO UPDATE SET recipients=excluded.recipients,attachment=excluded.attachment")?;
                for id in &batch {
                    let (document, complete) = raw.query_row([id], |r| {
                        Ok((fields(r.get_ref(0)?.as_blob()?), r.get::<_, bool>(1)?))
                    })?;
                    let attachment =
                        (complete || document.attachment).then_some(document.attachment);
                    properties.execute(params![id, document.recipients, attachment])?;
                    insert.execute(params![
                        id,
                        document.sender,
                        document.subject,
                        document.text
                    ])?;
                    finish.execute(params![id, document.sent_at])?;
                }
            }
            tx.commit()?;
            done += batch.len();
        }
    }

    pub(crate) fn inbox_unread(&self, accounts: &[String]) -> Result<u64> {
        let count: i64 = self.db.query_row(
            "SELECT count(*) FROM imap_effective_headers h WHERE h.folder='INBOX' AND NOT EXISTS(SELECT 1 FROM mail_snoozed r WHERE (r.account,r.folder,r.epoch,r.uid)=(h.account,h.folder,h.uid_validity,h.uid))
            AND h.account IN (SELECT value FROM json_each(?1)) AND NOT EXISTS
                (SELECT 1 FROM json_each(h.flags) WHERE lower(value)='\\seen')",
            [serde_json::to_string(accounts)?],
            |row| row.get(0),
        )?;
        Ok(count.try_into()?)
    }

    pub(crate) fn search(
        &self,
        scope: &Scope,
        query: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Hit>> {
        self.search_with_server(scope, query, limit, offset, &[])
    }

    pub(crate) fn search_with_server(
        &self,
        scope: &Scope,
        query: &str,
        limit: usize,
        offset: usize,
        remote: &[ServerKeys],
    ) -> Result<Vec<Hit>> {
        let query = query.trim();
        ensure!(
            (!query.is_empty() || scope.list || scope.filters != Filters::default())
                && !query.contains('\0'),
            "Enter a search phrase"
        );
        ensure!(
            (1..=201).contains(&limit),
            "Search page size must be between 1 and 201"
        );
        let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
        self.db
            .create_scalar_function("mail_contains", 2, flags, |ctx| {
                let input = ctx.get_raw(0).as_str()?;
                let needle = ctx.get_raw(1).as_str()?;
                Ok(input.contains(needle) || input.to_lowercase().contains(needle))
            })?;
        self.db
            .create_scalar_function("mail_excerpt", 2, flags, |ctx| {
                Ok(excerpt(ctx.get_raw(0).as_str()?, ctx.get_raw(1).as_str()?))
            })?;
        // FTS5 trigram MATCH accepts phrases of three or more code points. For one or two
        // characters (e.g. 报销) search the decoded fields directly, never the encoded EML.
        let (predicate, pattern) = if query.is_empty() {
            (":pattern = ''", String::new())
        } else if query.chars().count() >= 3 {
            (
                "mail_search_text MATCH :pattern",
                format!("\"{}\"", query.replace('"', "\"\"")),
            )
        } else if !query.chars().any(|c| c.is_uppercase() || c.is_lowercase()) {
            (
                "(instr(sender,:pattern) OR instr(subject,:pattern) OR instr(body,:pattern))",
                query.to_owned(),
            )
        } else {
            (
                "(mail_contains(sender, :pattern) OR mail_contains(subject, :pattern) OR mail_contains(body, :pattern))",
                query.to_lowercase(),
            )
        };
        let accounts = scope
            .accounts
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let predicate = if remote.is_empty() {
            predicate.to_owned()
        } else {
            format!(
                "k.id IN (SELECT rowid FROM mail_search_text WHERE {predicate} UNION ALL SELECT id FROM remote)"
            )
        };
        let f = &scope.filters;
        let mut stmt = self.db.prepare(&format!(
            "WITH remote(id) AS MATERIALIZED (
                SELECT rk.id FROM json_each(:remote) f JOIN json_each(f.value,'$.uids') u
                JOIN mail_search_keys rk ON rk.account=json_extract(f.value,'$.account') AND rk.folder=json_extract(f.value,'$.folder')
                  AND rk.uid_validity=json_extract(f.value,'$.epoch') AND rk.uid=u.value
             ) SELECT k.account, k.folder, k.uid_validity, k.uid, sender, subject, mail_excerpt(body,:phrase),
                EXISTS (SELECT 1 FROM imap_messages m WHERE (m.account,m.folder,m.uid_validity,m.uid) = (k.account,k.folder,k.uid_validity,k.uid)),
                NOT EXISTS(SELECT 1 FROM json_each(h.flags) WHERE lower(value)='\\seen') AS is_unread, k.sent_at, props.attachment, k.id IN remote
             FROM mail_search_keys k JOIN mail_search_text ON mail_search_text.rowid = k.id
             JOIN mail_search_properties props ON props.id=k.id
             LEFT JOIN imap_effective_headers h USING(account,folder,uid_validity,uid)
             WHERE k.indexed=1 AND (:accounts IS NULL OR k.account IN (SELECT value FROM json_each(:accounts)))
               AND (:folder IS NULL OR k.folder=:folder) AND {predicate}
               AND (:sender='' OR mail_contains(sender,:sender))
               AND (:recipient='' OR mail_contains(props.recipients,:recipient))
               AND (:subject='' OR mail_contains(subject,:subject))
               AND (:hide_snoozed=0 OR NOT EXISTS(SELECT 1 FROM mail_snoozed r WHERE (r.account,r.folder,r.epoch,r.uid)=(k.account,k.folder,k.uid_validity,k.uid)))
               AND (:since IS NULL OR k.sent_at>=:since) AND (:before IS NULL OR k.sent_at<:before)
               AND (NOT :unread OR is_unread) AND (NOT :attached OR props.attachment=1)
             ORDER BY k.sent_at DESC, k.account, k.folder, k.uid DESC LIMIT :limit OFFSET :offset"
        ))?;
        let mut rows:Vec<Hit> = stmt.query_map(named_params! {
            ":hide_snoozed":scope.list,
            ":remote": if remote.is_empty(){None}else{Some(serde_json::to_string(remote)?)},
            ":accounts": accounts, ":folder": scope.folder, ":pattern": pattern,
            ":sender":f.sender.trim().to_lowercase(), ":recipient":f.recipient.trim().to_lowercase(), ":subject":f.subject.trim().to_lowercase(),
            ":since":f.since, ":before":f.before, ":unread":f.unread, ":attached":f.attachments,
            ":phrase": query, ":limit": i64::try_from(limit)?, ":offset": i64::try_from(offset)?
        }, |r| Ok(Hit {
            server_match:r.get(11)?, labels:vec![],account: r.get(0)?, folder: r.get(1)?, uid_validity: r.get(2)?, uid: r.get(3)?,
            sender: r.get(4)?, subject: r.get(5)?, excerpt: r.get(6)?, body_cached: r.get(7)?, unread:r.get(8)?, sent_at:r.get(9)?, has_attachment:r.get(10)?,
        }))?.collect::<rusqlite::Result<_>>()?;
        for row in &mut rows {
            row.labels = self.tags(&row.account, &row.folder, row.uid_validity, row.uid)?;
        }
        Ok(rows)
    }
}

#[cfg(test)]
mod tests;
