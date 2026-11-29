//! Train on the declared From mailbox and decoded subject, available under header-only policies.
use anyhow::{Result, ensure};
use mailparse::{MailAddr, MailHeaderMap};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeSet;

pub(super) struct Sample {
    pub folder: String,
    pub epoch: u32,
    pub uid: u32,
    pub id: String,
    pub subject: String,
    pub sender: Option<String>,
    terms: BTreeSet<String>,
}
pub(super) fn address(value: &str) -> Result<String> {
    let parsed = mailparse::addrparse(value)?;
    let [MailAddr::Single(single)] = &parsed[..] else {
        anyhow::bail!("Enter one complete email address")
    };
    let addr = single.addr.trim();
    let (local, domain) = addr
        .rsplit_once('@')
        .ok_or_else(|| anyhow::anyhow!("Enter a complete email address"))?;
    ensure!(
        !local.is_empty()
            && !domain.is_empty()
            && !addr.chars().any(|c| c.is_control() || c.is_whitespace())
            && !local.contains('@'),
        "Enter a complete email address"
    );
    Ok(format!("{local}@{}", domain.to_lowercase()))
}
fn cjk(c: char) -> bool {
    matches!(c,'\u{3400}'..='\u{9fff}'|'\u{3040}'..='\u{30ff}'|'\u{ac00}'..='\u{d7af}')
}
impl Sample {
    pub(super) fn load(
        db: &Connection,
        account: &str,
        folder: &str,
        epoch: u32,
        uid: u32,
    ) -> Result<Option<Self>> {
        let header: Option<(String, Vec<u8>)> = db
            .query_row(
                "SELECT local_id,header FROM imap_memberships
              JOIN imap_headers USING(account,folder,uid_validity,uid)
              WHERE account=? AND folder=? AND uid_validity=?
              AND uid=?",
                params![account, folder, epoch, uid],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((id, header)) = header else {
            return Ok(None);
        };
        let Ok((fields, _)) = mailparse::parse_headers(&header) else {
            return Ok(None);
        };
        let subject = fields.get_first_value("Subject").unwrap_or_default();
        let senders = fields.get_all_values("From");
        let sender = match &senders[..] {
            [s] => address(s).ok(),
            _ => None,
        };
        let mut terms = BTreeSet::new();
        if let Some(s) = &sender {
            terms.insert(format!("from:{s}"));
        }
        let folded: String = subject
            .chars()
            .take(512)
            .flat_map(char::to_lowercase)
            .collect();
        for word in folded
            .split(|c: char| !c.is_alphanumeric() || cjk(c))
            .filter(|s| s.chars().count() >= 2)
            .take(60)
        {
            terms.insert(format!("word:{word}"));
        }
        let mut previous = None;
        for c in folded.chars() {
            if cjk(c) {
                if let Some(p) = previous {
                    terms.insert(format!("word:{p}{c}"));
                }
                previous = Some(c);
            } else {
                previous = None
            }
            if terms.len() >= 96 {
                break;
            }
        }
        Ok(Some(Self {
            folder: folder.to_owned(),
            epoch,
            uid,
            id,
            subject,
            sender,
            terms,
        }))
    }
    pub(super) fn teach(&self, db: &Connection, account: &str, verdict: i8) -> Result<()> {
        db.execute(
            "INSERT INTO mail_junk_training VALUES(?,?,?)
              ON CONFLICT(account,local_id) DO UPDATE SET verdict=excluded.verdict",
            params![account, self.id, verdict],
        )?;
        db.execute(
            "DELETE FROM mail_junk_features WHERE account=? AND local_id=?",
            params![account, self.id],
        )?;
        let mut insert = db.prepare_cached("INSERT INTO mail_junk_features VALUES(?,?,?)")?;
        for term in &self.terms {
            insert.execute(params![account, self.id, term])?;
        }
        Ok(())
    }
    pub(super) fn spam(&self, db: &Connection, account: &str) -> Result<bool> {
        let trusted: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM mail_junk_allow WHERE account=?1
              AND address=?2) OR EXISTS(SELECT 1 FROM mail_junk_training
              WHERE account=?1 AND local_id=?3 AND verdict=-1)",
            params![account, self.sender, self.id],
            |row| row.get(0),
        )?;
        if trusted {
            return Ok(false);
        }
        let score:i64=db.query_row("SELECT coalesce(sum(weight * max(-1,min(1,votes))),0)
              FROM ( SELECT term,CASE WHEN substr(term,1,5)='from:' THEN 4 ELSE 1 END weight,sum(verdict) votes
              FROM mail_junk_features JOIN mail_junk_training USING(account,local_id)
              WHERE account=? AND term IN (SELECT value FROM json_each(?))
              GROUP BY term)",params![account,serde_json::to_string(&self.terms)?],|row|row.get(0))?;
        Ok(score >= 3)
    }
}
