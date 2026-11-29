//! Account-scoped sender profiles. Drafts retain a copy of the chosen identity.
use std::{path::Path, time::Duration};

use anyhow::{Context, Result, ensure};
use mailparse::{MailAddr, MailHeaderMap, addrparse, addrparse_header};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Identity {
    pub id: Uuid,
    pub revision: i64,
    pub from: String,
    pub reply_to: String,
    pub envelope: String,
    pub signature: String,
}

impl Identity {
    pub fn primary(from: String) -> Self {
        Self {
            id: Uuid::nil(),
            revision: 0,
            from,
            reply_to: String::new(),
            envelope: String::new(),
            signature: String::new(),
        }
    }

    fn validate(&mut self) -> Result<String> {
        self.from = self.from.trim().to_owned();
        self.reply_to = self.reply_to.trim().to_owned();
        self.envelope = self.envelope.trim().to_owned();
        if !self.reply_to.is_empty() {
            mailbox(&self.reply_to)?;
        }
        if !self.envelope.is_empty() {
            self.envelope = mailbox(&self.envelope)?;
        }
        ensure!(
            !self.signature.contains('\0'),
            "Signature contains an invalid character"
        );
        self.signature = self.signature.replace("\r\n", "\n").replace('\r', "\n");
        mailbox(&self.from)
    }
}

pub(crate) fn mailbox(value: &str) -> Result<String> {
    ensure!(
        !value.chars().any(char::is_control),
        "Expected one email address on one line"
    );
    let parsed = addrparse(value)?;
    let [MailAddr::Single(a)] = &parsed[..] else {
        anyhow::bail!("Enter one email address")
    };
    let (local, domain) = a
        .addr
        .rsplit_once('@')
        .context("Address must include its domain")?;
    ensure!(
        !local.is_empty() && !domain.is_empty() && !domain.chars().any(char::is_whitespace),
        "Enter one email address including its domain"
    );
    Ok(a.addr.clone())
}

pub(crate) fn canonical(value: &str) -> Option<String> {
    let addr = mailbox(value).ok()?;
    let (local, domain) = addr.rsplit_once('@')?;
    if addr.is_empty()
        || addr.chars().any(char::is_control)
        || addr.len() > 254
        || addr.contains(['<', '>'])
        || domain.contains([' ', ',', ';', '@'])
    {
        return None;
    }
    Some(format!("{local}@{}", domain.to_ascii_lowercase()))
}

/// A Bcc'd alias can be absent from To and Cc. Only select addresses the account owns.
pub fn for_reply(raw: &[u8], identities: &[Identity]) -> Option<Identity> {
    let (headers, _) = mailparse::parse_headers(raw).ok()?;
    let owned = identities
        .iter()
        .filter_map(|v| Some((mailbox(&v.from).ok()?, v)))
        .collect::<Vec<_>>();
    // Original envelope addresses may name an alias that was then delivered to the primary mailbox.
    for key in [
        "X-Original-To",
        "Envelope-To",
        "Delivered-To",
        "To",
        "Cc",
        "Bcc",
    ] {
        for header in headers.get_all_headers(key) {
            let Ok(addresses) = addrparse_header(header) else {
                continue;
            };
            for address in addresses.iter() {
                let recipients = match address {
                    MailAddr::Single(a) => std::slice::from_ref(a),
                    MailAddr::Group(g) => &g.addrs,
                };
                for recipient in recipients {
                    if let Some((_, found)) = owned
                        .iter()
                        .find(|(addr, _)| addr.eq_ignore_ascii_case(&recipient.addr))
                    {
                        return Some((*found).clone());
                    }
                }
            }
        }
    }
    identities.first().cloned()
}

pub(crate) struct Book {
    db: Connection,
    account: String,
    primary: Identity,
}

