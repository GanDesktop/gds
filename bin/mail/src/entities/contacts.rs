//! User-maintained local contacts and groups; membership names a specific address.
pub(crate) mod dav;
pub(crate) mod import;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    time::Duration,
};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub(crate) struct Address {
    pub id: String,
    pub email: String,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub(crate) struct Person {
    pub id: String,
    pub revision: i64,
    pub name: String,
    pub addresses: Vec<Address>,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub(crate) struct Group {
    pub id: String,
    pub revision: i64,
    pub name: String,
    pub members: Vec<String>,
}
#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct Catalogue {
    pub people: Vec<Person>,
    pub groups: Vec<Group>,
}
pub(crate) struct Book(Connection);

impl Book {
    pub(crate) fn open(data: &Path) -> Result<Self> {
        let mut cx = Connection::open(data.join("contacts.sqlite3"))?;
        cx.busy_timeout(Duration::from_secs(5))?;
        cx.execute_batch("PRAGMA foreign_keys=ON;")?;
        // Concurrent first opens must take the writer lock before inspecting the schema.
        let schema = cx.transaction_with_behavior(TransactionBehavior::Immediate)?;
        schema.execute_batch(include_str!("contacts/schema.sql"))?;
        schema.execute_batch(include_str!("contacts/dav.sql"))?;
        schema.commit()?;
        Ok(Self(cx))
    }
    pub(crate) fn catalogue(&self) -> Result<Catalogue> {
        let tx = self.0.unchecked_transaction()?;
        let mut people = BTreeMap::<String, Person>::new();
        {
            let mut stmt=tx.prepare("SELECT p.id,p.revision,p.name,a.id,a.address FROM people p JOIN addresses a ON a.person=p.id ORDER BY p.id,a.ordinal")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                let person = people.entry(id.clone()).or_insert(Person {
                    id,
                    revision: row.get(1)?,
                    name: row.get(2)?,
                    addresses: vec![],
                });
                person.addresses.push(Address {
                    id: row.get(3)?,
                    email: row.get(4)?,
                });
            }
        }
        let mut groups = BTreeMap::<String, Group>::new();
        {
            let mut stmt=tx.prepare("SELECT g.id,g.revision,g.name,m.address FROM groups g LEFT JOIN members m ON m.team=g.id ORDER BY g.id,m.ordinal")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                let group = groups.entry(id.clone()).or_insert(Group {
                    id,
                    revision: row.get(1)?,
                    name: row.get(2)?,
                    members: vec![],
                });
                if let Some(address) = row.get(3)? {
                    group.members.push(address);
                }
            }
        }
        tx.commit()?;
        let mut people: Vec<_> = people.into_values().collect();
        people.sort_by_cached_key(|p| p.name.to_lowercase());
        let mut groups: Vec<_> = groups.into_values().collect();
        groups.sort_by_cached_key(|g| g.name.to_lowercase());
        Ok(Catalogue { people, groups })
    }
    pub(crate) fn save_person(
        &mut self,
        previous: Option<(&str, i64)>,
        name: &str,
        emails: &[String],
    ) -> Result<String> {
        let name = clean_name(name)?;
        ensure!(!emails.is_empty(), "Enter at least one email address");
        let mut unique = HashSet::new();
        let mut parsed = Vec::with_capacity(emails.len());
        for value in emails {
            let email = crate::entities::identity::mailbox(value)?;
            ensure!(
                unique.insert(email.to_lowercase()),
                "Repeated email address"
            );
            parsed.push(email);
        }
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = save_name(&tx, Kind::Person, previous, name)?;
        let old: Vec<(String, String)> = tx
            .prepare("SELECT id,normalized FROM addresses WHERE person=?")?
            .query_map([&id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (aid, normalized) in old {
            if !unique.contains(&normalized) {
                remove_memberships(&tx, &aid)?;
                tx.execute("DELETE FROM addresses WHERE id=?", [aid])?;
            }
        }
        for (i, email) in parsed.iter().enumerate() {
            tx.execute("INSERT INTO addresses(id,person,ordinal,address,normalized) VALUES(?,?,?,?,?)
             ON CONFLICT(person,normalized) DO UPDATE SET address=excluded.address,ordinal=excluded.ordinal",
             params![Uuid::new_v4().to_string(),id,i64::try_from(i)?,email,email.to_lowercase()])?;
        }
        tx.commit()?;
        Ok(id)
    }
    pub(crate) fn save_group(
        &mut self,
        previous: Option<(&str, i64)>,
        name: &str,
        addresses: &[String],
    ) -> Result<String> {
        let name = clean_name(name)?;
        ensure!(
            addresses.iter().collect::<HashSet<_>>().len() == addresses.len(),
            "Duplicate group member"
        );
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = save_name(&tx, Kind::Group, previous, name)?;
        tx.execute("DELETE FROM members WHERE team=?", [&id])?;
        for (i, address) in addresses.iter().enumerate() {
            tx.execute(
                "INSERT INTO members VALUES(?,?,?)",
                params![id, address, i64::try_from(i)?],
            )
            .context("A group member no longer exists. Reload the address book.")?;
        }
        tx.commit()?;
        Ok(id)
    }
    pub(crate) fn remove(&mut self, kind: Kind, id: &str, revision: i64) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if matches!(kind, Kind::Person) {
            tx.execute("UPDATE groups SET revision=revision+1 WHERE id IN (SELECT m.team FROM members m JOIN addresses a ON a.id=m.address WHERE a.person=?)",[id])?;
        }
        let sql = format!("DELETE FROM {} WHERE id=? AND revision=?", kind.table());
        ensure!(
            tx.execute(&sql, params![id, revision])? == 1,
            "Item has changed. Reload the address book."
        );
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn hidden(&self, owner: &str) -> Result<HashSet<String>> {
        Ok(self
            .0
            .prepare("SELECT key FROM hidden WHERE owner=?")?
            .query_map([owner], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub(crate) fn unhide(&self, owner: &str, key: &str) -> Result<()> {
        self.0.execute(
            "DELETE FROM hidden WHERE owner=? AND key=?",
            params![owner, key],
        )?;
        Ok(())
    }
    pub(crate) fn hide(&self, owner: &str, key: &str) -> Result<()> {
        self.0.execute(
            "INSERT INTO hidden VALUES(?,?) ON CONFLICT DO NOTHING",
            params![owner, key],
        )?;
        Ok(())
    }
}
pub(crate) fn email_key(email: &str) -> String {
    format!("email:{}", email.to_lowercase())
}
pub(crate) fn group_key(id: &str) -> String {
    format!("group:{id}")
}
fn remove_memberships(tx: &Transaction<'_>, address: &str) -> Result<()> {
    tx.execute("UPDATE groups SET revision=revision+1 WHERE id IN (SELECT team FROM members WHERE address=?)",[address])?;
    Ok(())
}
fn clean_name(name: &str) -> Result<&str> {
    let name = name.trim();
    ensure!(
        !name.is_empty() && !name.chars().any(char::is_control),
        "Enter a name on one line"
    );
    Ok(name)
}
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Person,
    Group,
}
impl Kind {
    fn table(self) -> &'static str {
        match self {
            Self::Person => "people",
            Self::Group => "groups",
        }
    }
}
fn save_name(
    tx: &Transaction<'_>,
    kind: Kind,
    previous: Option<(&str, i64)>,
    name: &str,
) -> Result<String> {
    let table = kind.table();
    if let Some((id, revision)) = previous {
        let actual = tx
            .query_row(
                &format!("SELECT revision FROM {table} WHERE id=?"),
                [id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?;
        ensure!(
            actual == Some(revision),
            "Item has changed. Reload the address book."
        );
        tx.execute(
            &format!("UPDATE {table} SET name=?,revision=revision+1 WHERE id=?"),
            params![name, id],
        )?;
        Ok(id.into())
    } else {
        let id = Uuid::new_v4().to_string();
        tx.execute(
            &format!("INSERT INTO {table}(id,name,revision) VALUES(?,?,1)"),
            params![id, name],
        )?;
        Ok(id)
    }
}
