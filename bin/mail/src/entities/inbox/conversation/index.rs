use super::Location;
use anyhow::Result;
use mailparse::MailHeaderMap;
use rusqlite::{Connection, TransactionBehavior, params};
use std::collections::HashSet;

// Angled IDs are deliberately independent of display names and subjects. Preserve
// case in the local part and compare domain literals/names without ASCII case.
fn ids(value: &str) -> impl Iterator<Item = String> + '_ {
    value.split('<').skip(1).filter_map(|tail| {
        let (id, _) = tail.split_once('>')?;
        let (left, right) = id.rsplit_once('@')?;
        (!left.is_empty()
            && !right.is_empty()
            && id.len() <= 998
            && !id
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '<'))
        .then(|| format!("id:{left}@{}", right.to_ascii_lowercase()))
    })
}

struct Header {
    node: String,
    refs: Vec<String>,
    sender: String,
    subject: String,
    sent: Option<i64>,
}
fn header(raw: &[u8], at: &Location) -> Header {
    let parsed = mailparse::parse_headers(raw)
        .map(|h| h.0)
        .unwrap_or_default();
    let node = parsed
        .get_first_value("Message-ID")
        .and_then(|s| ids(&s).next())
        .unwrap_or_else(|| format!("uid:{}:{}:{}", at.epoch, at.uid, at.folder));
    let mut seen = HashSet::new();
    let mut refs = Vec::new();
    for field in parsed.get_all_values("References") {
        for id in ids(&field) {
            if id != node && seen.insert(id.clone()) {
                refs.push(id);
            }
        }
    }
    if refs.is_empty()
        && let Some(parent) = parsed
            .get_all_values("In-Reply-To")
            .iter()
            .find_map(|s| ids(s).find(|id| id != &node))
    {
        refs.push(parent);
    }
    Header {
        node,
        refs,
        sender: parsed.get_first_value("From").unwrap_or_default(),
        subject: parsed.get_first_value("Subject").unwrap_or_default(),
        sent: parsed
            .get_first_value("Date")
            .and_then(|s| mailparse::dateparse(&s).ok()),
    }
}

pub(super) fn ensure(db: &mut Connection, account: &str) -> Result<()> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='conversation_documents')",
        [],
        |r| r.get(0),
    )?;
    if !exists {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(include_str!("schema.sql"))?;
        tx.commit()?;
    }
    loop {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let pending = {
            let mut sql=tx.prepare("SELECT d.id,d.folder,d.epoch,d.uid,
                coalesce(substr(m.raw,1,131072), substr(h.header,1,131072))
                FROM conversation_documents d JOIN imap_headers h ON (h.account,h.folder,h.uid_validity,h.uid)=(d.account,d.folder,d.epoch,d.uid)
                LEFT JOIN imap_messages m ON (m.account,m.folder,m.uid_validity,m.uid)=(d.account,d.folder,d.epoch,d.uid)
                WHERE d.account=?1 AND d.node IS NULL ORDER BY d.id LIMIT 32")?;
            sql.query_map([account], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    Location {
                        folder: r.get(1)?,
                        epoch: r.get(2)?,
                        uid: r.get(3)?,
                    },
                    r.get::<_, Option<Vec<u8>>>(4)?.unwrap_or_default(),
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        if pending.is_empty() {
            return Ok(());
        }
        for (id, at, raw) in pending {
            let h = header(&raw, &at);
            tx.execute("INSERT INTO conversation_arrivals VALUES(?1,?2,?3) ON CONFLICT(account,node) DO UPDATE SET arrival=min(arrival,excluded.arrival)", params![account,h.node,id])?;
            tx.execute("DELETE FROM conversation_edges WHERE document=?1", [id])?;
            for (parent, child) in h
                .refs
                .iter()
                .zip(h.refs.iter().skip(1).chain(std::iter::once(&h.node)))
            {
                tx.execute("INSERT INTO conversation_edges(document,account,parent,child) VALUES(?1,?2,?3,?4)", params![id,account,parent,child])?;
            }
            tx.execute("UPDATE conversation_documents SET node=?2,parent=?3,sender=?4,subject=?5,sent_at=?6 WHERE id=?1",
                params![id,h.node,h.refs.last(),h.sender,h.subject,h.sent])?;
        }
        tx.commit()?;
    }
}
