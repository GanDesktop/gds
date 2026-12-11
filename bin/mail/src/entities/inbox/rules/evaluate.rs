use super::{Applied, Effect, Hit, Rule, Store, list};
use crate::entities::inbox::{actions::Action, labels::Scope};
use anyhow::{Context, Result};
use mailparse::MailHeaderMap;
use rusqlite::{Transaction, params};

const HEADERS: &str = "SELECT h.uid,i.local_id,CASE WHEN length(h.header)>0 THEN h.header ELSE COALESCE((SELECT raw FROM imap_messages m WHERE (m.account,m.folder,m.uid_validity,m.uid)=(h.account,h.folder,h.uid_validity,h.uid)),X'') END FROM imap_headers h JOIN imap_memberships i USING(account,folder,uid_validity,uid) WHERE h.account=?1 AND h.folder=?2 AND h.uid_validity=?3";
fn recorded(
    tx: &Transaction<'_>,
    account: &str,
    folder: &str,
    epoch: u32,
    hit: &Hit,
) -> Result<bool> {
    let (kind, target) = hit.action.parts();
    Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM mail_rule_runs WHERE account=? AND rule_id=? AND local_id=? AND kind=? AND target=? AND (action_id IS NOT NULL OR (folder,epoch,uid)=(?,?,?)))",params![account,hit.rule_id,hit.local_id,kind,target,folder,epoch,hit.uid],|r|r.get(0))?)
}
fn evaluate(
    tx: &Transaction<'_>,
    account: &str,
    location: (&str, u32),
    row: &rusqlite::Row<'_>,
    rules: &[Rule],
    hits: &mut Vec<Hit>,
) -> Result<()> {
    let uid = row.get(0)?;
    let local_id: String = row.get(1)?;
    let raw: Vec<u8> = row.get(2)?;
    let Ok((fields, _)) = mailparse::parse_headers(&raw) else {
        return Ok(());
    };
    let subject = fields.get_first_value("Subject").unwrap_or_default();
    let sender = fields.get_all_values("From").join(" ").to_lowercase();
    let recipients = fields
        .get_all_values("To")
        .into_iter()
        .chain(fields.get_all_values("Cc"))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let subject_folded = subject.to_lowercase();
    for rule in rules.iter().filter(|r| r.enabled) {
        let d = &rule.definition;
        let mut conditions = [
            (&d.sender, &sender),
            (&d.recipient, &recipients),
            (&d.subject, &subject_folded),
        ]
        .into_iter()
        .filter(|(needle, _)| !needle.is_empty())
        .map(|(needle, text)| text.contains(&needle.to_lowercase()));
        if !(if d.any {
            conditions.any(|v| v)
        } else {
            conditions.all(|v| v)
        }) {
            continue;
        }
        let mut hit = Hit {
            uid,
            local_id: local_id.clone(),
            subject: subject.clone(),
            rule_id: rule.id.clone(),
            rule_name: d.name.clone(),
            action: d.action.clone(),
            recorded: false,
        };
        hit.recorded = recorded(tx, account, location.0, location.1, &hit)?;
        hits.push(hit);
        // Later rules cannot address the source UID after a successful move.
        if d.stop || matches!(d.action, Effect::Move(_)) {
            break;
        }
    }
    Ok(())
}
pub(super) fn folder(
    tx: &Transaction<'_>,
    account: &str,
    folder: &str,
    epoch: u32,
    rules: &[Rule],
) -> Result<Vec<Hit>> {
    let mut hits = Vec::new();
    if !rules.iter().any(|r| r.enabled) {
        return Ok(hits);
    }
    let mut stmt = tx.prepare(&format!("{HEADERS} ORDER BY h.uid DESC"))?;
    let mut rows = stmt.query(params![account, folder, epoch])?;
    while let Some(row) = rows.next()? {
        evaluate(tx, account, (folder, epoch), row, rules, &mut hits)?;
    }
    Ok(hits)
}
pub(in crate::entities::inbox) fn incoming(
    tx: &Transaction<'_>,
    account: &str,
    epoch: u32,
    after: u32,
    uids: &[u32],
) -> Result<()> {
    if !uids.iter().any(|u| *u > after) {
        return Ok(());
    }
    let rules = list(tx, account)?;
    if !rules.iter().any(|r| r.enabled) {
        return Ok(());
    }
    let mut stmt = tx.prepare(&format!("{HEADERS} AND h.uid=?4"))?;
    let mut hits = Vec::new();
    for uid in uids.iter().filter(|u| **u > after) {
        let mut rows = stmt.query(params![account, "INBOX", epoch, uid])?;
        if let Some(row) = rows.next()? {
            evaluate(tx, account, ("INBOX", epoch), row, &rules, &mut hits)?;
        }
    }
    perform(tx, account, "INBOX", epoch, &hits, "arrival")?;
    Ok(())
}
pub(super) fn perform(
    tx: &Transaction<'_>,
    account: &str,
    folder: &str,
    epoch: u32,
    hits: &[Hit],
    trigger: &str,
) -> Result<Applied> {
    let mut outcome = Applied::default();
    for hit in hits {
        if recorded(tx, account, folder, epoch, hit)? {
            outcome.skipped += 1;
            continue;
        }
        let alive=tx.query_row("SELECT EXISTS(SELECT 1 FROM imap_memberships WHERE account=? AND folder=? AND uid_validity=? AND uid=? AND local_id=?)",params![account,folder,epoch,hit.uid,hit.local_id],|r|r.get::<_,bool>(0))?;
        let (kind, target) = hit.action.parts();
        let (action_id, detail) = if !alive {
            (None, "Message left the previewed folder")
        } else if kind == "move" && target == folder {
            (None, "Message already in destination folder")
        } else {
            let action = match &hit.action {
                Effect::Tag(tag) => Action::Label(Scope::Local, tag.clone(), true),
                Effect::Move(dest) => Action::Move(dest.clone()),
            };
            let id = Store::enqueue_tx(tx, account, folder, epoch, &[hit.uid], &action)?
                .pop()
                .context("Missing rule action")?;
            (Some(id), "")
        };
        tx.execute("INSERT INTO mail_rule_runs(account,rule_id,rule_name,local_id,folder,epoch,uid,subject,kind,target,trigger,action_id,detail) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",params![account,hit.rule_id,hit.rule_name,hit.local_id,folder,epoch,hit.uid,hit.subject,kind,target,trigger,action_id,detail])?;
        if action_id.is_some() {
            outcome.added += 1;
        } else {
            outcome.skipped += 1;
        }
    }
    Ok(outcome)
}
