//! Labels have different identities: local tags belong to a stable letter,
//! IMAP keywords to a mailbox membership, and Gmail labels to a provider message.
use super::{Store, actions::Action};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, clap::ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Scope {
    Local,
    Keyword,
    Gmail,
}
impl Scope {
    pub fn key(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Keyword => "keyword",
            Self::Gmail => "gmail",
        }
    }
    pub fn name(self, input: &str) -> Result<String> {
        let name = input.trim();
        ensure!(
            !name.is_empty() && name.len() <= 255 && !name.chars().any(char::is_control),
            "Enter a label of 1–255 bytes with no control characters"
        );
        match self {
            Self::Keyword => {
                ensure!(
                    name.bytes()
                        .all(|c| c.is_ascii_graphic() && !br#"(){%*"\]"#.contains(&c)),
                    "IMAP keywords require a single ASCII atom. Choose a local label for this name."
                );
                Ok(name.to_ascii_lowercase())
            }
            Self::Gmail => {
                ensure!(
                    !name.starts_with('\\')
                        && !name.to_ascii_lowercase().starts_with("[gmail]/")
                        && !name.to_ascii_lowercase().starts_with("[googlemail]/"),
                    "Gmail system labels are read-only in this editor"
                );
                Ok(name.to_owned())
            }
            Self::Local => Ok(name.to_owned()),
        }
    }
}
pub(crate) const COLORS: [&str; 7] = ["gray", "red", "orange", "yellow", "green", "blue", "purple"];
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Tag {
    pub scope: Scope,
    pub name: String,
    pub color: String,
    pub pending: bool,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct Policy {
    pub gmail: bool,
    pub writable: bool,
    pub permanent: Vec<String>,
}
impl Policy {
    fn accepts(&self, scope: Scope, name: &str) -> bool {
        match scope {
            Scope::Local => true,
            Scope::Keyword => {
                self.writable
                    && self
                        .permanent
                        .iter()
                        .any(|s| s == r"\*" || s.eq_ignore_ascii_case(name))
            }
            Scope::Gmail => self.writable && self.gmail,
        }
    }
}
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Gmail {
    pub msgid: String,
    pub labels: Vec<String>,
}

pub(super) fn ingest(
    tx: &Transaction<'_>,
    account: &str,
    folder: &str,
    epoch: u32,
    policy: Option<&Policy>,
    rows: &BTreeMap<u32, Gmail>,
) -> Result<()> {
    if let Some(policy) = policy {
        tx.execute("INSERT INTO imap_label_policy VALUES(?,?,?,?,?,?) ON CONFLICT(account,folder,epoch) DO UPDATE
            SET gmail=excluded.gmail,writable=excluded.writable,permanent=excluded.permanent",
            params![account,folder,epoch,policy.gmail,policy.writable,serde_json::to_string(&policy.permanent)?])?;
    }
    for (&uid, data) in rows {
        ensure!(
            data.msgid
                .parse::<u64>()
                .is_ok_and(|id| id > 0 && id.to_string() == data.msgid),
            "Invalid Gmail message ID"
        );
        let member:Option<String>=tx.query_row("SELECT local_id FROM imap_memberships WHERE account=? AND folder=? AND uid_validity=? AND uid=?",
            params![account,folder,epoch,uid],|r|r.get(0)).optional()?;
        let Some(member) = member else { continue };
        let previous: Option<String> = tx
            .query_row(
                "SELECT msgid FROM gmail_letters WHERE account=? AND local_id=?",
                params![account, member],
                |row| row.get(0),
            )
            .optional()?;
        // A provider ID is stronger evidence than an older COPYUID relationship.
        // Split this membership if an independently identified letter already owns it.
        let split = previous.as_deref().is_some_and(|id| id != data.msgid);
        let initial: String = if split {
            tx.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?
        } else {
            member.clone()
        };
        let id: String = tx.query_row(
            "INSERT INTO gmail_letters VALUES(?,?,?,?)
            ON CONFLICT(account,msgid) DO UPDATE SET labels=excluded.labels RETURNING local_id",
            params![
                account,
                data.msgid,
                initial,
                serde_json::to_string(&data.labels)?
            ],
            |r| r.get(0),
        )?;
        if id != member {
            tx.execute("INSERT OR IGNORE INTO mail_local_labels SELECT account,?3,name FROM mail_local_labels
                WHERE account=?1 AND local_id=?2",params![account,member,id])?;
            if split {
                tx.execute("UPDATE imap_memberships SET local_id=? WHERE account=? AND folder=? AND uid_validity=? AND uid=?",
                    params![id,account,folder,epoch,uid])?;
            } else {
                tx.execute(
                    "UPDATE imap_memberships SET local_id=?3 WHERE account=?1 AND local_id=?2",
                    params![account, member, id],
                )?;
                tx.execute(
                    "DELETE FROM mail_local_labels WHERE account=? AND local_id=?",
                    params![account, member],
                )?;
            }
        }
    }
    Ok(())
}
pub(super) fn fallback_color(
    tx: &Transaction<'_>,
    account: &str,
    scope: Scope,
    name: &str,
) -> Result<()> {
    tx.execute("INSERT OR IGNORE INTO mail_label_colors SELECT account,'local',name,color FROM mail_label_colors WHERE account=? AND scope=? AND name=?",params![account,scope.key(),name])?;
    Ok(())
}

pub(super) fn local(
    tx: &Transaction<'_>,
    account: &str,
    folder: &str,
    epoch: u32,
    uid: u32,
    name: &str,
    apply: bool,
) -> Result<()> {
    let member:String=tx.query_row("SELECT local_id FROM imap_memberships WHERE account=? AND folder=? AND uid_validity=? AND uid=?",
        params![account,folder,epoch,uid],|r|r.get(0)).context("The selected membership no longer exists")?;
    if apply {
        tx.execute(
            "INSERT OR IGNORE INTO mail_local_labels VALUES(?,?,?)",
            params![account, member, name],
        )?;
    } else {
        tx.execute(
            "DELETE FROM mail_local_labels WHERE account=? AND local_id=? AND name=?",
            params![account, member, name],
        )?;
    }
    Ok(())
}

pub(super) fn policy(
    db: &Connection,
    account: &str,
    folder: &str,
    epoch: u32,
) -> Result<Option<Policy>> {
    let row:Option<(bool,bool,String)>=db.query_row("SELECT gmail,writable,permanent FROM imap_label_policy WHERE account=? AND folder=? AND epoch=?",
        params![account,folder,epoch],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    row.map(|(gmail, writable, flags)| {
        Ok(Policy {
            gmail,
            writable,
            permanent: serde_json::from_str(&flags)?,
        })
    })
    .transpose()
}

pub(super) fn local_only(
    db: &Connection,
    account: &str,
    folder: &str,
    epoch: u32,
    scope: Scope,
    name: &str,
) -> Result<bool> {
    Ok(scope == Scope::Local
        || policy(db, account, folder, epoch)?.is_some_and(|p| !p.accepts(scope, name)))
}

#[derive(Debug, Serialize, Clone)]
pub(crate) struct Choice {
    pub tag: Tag,
    pub selected: usize,
}
#[derive(Debug, Serialize, Default, Clone)]
pub(crate) struct Choices {
    pub policy: Option<Policy>,
    pub labels: Vec<Choice>,
    pub total: usize,
}

impl Store {
    pub fn label_color(&self, account: &str, scope: Scope, name: &str, color: &str) -> Result<()> {
        let name = scope.name(name)?;
        ensure!(COLORS.contains(&color), "Unsupported label color");
        self.db.execute("INSERT INTO mail_label_colors VALUES(?,?,?,?) ON CONFLICT(account,scope,name) DO UPDATE SET color=excluded.color",
            params![account,scope.key(),name,color])?;
        Ok(())
    }

    pub(crate) fn tags(
        &self,
        account: &str,
        folder: &str,
        epoch: u32,
        uid: u32,
    ) -> Result<Vec<Tag>> {
        let values:Option<(String,String,Option<String>)>=self.db.query_row(
            "SELECT i.local_id,h.flags,g.labels FROM imap_memberships i JOIN imap_headers h USING(account,folder,uid_validity,uid)
            LEFT JOIN gmail_letters g ON g.account=i.account AND g.local_id=i.local_id
            WHERE i.account=? AND i.folder=? AND i.uid_validity=? AND i.uid=?",params![account,folder,epoch,uid],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        let Some((id, flags, gmail)) = values else {
            return Ok(vec![]);
        };
        let mut tags = BTreeMap::new();
        for name in self
            .db
            .prepare_cached("SELECT name FROM mail_local_labels WHERE account=? AND local_id=?")?
            .query_map(params![account, id], |r| r.get::<_, String>(0))?
        {
            tags.insert((Scope::Local, name?), false);
        }
        for name in serde_json::from_str::<Vec<String>>(&flags)? {
            if !name.starts_with('\\') {
                tags.insert((Scope::Keyword, name.to_ascii_lowercase()), false);
            }
        }
        if let Some(gmail) = gmail {
            for name in serde_json::from_str::<Vec<String>>(&gmail)? {
                tags.insert((Scope::Gmail, name), false);
            }
        }
        let mut pending=self.db.prepare_cached("SELECT kind,target,desired,id FROM imap_actions
            WHERE account=?1 AND folder=?2 AND epoch=?3 AND uid=?4 AND kind='keyword' AND state IN ('pending','dispatching')
            UNION ALL SELECT a.kind,a.target,a.desired,a.id FROM imap_memberships m JOIN imap_actions a
            ON (a.account,a.folder,a.epoch,a.uid)=(m.account,m.folder,m.uid_validity,m.uid)
            WHERE m.account=?1 AND m.local_id=?5 AND a.kind='gmail-label' AND a.state IN ('pending','dispatching')
            ORDER BY id")?;
        for row in pending.query_map(params![account, folder, epoch, uid, id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
            ))
        })? {
            let (kind, name, apply) = row?;
            let key = (
                if kind == "keyword" {
                    Scope::Keyword
                } else {
                    Scope::Gmail
                },
                name,
            );
            if apply {
                tags.insert(key, true);
            } else {
                tags.remove(&key);
            }
        }
        let mut colors = self.db.prepare_cached(
            "SELECT color FROM mail_label_colors WHERE account=? AND scope=? AND name=?",
        )?;
        tags.into_iter()
            .map(|((scope, name), pending)| {
                let color = colors
                    .query_row(params![account, scope.key(), name], |r| r.get(0))
                    .optional()?
                    .unwrap_or_else(|| "gray".to_owned());
                Ok(Tag {
                    scope,
                    name,
                    color,
                    pending,
                })
            })
            .collect()
    }

    pub(crate) fn label_choices(
        &self,
        account: &str,
        folder: &str,
        epoch: u32,
        uids: &[u32],
    ) -> Result<Choices> {
        let mut result: BTreeMap<(Scope, String), Choice> = BTreeMap::new();
        for row in self.db.prepare_cached("SELECT scope,name,color FROM mail_label_colors WHERE account=? ORDER BY scope,name")?.query_map([account],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?{
            let (scope,name,color)=row?;
            let scope=match scope.as_str(){"local"=>Scope::Local,"keyword"=>Scope::Keyword,"gmail"=>Scope::Gmail,_=>continue};
            result.insert((scope,name.clone()),Choice{tag:Tag{scope,name,color,pending:false},selected:0});
        }
        let unique: BTreeSet<_> = uids.iter().copied().collect();
        for &uid in &unique {
            for tag in self.tags(account, folder, epoch, uid)? {
                let item = result
                    .entry((tag.scope, tag.name.clone()))
                    .or_insert_with(|| Choice {
                        tag: tag.clone(),
                        selected: 0,
                    });
                item.selected += 1;
                item.tag.pending |= tag.pending;
            }
        }
        Ok(Choices {
            labels: result.into_values().collect(),
            policy: policy(&self.db, account, folder, epoch)?,
            total: unique.len(),
        })
    }
}

pub(crate) fn change(scope: Scope, name: &str, apply: bool) -> Result<Action> {
    Ok(Action::Label(scope, scope.name(name)?, apply))
}

#[cfg(test)]
mod tests;
