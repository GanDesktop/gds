use super::{Frozen, Policy, Store};
use crate::entities::calendar::scheduling::{Meeting, Method};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Record {
    pub event: Meeting,
    pub target: String,
    pub attendee: String,
    pub response: String,
    pub outbox: Option<Uuid>,
    pub delivery: Option<String>,
}
const SELECT: &str = "SELECT e.event_json,e.target,e.attendee,e.response,e.item,m.delivery FROM meeting_events e LEFT JOIN messages m ON m.id=e.item WHERE e.owner=?";
fn record(row: &rusqlite::Row<'_>) -> rusqlite::Result<Record> {
    let data: String = row.get(0)?;
    let event = serde_json::from_str(&data).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let id: Option<String> = row.get(4)?;
    let outbox = id.map(|s| Uuid::parse_str(&s)).transpose().map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(Record {
        event,
        target: row.get(1)?,
        attendee: row.get(2)?,
        response: row.get(3)?,
        outbox,
        delivery: row.get(5)?,
    })
}
fn get(db: &Connection, owner: &str, uid: &str, recurrence: &str) -> Result<Option<Record>> {
    Ok(db
        .query_row(
            &format!("{SELECT} AND e.uid=? AND e.recurrence=?"),
            params![owner, uid, recurrence],
            record,
        )
        .optional()?)
}
pub(crate) struct Change<'a> {
    pub owner: &'a str,
    pub event: &'a Meeting,
    pub target: &'a str,
    pub attendee: &'a str,
    pub response: &'a str,
    pub reply: Option<Frozen>,
    pub incoming: &'a str,
    pub policy: Policy,
    pub folder: Option<&'a str>,
}
impl Store {
    pub(crate) fn meetings(&self, owner: &str) -> Result<Vec<Record>> {
        let mut q = self.db.prepare(&format!(
            "{SELECT} ORDER BY e.target,json_extract(e.event_json,'$.start'),e.uid,e.recurrence"
        ))?;
        Ok(q.query_map([owner], record)?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub(crate) fn meeting(&self, owner: &str, event: &Meeting) -> Result<Option<Record>> {
        get(&self.db, owner, &event.uid, &event.recurrence)
    }
    pub(crate) fn apply_meeting(&mut self, c: Change<'_>) -> Result<(Record, bool)> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let e = c.event;
        let previous_organizer:Option<String>=tx.query_row("SELECT json_extract(event_json,'$.organizer') FROM meeting_events WHERE owner=? AND uid=? LIMIT 1",params![c.owner,e.uid],|r|r.get(0)).optional()?;
        ensure!(
            previous_organizer
                .as_ref()
                .is_none_or(|org| org.eq_ignore_ascii_case(&e.organizer)),
            "Organizer differs from the original invitation"
        );
        let family = get(&tx, c.owner, &e.uid, "")?;
        if let Some(master) = &family {
            ensure!(
                master.event.organizer.eq_ignore_ascii_case(&e.organizer),
                "Organizer differs from this calendar event"
            );
            if !e.recurrence.is_empty() && master.response == "cancelled" {
                ensure!(
                    (e.sequence, e.stamp) > (master.event.sequence, master.event.stamp),
                    "This invitation predates the series cancellation"
                );
            }
        }
        let old = get(&tx, c.owner, &e.uid, &e.recurrence)?;
        let mut event = e.clone();
        let mut target = c.target;
        if let Some(prior) = &old {
            ensure!(
                prior.event.organizer.eq_ignore_ascii_case(&e.organizer),
                "Organizer differs from the original invitation"
            );
            ensure!(
                prior.attendee.eq_ignore_ascii_case(c.attendee),
                "This calendar event belongs to a different invited identity"
            );
            let revision = (e.sequence, e.stamp);
            let previous = (prior.event.sequence, prior.event.stamp);
            ensure!(revision >= previous, "This invitation has been superseded");
            if revision == previous {
                ensure!(
                    e == &prior.event
                        || (e.method == Method::Cancel && prior.response == "cancelled"),
                    "Conflicting invitations have the same revision"
                );
                if c.response == prior.response {
                    return Ok((prior.clone(), false));
                }
            }
            target = &prior.target;
            if e.method == Method::Cancel {
                event.summary = prior.event.summary.clone();
                event.location = prior.event.location.clone();
                event.start = prior.event.start.clone();
                event.end = prior.event.end.clone();
                event.timezone = prior.event.timezone.clone();
            }
            if let Some(item) = prior.outbox {
                supersede(&tx, item)?;
            }
        }
        ensure!(
            !target.trim().is_empty()
                && target.len() <= 100
                && !target.chars().any(char::is_control),
            "Choose a valid local calendar"
        );
        if e.method == Method::Cancel && old.is_none() && e.attendees.is_empty() {
            anyhow::bail!("This cancellation has no matching event or invited identity");
        }
        if e.method == Method::Cancel && e.recurrence.is_empty() {
            let mut q = tx.prepare(&format!("{SELECT} AND e.uid=? AND e.recurrence<>''"))?;
            let instances = q
                .query_map(params![c.owner, e.uid], record)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(q);
            for mut instance in instances {
                ensure!(
                    instance.event.organizer.eq_ignore_ascii_case(&e.organizer),
                    "Organizer differs from a saved occurrence"
                );
                if (e.sequence, e.stamp) >= (instance.event.sequence, instance.event.stamp) {
                    if let Some(item) = instance.outbox {
                        supersede(&tx, item)?;
                    }
                    instance.event.method = Method::Cancel;
                    instance.event.sequence = e.sequence;
                    instance.event.stamp = e.stamp;
                    tx.execute("UPDATE meeting_events SET response='cancelled',item=NULL,event_json=? WHERE owner=? AND uid=? AND recurrence=?",params![serde_json::to_string(&instance.event)?,c.owner,e.uid,instance.event.recurrence])?;
                }
            }
        }
        let out = c
            .reply
            .map(|raw| {
                Self::insert(
                    &tx,
                    &self.account,
                    raw,
                    None,
                    Some(c.incoming),
                    c.policy,
                    c.folder,
                )
            })
            .transpose()?;
        tx.execute("INSERT INTO meeting_events(owner,uid,recurrence,target,event_json,attendee,response,item) VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(owner,uid,recurrence) DO UPDATE SET event_json=excluded.event_json,response=excluded.response,item=excluded.item",
            params![c.owner,e.uid,e.recurrence,target,serde_json::to_string(&event)?,c.attendee,c.response,out.map(|id|id.to_string())])?;
        let saved =
            get(&tx, c.owner, &e.uid, &e.recurrence)?.context("Save local calendar event")?;
        tx.commit()?;
        Ok((saved, true))
    }
}
fn supersede(tx: &rusqlite::Transaction<'_>, item: Uuid) -> Result<()> {
    let key = item.to_string();
    let state: String = tx.query_row("SELECT delivery FROM messages WHERE id=?", [&key], |r| {
        r.get(0)
    })?;
    ensure!(
        !matches!(state.as_str(), "submitting" | "awaiting" | "unknown"),
        "Reconcile the previous RSVP in the outbox before changing it"
    );
    if matches!(state.as_str(), "queued" | "deferred" | "rejected") {
        tx.execute(
            "UPDATE messages SET delivery='cancelled' WHERE id=?",
            [&key],
        )?;
        tx.execute(
            "UPDATE recipients SET state='cancelled' WHERE item=?",
            [&key],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
