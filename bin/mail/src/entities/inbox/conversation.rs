//! Account-local conversation graph derived from cached headers, independent of mailbox pages.
mod index;
mod notices;
#[cfg(test)]
mod tests;
mod tree;
use super::Store;
use anyhow::{Context, Result};
use rusqlite::{OptionalExtension, params};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(crate) struct Location {
    pub folder: String,
    pub epoch: u32,
    pub uid: u32,
}
#[derive(Clone)]
pub(crate) struct Row {
    pub token: String,
    pub depth: usize,
    pub children: bool,
    pub sender: String,
    pub subject: String,
    pub copies: Vec<Location>,
    pub unread: bool,
    pub new: bool,
    pub missing_parent: bool,
}
#[derive(Clone)]
pub(crate) struct Summary {
    pub anchor: String,
    pub subject: String,
    pub count: usize,
    pub unread: usize,
    pub new: usize,
    pub muted: bool,
    pub watched: bool,
}
pub(crate) struct Thread {
    pub summary: Summary,
    pub rows: Vec<Row>,
    pub baseline: i64,
}
#[derive(Clone, Copy)]
pub(crate) enum OptionKind {
    Muted,
    Watched,
}
impl OptionKind {
    fn key(self) -> &'static str {
        match self {
            Self::Muted => "muted",
            Self::Watched => "watched",
        }
    }
}

// UNION deduplicates visited IDs, including cycles in malformed reference chains.
const COMPONENT:&str="WITH RECURSIVE members(node) AS (
    VALUES(?2) UNION SELECT e.child FROM conversation_edges e JOIN members m ON e.parent=m.node WHERE e.account=?1
    UNION SELECT e.parent FROM conversation_edges e JOIN members m ON e.child=m.node WHERE e.account=?1) ";
struct Document {
    node: String,
    parent: Option<String>,
    sender: String,
    subject: String,
    sent: Option<i64>,
    copies: Vec<Location>,
    unread: bool,
    arrival: i64,
}

pub(super) fn purge(tx: &rusqlite::Transaction<'_>, account: &str) -> Result<()> {
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='conversation_documents')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        tx.execute(
            "DELETE FROM conversation_visits WHERE account=?1",
            [account],
        )?;
        tx.execute(
            "DELETE FROM conversation_options WHERE account=?1",
            [account],
        )?;
        tx.execute(
            "DELETE FROM conversation_arrivals WHERE account=?1",
            [account],
        )?;
    }
    Ok(())
}

impl Store {
    pub(crate) fn prepare_conversations(&mut self, account: &str) -> Result<()> {
        index::ensure(&mut self.db, account)
    }

    pub(crate) fn conversation_node(&self, account: &str, at: &Location) -> Result<String> {
        self.db.query_row("SELECT node FROM conversation_documents WHERE account=?1 AND folder=?2 AND epoch=?3 AND uid=?4", params![account,at.folder,at.epoch,at.uid],|r|r.get(0)).optional()?.context("Message is no longer in this mailbox")
    }

