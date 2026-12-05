//! Offline CardDAV projections and conditional local edits, scoped to the sending account.
use super::{Book, clean_name};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Source {
    pub id: String,
    pub label: String,
    pub url: String,
    pub login: String,
    pub blocked: bool,
    pub read_only: bool,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Fields {
    pub name: String,
    pub emails: Vec<String>,
}
impl Fields {
    pub fn checked(name: &str, values: &[String]) -> Result<Self> {
        let name = clean_name(name)?.to_owned();
        let mut seen = HashSet::new();
        let mut emails = Vec::new();
        for value in values {
            let email = crate::entities::identity::mailbox(value)?;
            ensure!(seen.insert(email.to_lowercase()), "Repeated email address");
            emails.push(email);
        }
        ensure!(!emails.is_empty(), "Enter at least one email address");
        Ok(Self { name, emails })
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Remote {
    pub uid: String,
    pub etag: String,
    pub raw: String,
    pub fields: Fields,
    pub editable: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Change {
    Save(Fields),
    Delete,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Card {
    pub href: String,
    pub uid: String,
    pub revision: i64,
    pub server: Option<Remote>,
    pub original: Option<Remote>,
    pub pending: Option<Change>,
    pub conflict: bool,
}
impl Card {
    pub fn fields(&self) -> Option<&Fields> {
        match &self.pending {
            Some(Change::Save(f)) => Some(f),
            Some(Change::Delete) => None,
            None => self.server.as_ref().map(|r| &r.fields),
        }
    }
    fn satisfied(&self, remote: Option<&Remote>) -> bool {
        match (&self.pending, remote) {
            (Some(Change::Delete), None) => true,
            (Some(Change::Save(fields)), Some(r)) => r.uid == self.uid && &r.fields == fields,
            _ => false,
        }
    }
}
#[repr(i64)]
pub(crate) enum Access {
    Available = 0,
    Denied = 1,
    ReadOnly = 2,
}
fn add_remote(tx: &Transaction<'_>, book: &str, href: &str, remote: &Remote) -> Result<()> {
    tx.execute(
        "INSERT INTO dav_cards(book,href,uid,revision,server) VALUES(?,?,?,1,?)",
        params![book, href, remote.uid, serde_json::to_string(remote)?],
    )?;
    Ok(())
}

impl Book {
    pub(crate) fn dav_credential_slot(&self, id: &str) -> Result<String> {
        Ok(self
            .0
            .query_row(
                "SELECT slot FROM dav_credential_slots WHERE book=?",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_else(|| id.to_owned()))
    }

    pub fn dav_sources(&self, owner: &str) -> Result<Vec<Source>> {
        Ok(self
            .0
            .prepare(
                "SELECT id,label,url,login,blocked=1,blocked=2 FROM dav_books WHERE owner=? ORDER BY label,id",
            )?
            .query_map([owner], |r| {
                Ok(Source {
                    id: r.get(0)?,
                    label: r.get(1)?,
                    url: r.get(2)?,
                    login: r.get(3)?,
                    blocked: r.get(4)?,
                    read_only: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn dav_add(
        &mut self,
        owner: &str,
        s: &Source,
        snapshot: BTreeMap<String, Remote>,
    ) -> Result<()> {
        let tx = self.0.transaction()?;
        tx.execute(
            "INSERT INTO dav_books(id,owner,label,url,login) VALUES(?,?,?,?,?)",
            params![s.id, owner, s.label, s.url, s.login],
        )?;
        for (href, remote) in snapshot {
            add_remote(&tx, &s.id, &href, &remote)?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn dav_access(&self, id: &str, access: Access) -> Result<()> {
        self.0.execute(
            "UPDATE dav_books SET blocked=? WHERE id=?",
            params![access as i64, id],
        )?;
        Ok(())
    }
    pub fn dav_forget(&self, id: &str) -> Result<()> {
        ensure!(
            !self.0.query_row(
                "SELECT EXISTS(SELECT 1 FROM dav_cards WHERE book=? AND pending IS NOT NULL)",
                [id],
                |r| r.get::<_, bool>(0)
            )?,
            "Synchronize or discard pending edits before removing this directory"
        );
        self.0.execute("DELETE FROM dav_books WHERE id=?", [id])?;
        Ok(())
    }
    pub fn dav_cards(&self, id: &str) -> Result<Vec<Card>> {
        let mut stmt = self.0.prepare(
            "SELECT c.href,c.uid,c.revision,c.server,c.pending,c.conflict,o.server
             FROM dav_cards c LEFT JOIN dav_originals o USING(book,href)
             WHERE c.book=? ORDER BY c.href",
        )?;
        let mut rows = stmt.query([id])?;
        let mut cards = vec![];
        while let Some(r) = rows.next()? {
            let server = r
                .get::<_, Option<String>>(3)?
                .map(|s| serde_json::from_str(&s))
                .transpose()?;
            let pending = r
                .get::<_, Option<String>>(4)?
                .map(|s| serde_json::from_str(&s))
                .transpose()?;
            cards.push(Card {
                href: r.get(0)?,
                uid: r.get(1)?,
                revision: r.get(2)?,
                server,
                original: r
                    .get::<_, Option<String>>(6)?
                    .map(|s| serde_json::from_str(&s))
                    .transpose()?,
                pending,
                conflict: r.get(5)?,
            });
        }
        Ok(cards)
    }
    pub fn dav_create(&self, s: &Source, fields: Fields) -> Result<String> {
        let uid = Uuid::new_v4().to_string();
        let href = url::Url::parse(&s.url)?
            .join(&format!("{uid}.vcf"))?
            .to_string();
        self.0.execute(
            "INSERT INTO dav_cards(book,href,uid,revision,pending) VALUES(?,?,?,1,?)",
            params![
                s.id,
                href,
                uid,
                serde_json::to_string(&Change::Save(fields))?
            ],
        )?;
        Ok(href)
    }
    pub fn dav_edit(&self, id: &str, href: &str, revision: i64, change: Change) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        let server = tx.query_row(
            "SELECT server FROM dav_cards WHERE book=? AND href=? AND revision=? AND conflict=0",
            params![id, href, revision], |r| r.get::<_, Option<String>>(0)
        ).optional()?.context("Contact changed. Reopen the current version")?;
        if server.is_none() && change == Change::Delete {
            tx.execute(
                "DELETE FROM dav_cards WHERE book=? AND href=?",
                params![id, href],
            )?;
        } else {
            if let Some(s) = server {
                ensure!(
                    serde_json::from_str::<Remote>(&s)?.editable,
                    "Unsupported contact type is read-only"
                );
            }
            tx.execute(
                "UPDATE dav_cards SET pending=?,revision=revision+1 WHERE book=? AND href=?",
                params![serde_json::to_string(&change)?, id, href],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    /// The caller serializes synchronization and mutations for this source across processes.
    pub fn dav_observe(&mut self, id: &str, mut incoming: BTreeMap<String, Remote>) -> Result<()> {
        let cached = self.dav_cards(id)?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for card in cached {
            let current = incoming.remove(&card.href);
            let etag = |r: &Remote| r.etag.clone();
            let changed = card.server.as_ref().map(etag) != current.as_ref().map(etag);
            let satisfied = card.satisfied(current.as_ref());
            if !changed && !satisfied {
                continue;
            }
            let pending = card.pending.is_some() && !satisfied;
            if !pending && current.is_none() {
                tx.execute(
                    "DELETE FROM dav_cards WHERE book=? AND href=?",
                    params![id, card.href],
                )?;
            } else {
                let next = current.as_ref().map(serde_json::to_string).transpose()?;
                let uid = current
                    .as_ref()
                    .filter(|_| !pending)
                    .map_or(&card.uid, |r| &r.uid);
                tx.execute(
                    "UPDATE dav_cards SET server=?,uid=?,conflict=?,pending=CASE WHEN ? THEN pending END,
                     revision=revision+1 WHERE book=? AND href=?",
                    params![next, uid, pending, pending, id, card.href],
                )?;
            }
        }
        for (href, r) in incoming {
            add_remote(&tx, id, &href, &r)?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn dav_resolve(&self, id: &str, href: &str, revision: i64, local: bool) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        // A server may reuse the URL for a different person. Preserve that person and
        // give the user's saved copy its own UID and URL when retaining local edits.
        let replaced: Option<String> = tx
            .query_row(
                "SELECT pending FROM dav_cards WHERE book=? AND href=? AND revision=?
             AND uid != json_extract(server,'$.uid') AND pending IS NOT NULL",
                params![id, href, revision],
                |r| r.get(0),
            )
            .optional()?;
        if local
            && let Some(saved) = &replaced
            && serde_json::from_str::<Change>(saved)? != Change::Delete
        {
            let uid = Uuid::new_v4().to_string();
            let copy = url::Url::parse(href)?
                .join(&format!("{uid}.vcf"))?
                .to_string();
            tx.execute(
                "INSERT INTO dav_cards(book,href,uid,revision,pending) VALUES(?,?,?,1,?)",
                params![id, copy, uid, saved],
            )?;
            tx.execute(
                "INSERT INTO dav_originals(book,href,server)
                        SELECT book,?,server FROM dav_originals WHERE book=? AND href=?",
                params![copy, id, href],
            )?;
        }
        let keep_pending = local && replaced.is_none();
        let count = tx.execute(
            "UPDATE dav_cards SET conflict=0,pending=CASE WHEN ? THEN pending END,
             uid=coalesce(json_extract(server,'$.uid'),uid),revision=revision+1
             WHERE book=? AND href=? AND revision=? AND pending IS NOT NULL",
            params![keep_pending, id, href, revision],
        )?;
        ensure!(
            count == 1,
            "The contact has changed. Reopen the current version"
        );
        tx.execute(
            "DELETE FROM dav_cards WHERE book=? AND href=? AND server IS NULL AND pending IS NULL",
            params![id, href],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn dav_ack(&self, id: &str, card: &Card, remote: Option<&Remote>) -> Result<()> {
        let count = if let Some(r) = remote {
            let satisfied = card.satisfied(Some(r));
            self.0.execute(
                "UPDATE dav_cards SET server=?,pending=CASE WHEN ? THEN NULL ELSE pending END,
                 conflict=?,revision=revision+1 WHERE book=? AND href=? AND revision=?",
                params![
                    serde_json::to_string(r)?,
                    satisfied,
                    !satisfied,
                    id,
                    card.href,
                    card.revision
                ],
            )?
        } else {
            self.0.execute(
                "DELETE FROM dav_cards WHERE book=? AND href=? AND revision=?",
                params![id, card.href, card.revision],
            )?
        };
        ensure!(count == 1, "Contact changed during submission");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn a_change_between_put_and_get_preserves_the_local_edit_and_rejects_stale_acks() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        let mut db = Book::open(dir.path())?;
        let s = Source {
            id: "addressbook".into(),
            label: "Team".into(),
            url: "https://directory.example.test/team/".into(),
            login: "user".into(),
            blocked: false,
            read_only: false,
        };
        let href = format!("{}lin.vcf", s.url);
        let fields = |name: &str| Fields {
            name: name.into(),
            emails: vec!["lin@example.test".into()],
        };
        let remote = |tag: &str, name: &str| Remote {
            uid: "lin".into(),
            etag: tag.into(),
            raw: String::new(),
            fields: fields(name),
            editable: true,
        };
        db.dav_add(
            "account",
            &s,
            BTreeMap::from([(href.clone(), remote("1", "Before"))]),
        )?;
        let initial = db.dav_cards(&s.id)?.remove(0);
        db.dav_edit(
            &s.id,
            &href,
            initial.revision,
            Change::Save(fields("Local")),
        )?;
        assert!(
            db.dav_edit(&s.id, &href, initial.revision, Change::Delete)
                .is_err()
        );
        let submitted = db.dav_cards(&s.id)?.remove(0);
        db.dav_ack(&s.id, &submitted, Some(&remote("3", "Second editor")))?;
        assert!(
            db.dav_ack(&s.id, &submitted, Some(&remote("2", "Local")))
                .is_err()
        );
        let conflict = db.dav_cards(&s.id)?.remove(0);
        assert!(conflict.conflict);
        assert_eq!(conflict.fields(), Some(&fields("Local")));
        assert_eq!(
            conflict.server.as_ref().unwrap().fields.name,
            "Second editor"
        );
        db.dav_resolve(&s.id, &href, conflict.revision, false)?;
        let resolved = db.dav_cards(&s.id)?.remove(0);
        assert!(resolved.pending.is_none() && resolved.original.is_none());
        assert_eq!(resolved.fields(), Some(&fields("Second editor")));
        Ok(())
    }
}
