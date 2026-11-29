//! Durable pre-SMTP holds and the local wall-clock choice that created them.
use super::{Frozen, Item, Lease, Policy, Store};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Local, LocalResult, NaiveDateTime, TimeZone, Utc};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use std::path::Path;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Hold {
    Undo,
    Scheduled,
}
impl Hold {
    pub(crate) fn state(self) -> &'static str {
        match self {
            Self::Undo => "grace",
            Self::Scheduled => "scheduled",
        }
    }
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Plan {
    pub(crate) kind: Hold,
    pub(crate) due: i64,
    pub(crate) wall: String,
    pub(crate) zone: String,
    pub(crate) released: Option<i64>,
    pub(crate) release_reason: Option<String>,
}
#[derive(Clone, Debug)]
pub(crate) enum Choice {
    Now,
    Undo,
    At(Plan),
}
pub(crate) fn local_zone() -> String {
    let configured = std::env::var("TZ").ok();
    let file = if configured.is_none() {
        std::fs::canonicalize("/etc/localtime").ok()
    } else {
        None
    };
    let named = configured
        .as_deref()
        .map(|v| v.trim_start_matches(':'))
        .and_then(|v| v.parse::<chrono_tz::Tz>().ok())
        .or_else(|| {
            file.as_deref()?
                .to_str()?
                .split_once("/zoneinfo/")?
                .1
                .parse()
                .ok()
        });
    named
        .map(|tz| tz.name().to_owned())
        .or_else(|| jiff::tz::TimeZone::system().iana_name().map(str::to_owned))
        .unwrap_or_else(|| Local::now().format("%Z").to_string())
}
fn date(text: &str) -> Result<NaiveDateTime> {
    let text = text.trim().replace('T', " ");
    ["%Y-%m-%d %H:%M", "%Y-%m-%d %H:%M:%S"]
        .iter()
        .find_map(|fmt| NaiveDateTime::parse_from_str(&text, fmt).ok())
        .context("Enter a local date and time (YYYY-MM-DD HH:MM)")
}
fn candidates<T: TimeZone>(raw: NaiveDateTime, tz: &T, name: &str) -> Vec<Plan>
where
    T::Offset: std::fmt::Display,
{
    let candidates = match tz.from_local_datetime(&raw) {
        LocalResult::None => vec![],
        LocalResult::Single(a) => vec![a],
        LocalResult::Ambiguous(a, b) => vec![a, b],
    };
    candidates
        .into_iter()
        .map(|v| Plan {
            kind: Hold::Scheduled,
            due: v.timestamp(),
            wall: v.format("%Y-%m-%d %H:%M:%S %:z").to_string(),
            zone: name.to_owned(),
            released: None,
            release_reason: None,
        })
        .collect()
}
impl Plan {
    pub(crate) fn local_options(text: &str) -> Result<Vec<Self>> {
        let raw = date(text)?;
        let zone = local_zone();
        let values = if let Ok(tz) = zone.parse::<chrono_tz::Tz>() {
            candidates(raw, &tz, &zone)
        } else {
            candidates(raw, &Local, &zone)
        };
        ensure!(
            !values.is_empty(),
            "This local time does not exist because the clocks move forward"
        );
        Ok(values)
    }
    pub(crate) fn from_cli(text: &str) -> Result<Self> {
        let plan = if let Ok(at) = DateTime::parse_from_rfc3339(text) {
            let wall = at.format("%Y-%m-%d %H:%M:%S %:z").to_string();
            Self {
                kind: Hold::Scheduled,
                due: at.timestamp(),
                wall,
                zone: at.offset().to_string(),
                released: None,
                release_reason: None,
            }
        } else {
            let mut options = Self::local_options(text)?;
            ensure!(
                options.len() == 1,
                "This local time occurs twice. Specify an RFC 3339 time with the intended UTC offset"
            );
            options.remove(0)
        };
        plan.future()?;
        Ok(plan)
    }
    pub(crate) fn future(&self) -> Result<()> {
        ensure!(
            self.due > Utc::now().timestamp(),
            "Select a time in the future"
        );
        Ok(())
    }
    fn grace() -> Self {
        let after = Utc::now() + chrono::Duration::seconds(10);
        let due = DateTime::from_timestamp(
            after.timestamp() + i64::from(after.timestamp_subsec_nanos() > 0),
            0,
        )
        .expect("current time fits UTC");
        Self {
            kind: Hold::Undo,
            due: due.timestamp(),
            wall: due
                .with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S %:z")
                .to_string(),
            zone: local_zone(),
            released: None,
            release_reason: None,
        }
    }
}