    pub(crate) fn conversation(
        &mut self,
        account: &str,
        anchor: &str,
        baseline: Option<i64>,
        visit: bool,
    ) -> Result<Option<Thread>> {
        let behavior = if visit {
            rusqlite::TransactionBehavior::Immediate
        } else {
            rusqlite::TransactionBehavior::Deferred
        };
        let tx = self.db.transaction_with_behavior(behavior)?;
        let mut docs: HashMap<String, Document> = HashMap::new();
        let mut latest = 0;
        {
            let mut sql=tx.prepare(&format!("{COMPONENT} SELECT d.node,d.parent,d.sender,d.subject,d.sent_at,d.folder,d.epoch,d.uid,h.flags,k.arrival
                FROM members JOIN conversation_documents d ON d.account=?1 AND d.node=members.node
                JOIN imap_headers h ON (h.account,h.folder,h.uid_validity,h.uid)=(d.account,d.folder,d.epoch,d.uid)
                JOIN conversation_arrivals k ON k.account=d.account AND k.node=d.node
                ORDER BY d.id"))?;
            let mut found = sql.query(params![account, anchor])?;
            while let Some(r) = found.next()? {
                let node: String = r.get(0)?;
                let first: i64 = r.get(9)?;
                let flags: Vec<String> =
                    serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or_default();
                let doc = docs.entry(node.clone()).or_insert(Document {
                    node,
                    parent: r.get(1)?,
                    sender: r.get(2)?,
                    subject: r.get(3)?,
                    sent: r.get(4)?,
                    copies: Vec::new(),
                    unread: false,
                    arrival: first,
                });
                doc.copies.push(Location {
                    folder: r.get(5)?,
                    epoch: r.get(6)?,
                    uid: r.get(7)?,
                });
                doc.unread |= !flags.iter().any(|flag| flag.eq_ignore_ascii_case("\\Seen"));
                latest = latest.max(doc.arrival);
            }
        }
        if docs.is_empty() {
            return Ok(None);
        }
        let old=match baseline {Some(value)=>value,None=>tx.query_row(&format!("{COMPONENT} SELECT max(v.latest) FROM conversation_visits v JOIN members ON v.node=members.node WHERE v.account=?1"),params![account,anchor],|r|r.get::<_,Option<i64>>(0))?.unwrap_or(latest)};
        let mut options = HashMap::<String, bool>::new();
        {
            let mut sql=tx.prepare(&format!("{COMPONENT} SELECT o.property,o.enabled FROM conversation_options o JOIN members ON o.node=members.node WHERE o.account=?1 ORDER BY o.sequence DESC"))?;
            for row in sql.query_map(params![account, anchor], |r| Ok((r.get(0)?, r.get(1)?)))? {
                let (key, enabled) = row?;
                options.entry(key).or_insert(enabled);
            }
        }
        let mut parents = HashMap::new();
        {
            let mut sql=tx.prepare(&format!("{COMPONENT} SELECT e.child,e.parent FROM conversation_edges e JOIN members ON e.child=members.node WHERE e.account=?1 ORDER BY e.document"))?;
            for row in sql.query_map(params![account, anchor], |r| Ok((r.get(0)?, r.get(1)?)))? {
                let (child, parent) = row?;
                parents.entry(child).or_insert(parent);
            }
        }
        if visit {
            tx.execute("INSERT INTO conversation_visits VALUES(?1,?2,?3) ON CONFLICT(account,node) DO UPDATE SET latest=max(latest,excluded.latest)",params![account,anchor,latest])?;
        }
        tx.commit()?;
        let rows = tree::ordered(docs, parents, old);
        let summary = Summary {
            anchor: anchor.into(),
            subject: rows[0].subject.clone(),
            count: rows.len(),
            unread: rows.iter().filter(|r| r.unread).count(),
            new: rows.iter().filter(|r| r.new).count(),
            muted: *options.get("muted").unwrap_or(&false),
            watched: *options.get("watched").unwrap_or(&false),
        };
        Ok(Some(Thread {
            summary,
            rows,
            baseline: old,
        }))
    }

    pub(crate) fn set_conversation_option(
        &mut self,
        account: &str,
        node: &str,
        kind: OptionKind,
        enabled: bool,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if matches!(kind, OptionKind::Watched) && enabled {
            notices::subscribe(&tx, account)?;
        }
        tx.execute("INSERT OR REPLACE INTO conversation_options(account,node,property,enabled) VALUES(?1,?2,?3,?4)",params![account,node,kind.key(),enabled])?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn watched_conversations(&mut self, account: &str) -> Result<Vec<Summary>> {
        let anchors=self.db.prepare("SELECT node FROM conversation_options WHERE account=?1 AND property='watched' AND enabled ORDER BY sequence DESC")?
            .query_map([account],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut summaries = Vec::new();
        let mut seen = HashSet::new();
        for anchor in anchors {
            if !seen.contains(&anchor)
                && let Some(thread) = self.conversation(account, &anchor, None, false)?
                && thread.summary.watched
                && !seen.contains(&thread.rows[0].token)
            {
                seen.extend(thread.rows.into_iter().map(|r| r.token));
                summaries.push(thread.summary);
            }
        }
        Ok(summaries)
    }
}
