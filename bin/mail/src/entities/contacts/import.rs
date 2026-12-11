//! Match imported contacts by vCard UID and by the addresses already in the book.
//! Two people may have the same display name. Overlapping address sets are never merged.
use super::{Book, Kind, clean_name, save_name};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
    time::Duration,
};
use uuid::Uuid;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Signature {
    pub name: String,
    pub addresses: BTreeSet<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Candidate {
    pub signature: Signature,
    pub emails: Vec<String>,
    pub uid: Option<String>,
}

impl Candidate {
    pub(crate) fn new(name: &str, emails: &[String], uid: Option<String>) -> Result<Self> {
        let mut addresses = BTreeSet::new();
        let mut unique = Vec::new();
        for value in emails {
            let email = crate::entities::identity::mailbox(value)?;
            if addresses.insert(email.to_lowercase()) {
                unique.push(email);
            }
        }
        ensure!(!unique.is_empty(), "No email address");
        let name = clean_name(if name.trim().is_empty() {
            &unique[0]
        } else {
            name
        })?
        .to_owned();
        Ok(Self {
            signature: Signature { name, addresses },
            emails: unique,
            uid,
        })
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Match {
    New,
    Existing,
    Conflict,
}

#[derive(Default)]
pub(crate) struct Index {
    people: HashMap<String, Signature>,
    address_owners: HashMap<String, Vec<String>>,
    uid_owners: HashMap<String, String>,
}

impl Index {
    /// Preview opens an existing database read-only; an absent book is an empty book.
    pub(crate) fn read(dir: &Path) -> Result<Self> {
        let path = dir.join("contacts.sqlite3");
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(Duration::from_secs(5))?;
        let tx = db.transaction()?;
        // The first writer may have created the file without committing its schema yet.
        let empty: bool = tx.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)",
            [],
            |row| row.get(0),
        )?;
        if empty {
            return Ok(Self::default());
        }
        let mut index = Self::default();
        {
            let mut query = tx.prepare(
                "SELECT p.id,p.name,a.normalized FROM people p JOIN addresses a ON a.person=p.id",
            )?;
            let mut rows = query.query([])?;
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                let email: String = row.get(2)?;
                let name: String = row.get(1)?;
                index
                    .people
                    .entry(id.clone())
                    .or_insert_with(|| Signature {
                        name,
                        addresses: BTreeSet::new(),
                    })
                    .addresses
                    .insert(email.clone());
                index.address_owners.entry(email).or_default().push(id);
            }
        }
        if tx.table_exists(None, "migration_uids")? {
            let mut query = tx.prepare("SELECT uid,person FROM migration_uids")?;
            index.uid_owners = query
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
        }
        tx.commit()?;
        Ok(index)
    }

    pub(crate) fn compare(&self, candidate: &Candidate) -> Match {
        let mut owners: BTreeSet<&String> = candidate
            .signature
            .addresses
            .iter()
            .filter_map(|e| self.address_owners.get(e))
            .flatten()
            .collect();
        if let Some(id) = candidate
            .uid
            .as_ref()
            .and_then(|uid| self.uid_owners.get(uid))
        {
            owners.insert(id);
        }
        match owners.len() {
            0 => Match::New,
            1 if owners.first().and_then(|id| self.people.get(*id))
                == Some(&candidate.signature) =>
            {
                Match::Existing
            }
            _ => Match::Conflict,
        }
    }
}

impl Book {
    /// Recheck under the write lock; a manual edit, another migration, or a crash
    /// between records cannot overwrite an existing person or create a second copy.
    pub(crate) fn import_migrated(&mut self, c: &Candidate, allow_new: bool) -> Result<Match> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut owners = BTreeSet::<String>::new();
        {
            let mut by_address = tx.prepare("SELECT person FROM addresses WHERE normalized=?")?;
            for address in &c.signature.addresses {
                for owner in by_address.query_map([address], |r| r.get::<_, String>(0))? {
                    owners.insert(owner?);
                }
            }
            if let Some(uid) = &c.uid {
                let mut by_uid = tx.prepare("SELECT person FROM migration_uids WHERE uid=?")?;
                for owner in by_uid.query_map([uid], |r| r.get::<_, String>(0))? {
                    owners.insert(owner?);
                }
            }
        }
        let (outcome, id) = if owners.is_empty() {
            if !allow_new {
                return Ok(Match::Conflict);
            }
            let id = save_name(&tx, Kind::Person, None, &c.signature.name)?;
            for (position, email) in c.emails.iter().enumerate() {
                tx.execute(
                    "INSERT INTO addresses(id,person,ordinal,address,normalized) VALUES(?,?,?,?,?)",
                    params![
                        Uuid::new_v4().to_string(),
                        id,
                        i64::try_from(position)?,
                        email,
                        email.to_lowercase()
                    ],
                )?;
            }
            (Match::New, id)
        } else {
            let Some(id) = owners.first().filter(|_| owners.len() == 1) else {
                return Ok(Match::Conflict);
            };
            let name: String =
                tx.query_row("SELECT name FROM people WHERE id=?", [id], |r| r.get(0))?;
            let addresses = tx
                .prepare("SELECT normalized FROM addresses WHERE person=?")?
                .query_map([id], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<BTreeSet<_>>>()?;
            if name != c.signature.name || addresses != c.signature.addresses {
                return Ok(Match::Conflict);
            }
            (Match::Existing, id.clone())
        };
        if let Some(uid) = &c.uid {
            tx.execute(
                "INSERT INTO migration_uids(uid,person) VALUES(?,?) ON CONFLICT(uid) DO NOTHING",
                params![uid, id],
            )?;
        }
        tx.commit()?;
        Ok(outcome)
    }
}