impl Store {
    pub(crate) fn enqueue_choice(
        &mut self,
        raw: Frozen,
        source: Option<&str>,
        archive: Option<&str>,
        policy: Policy,
        folder: Option<&str>,
        choice: Choice,
    ) -> Result<Uuid> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // A duplicate draft submission must preserve its existing hold or prior SMTP outcome.
        if let Some(source) = source
            && let Some(existing) = tx
                .query_row(
                    "SELECT id FROM messages WHERE account=? AND source=?",
                    params![self.account, source],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
        {
            return Ok(Uuid::parse_str(&existing)?);
        }
        let plan = match choice {
            Choice::Now => None,
            Choice::Undo => Some(Plan::grace()),
            Choice::At(p) => Some(p),
        };
        let id = Self::insert(&tx, &self.account, raw, source, archive, policy, folder)?;
        if let Some(p) = plan {
            let key = id.to_string();
            let kind = p.kind.state();
            tx.execute(
                "INSERT INTO send_plans(item,kind,due,wall,zone) VALUES(?,?,?,?,?)",
                params![key, kind, p.due, p.wall, p.zone],
            )?;
            tx.execute(
                "UPDATE messages SET delivery=? WHERE id=?",
                params![kind, key],
            )?;
        }
        tx.commit()?;
        Ok(id)
    }
    pub(super) fn plan(&self, id: Uuid) -> Result<Option<Plan>> {
        Ok(self
            .db
            .query_row(
                "SELECT kind,due,wall,zone,released,reason FROM send_plans WHERE item=?",
                [id.to_string()],
                |r| {
                    Ok(Plan {
                        kind: if r.get::<_, String>(0)? == "grace" {
                            Hold::Undo
                        } else {
                            Hold::Scheduled
                        },
                        due: r.get(1)?,
                        wall: r.get(2)?,
                        zone: r.get(3)?,
                        released: r.get(4)?,
                        release_reason: r.get(5)?,
                    })
                },
            )
            .optional()?)
    }
    pub(crate) fn release(&mut self, lease: &Lease, immediate: bool) -> Result<()> {
        let row = self.item(lease.id)?;
        if !row.held() {
            return Ok(());
        }
        let plan = row.schedule.context("Missing outbox schedule")?;
        let now = Utc::now().timestamp();
        if !immediate && now < plan.due {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        let key = lease.id.to_string();
        tx.execute("UPDATE messages SET delivery='queued' WHERE id=? AND delivery IN ('scheduled','grace')",[&key])?;
        tx.execute(
            "UPDATE send_plans SET released=?,next_try=?+60,reason=? WHERE item=?",
            params![now, now, if immediate { "manual" } else { "due" }, key],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn cancel_hold(&mut self, lease: &Lease) -> Result<Item> {
        let tx = self.db.transaction()?;
        let key = lease.id.to_string();
        let cancelled = tx.execute(
            "UPDATE messages SET delivery='cancelled', source=NULL
             WHERE id=? AND account=? AND delivery IN ('scheduled','grace')",
            params![key, self.account],
        )?;
        ensure!(
            cancelled == 1,
            "The message is no longer waiting; check its SMTP status"
        );
        tx.execute(
            "UPDATE recipients SET state='cancelled' WHERE item=?",
            [key],
        )?;
        tx.commit()?;
        self.item(lease.id)
    }
    pub(crate) fn upcoming(root: &Path) -> Result<Vec<(String, Uuid, i64)>> {
        let path = root.join("outbox/queue.sqlite3");
        if !path.is_file() {
            return Ok(vec![]);
        }
        let db = rusqlite::Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        db.busy_timeout(std::time::Duration::from_secs(2))?;
        let table = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='send_plans')",
            [],
            |r| r.get::<_, bool>(0),
        )?;
        if !table {
            return Ok(vec![]);
        }
        let mut q = db.prepare(
            "SELECT m.account, m.id,
                    CASE WHEN p.released IS NULL THEN max(p.due,p.next_try) ELSE p.next_try END AS wake
             FROM send_plans p JOIN messages m ON m.id=p.item
             WHERE m.delivery IN ('grace','scheduled','queued','deferred')
             ORDER BY wake",
        )?;
        q.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?
        .map(|r| {
            let (key, id, due) = r?;
            Ok((key, Uuid::parse_str(&id)?, due))
        })
        .collect()
    }
    pub(crate) fn claim_due(&self, id: Uuid) -> Result<bool> {
        let claimed = self.db.execute(
            "UPDATE send_plans SET next_try=unixepoch()+60
             WHERE item=? AND next_try<=unixepoch() AND (released IS NOT NULL OR due<=unixepoch())",
            [id.to_string()],
        )?;
        Ok(claimed == 1)
    }
}
impl Item {
    pub(crate) fn held(&self) -> bool {
        matches!(self.delivery.as_str(), "scheduled" | "grace")
    }
}
#[cfg(test)]
mod tests;