impl Book {
    pub fn open(dir: &Path, account: String, from: String) -> Result<Self> {
        let db = Connection::open(dir.join("identities.sqlite3"))?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS identities(
            account TEXT NOT NULL,id TEXT NOT NULL,mailbox TEXT NOT NULL COLLATE NOCASE,
            revision INTEGER NOT NULL, fields TEXT NOT NULL, PRIMARY KEY(account,id),
            UNIQUE(account,mailbox));",
        )?;
        Ok(Self {
            db,
            account,
            primary: Identity::primary(from),
        })
    }

    pub fn list(&self) -> Result<Vec<Identity>> {
        let mut items = vec![self.primary.clone()];
        let mut query = self
            .db
            .prepare("SELECT fields FROM identities WHERE account=? ORDER BY rowid")?;
        for raw in query.query_map([&self.account], |r| r.get::<_, String>(0))? {
            let mut item: Identity = serde_json::from_str(&raw?)?;
            if item.id.is_nil() {
                // The account's settings are authoritative if its main address changes.
                item.from.clone_from(&self.primary.from);
                items[0] = item;
            } else {
                items.push(item);
            }
        }
        Ok(items)
    }

    pub fn save(&mut self, mut item: Identity) -> Result<Identity> {
        let address = item.validate()?;
        let primary = mailbox(&self.primary.from)?;
        if item.id.is_nil() {
            ensure!(
                address.eq_ignore_ascii_case(&primary),
                "Edit the primary sender address in the account settings"
            );
        } else {
            ensure!(
                !address.eq_ignore_ascii_case(&primary),
                "The primary identity already uses this address"
            );
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old: Option<i64> = tx
            .query_row(
                "SELECT revision FROM identities WHERE account=? AND id=?",
                params![self.account, item.id.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        ensure!(
            old.unwrap_or(0) == item.revision,
            "Identity changed in another window; reopen it"
        );
        item.revision += 1;
        tx.execute("INSERT INTO identities VALUES(?,?,?,?,?) ON CONFLICT(account,id) DO UPDATE SET mailbox=excluded.mailbox,revision=excluded.revision,fields=excluded.fields",
            params![self.account,item.id.to_string(),if item.id.is_nil() { "" } else { &address },item.revision,serde_json::to_string(&item)?]).context("Another identity may already use this address")?;
        tx.commit()?;
        Ok(item)
    }

    pub fn remove(&self, item: &Identity) -> Result<()> {
        ensure!(
            !item.id.is_nil(),
            "The primary identity belongs to the account"
        );
        ensure!(
            self.db.execute(
                "DELETE FROM identities WHERE account=? AND id=? AND revision=?",
                params![self.account, item.id.to_string(), item.revision]
            )? == 1,
            "Identity changed or was removed; reopen it"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn alias(from: &str) -> Identity {
        Identity {
            id: Uuid::new_v4(),
            ..Identity::primary(from.into())
        }
    }
    #[test]
    fn delivered_alias_wins_over_visible_recipient_and_no_other_address_is_adopted() {
        let list = vec![
            Identity::primary("Main <main@localhost>".into()),
            alias("Work <alias@localhost>"),
        ];
        assert_eq!(for_reply(b"Delivered-To: main@localhost\r\nX-Original-To: ALIAS@LOCALHOST\r\nTo: main@localhost\r\n\r\n", &list),Some(list[1].clone()));
        assert_eq!(
            for_reply(b"Cc: Reviewers: alias@localhost;\r\n\r\n", &list),
            Some(list[1].clone())
        );
        assert_eq!(
            for_reply(
                b"From: alias@localhost\r\nReply-To: evil@localhost\r\nTo: other@localhost\r\n\r\n",
                &list
            ),
            Some(list[0].clone())
        );
    }
    #[test]
    fn primary_aliases_and_edits_are_account_scoped_unique_and_revision_checked() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = Book::open(dir.path(), "a".into(), "main@localhost".into()).unwrap();
        let b = Book::open(dir.path(), "b".into(), "main@localhost".into()).unwrap();
        let mut primary = a.list().unwrap().remove(0);
        primary.signature = "hello".into();
        a.save(primary).unwrap();
        let one = a.save(alias("First <alias@localhost>")).unwrap();
        assert!(a.save(alias("ALIAS@localhost")).is_err());
        assert!(a.save(alias("main@localhost")).is_err());
        assert!(
            a.save(alias("oops@localhost\r\nBcc: trap@localhost"))
                .is_err()
        );
        assert!(a.save(alias("one@localhost, two@localhost")).is_err());
        let mut newer = one.clone();
        newer.reply_to = "team@localhost".into();
        a.save(newer).unwrap();
        assert!(a.remove(&one).is_err());
        assert!(a.save(one).is_err());
        assert_eq!(a.list().unwrap().len(), 2);
        assert_eq!(
            b.list().unwrap(),
            vec![Identity::primary("main@localhost".into())]
        );
    }
}
