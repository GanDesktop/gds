//! Account-owned rules. A saved preview fixes the matching identities and ordered definitions.
use super::{Store, labels::Scope, normalized_folder};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
mod evaluate;
pub(super) use evaluate::incoming;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Definition {
    pub name: String,
    pub sender: String,
    pub recipient: String,
    pub subject: String,
    pub any: bool,
    pub stop: bool,
    pub action: Effect,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Effect {
    Tag(String),
    Move(String),
}
impl Default for Effect {
    fn default() -> Self {
        Self::Tag(String::new())
    }
}
impl Effect {
    pub(crate) fn parts(&self) -> (&'static str, &str) {
        match self {
            Self::Tag(s) => ("tag", s),
            Self::Move(s) => ("move", s),
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Rule {
    pub id: String,
    pub enabled: bool,
    pub definition: Definition,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Hit {
    pub uid: u32,
    pub local_id: String,
    pub subject: String,
    pub rule_id: String,
    pub rule_name: String,
    pub action: Effect,
    pub recorded: bool,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Preview {
    pub id: String,
    pub folder: String,
    pub epoch: u32,
    pub hits: Vec<Hit>,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Run {
    pub id: i64,
    pub rule_name: String,
    pub subject: String,
    pub folder: String,
    pub epoch: u32,
    pub uid: u32,
    pub kind: String,
    pub target: String,
    pub trigger: String,
    pub state: String,
    pub detail: String,
    pub created: i64,
}
#[derive(Clone, Debug, Serialize, Default)]
pub(crate) struct Applied {
    pub added: usize,
    pub skipped: usize,
}

fn list(db: &Connection, account: &str) -> Result<Vec<Rule>> {
    let mut q = db.prepare(
        "SELECT id,enabled,definition FROM mail_rules WHERE account=? ORDER BY priority,id",
    )?;
    let mut rows = q.query([account])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        out.push(Rule {
            id: r.get(0)?,
            enabled: r.get(1)?,
            definition: serde_json::from_str(&r.get::<_, String>(2)?)?,
        });
    }
    Ok(out)
}
impl Definition {
    pub(crate) fn normalized(mut self, account: &str) -> Result<Self> {
        for s in [
            &mut self.name,
            &mut self.sender,
            &mut self.recipient,
            &mut self.subject,
        ] {
            *s = s.trim().to_owned();
            ensure!(
                s.chars().count() <= 512 && !s.chars().any(char::is_control),
                "Invalid rule text"
            );
        }
        ensure!(!self.name.is_empty(), "Enter a rule name");
        ensure!(
            [&self.sender, &self.recipient, &self.subject]
                .iter()
                .any(|s| !s.is_empty()),
            "Enter at least one condition"
        );
        match &mut self.action {
            Effect::Tag(s) => *s = Scope::Local.name(s)?,
            Effect::Move(s) => {
                *s = normalized_folder(account, s.trim())?.to_string();
                ensure!(!s.chars().any(char::is_control), "Invalid destination");
            }
        }
        Ok(self)
    }
}
impl Store {
    pub(crate) fn rules(&self, account: &str) -> Result<Vec<Rule>> {
        list(&self.db, account)
    }
    pub(crate) fn save_rule(
        &mut self,
        account: &str,
        id: Option<&str>,
        d: Definition,
        enabled: bool,
    ) -> Result<Rule> {
        let d = d.normalized(account)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let json = serde_json::to_string(&d)?;
        let id = if let Some(id) = id {
            ensure!(
                tx.execute(
                    "UPDATE mail_rules SET definition=?,enabled=? WHERE account=? AND id=?",
                    params![json, enabled, account, id]
                )? == 1,
                "Unknown rule"
            );
            id.to_owned()
        } else {
            let id = Uuid::new_v4().to_string();
            tx.execute("INSERT INTO mail_rules SELECT ?1,?2,COALESCE(MAX(priority),0)+1,?3,?4 FROM mail_rules WHERE account=?1",params![account,id,enabled,json])?;
            id
        };
        tx.commit()?;
        Ok(Rule {
            id,
            enabled,
            definition: d,
        })
    }
    pub(crate) fn delete_rule(&self, account: &str, id: &str) -> Result<()> {
        ensure!(
            self.db.execute(
                "DELETE FROM mail_rules WHERE account=? AND id=?",
                params![account, id]
            )? == 1,
            "Unknown rule"
        );
        Ok(())
    }
    pub(crate) fn position_rule(&mut self, account: &str, id: &str, position: usize) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ordered = list(&tx, account)?;
        ensure!(
            position > 0 && position <= ordered.len(),
            "Invalid rule position"
        );
        let old = ordered
            .iter()
            .position(|r| r.id == id)
            .context("Unknown rule")?;
        let item = ordered.remove(old);
        ordered.insert(position - 1, item);
        for (n, r) in ordered.iter().enumerate() {
            tx.execute(
                "UPDATE mail_rules SET priority=? WHERE account=? AND id=?",
                params![i64::try_from(n + 1)?, account, r.id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn preview_rules(&mut self, account: &str, folder: &str) -> Result<Preview> {
        let folder = normalized_folder(account, folder)?.to_owned();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let epoch: u32 = tx
            .query_row(
                "SELECT uid_validity FROM imap_folders WHERE account=? AND folder=?",
                params![account, folder],
                |r| r.get(0),
            )
            .optional()?
            .context("Synchronize this folder before previewing its cached headers")?;
        let rules = list(&tx, account)?;
        let hits = evaluate::folder(&tx, account, &folder, epoch, &rules)?;
        let id = Uuid::new_v4().to_string();
        tx.execute(
            "DELETE FROM mail_rule_previews WHERE account=? AND created<unixepoch()-604800",
            [account],
        )?;
        tx.execute("INSERT INTO mail_rule_previews(account,id,folder,epoch,rules,hits) VALUES(?,?,?,?,?,?)",params![account,id,folder,epoch,serde_json::to_string(&rules)?,serde_json::to_string(&hits)?])?;
        tx.commit()?;
        Ok(Preview {
            id,
            folder,
            epoch,
            hits,
        })
    }
    pub(crate) fn apply_rules(&mut self, account: &str, id: &str) -> Result<Applied> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (folder,epoch,rules,hits):(String,u32,String,String)=tx.query_row("SELECT folder,epoch,rules,hits FROM mail_rule_previews WHERE account=? AND id=? AND created>=unixepoch()-604800",params![account,id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?.context("Preview missing or expired")?;
        ensure!(
            serde_json::from_str::<Vec<Rule>>(&rules)? == list(&tx, account)?,
            "Rules changed. Preview again."
        );
        ensure!(tx.query_row("SELECT EXISTS(SELECT 1 FROM imap_folders WHERE account=? AND folder=? AND uid_validity=?)",params![account,folder,epoch],|r|r.get::<_,bool>(0))?,"Folder generation changed. Preview again.");
        let hits: Vec<Hit> = serde_json::from_str(&hits)?;
        let outcome = evaluate::perform(&tx, account, &folder, epoch, &hits, "manual")?;
        tx.commit()?;
        Ok(outcome)
    }
    pub(crate) fn has_pending_rules(&self, account: &str) -> Result<bool> {
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM mail_rule_runs r JOIN imap_actions a ON a.id=r.action_id AND a.account=r.account WHERE r.account=? AND a.state='pending')",[account],|r|r.get(0))?)
    }
    pub(crate) fn rule_runs(&self, account: &str) -> Result<Vec<Run>> {
        Ok(self.db.prepare("SELECT r.id,r.rule_name,r.subject,r.folder,r.epoch,r.uid,r.kind,r.target,r.trigger,COALESCE(a.state,'skipped'),COALESCE(NULLIF(a.detail,''),r.detail),r.created FROM mail_rule_runs r LEFT JOIN imap_actions a ON a.id=r.action_id AND a.account=r.account WHERE r.account=? ORDER BY r.id DESC")?.query_map([account],|r|Ok(Run{id:r.get(0)?,rule_name:r.get(1)?,subject:r.get(2)?,folder:r.get(3)?,epoch:r.get(4)?,uid:r.get(5)?,kind:r.get(6)?,target:r.get(7)?,trigger:r.get(8)?,state:r.get(9)?,detail:r.get(10)?,created:r.get(11)?}))?.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests;
