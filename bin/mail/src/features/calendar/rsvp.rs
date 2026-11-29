//! Explicit invitation decisions. Reading a message or opening the agenda only queries local data.
use crate::{
    entities::{
        calendar::scheduling::{Meeting, Method},
        identity::{Identity, canonical, mailbox},
        outbox::{
            Frozen, Policy, Store,
            meetings::{Change, Record},
        },
    },
    features::{
        identities,
        transport::{self, Account},
    },
    shared::data::data_dir,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Serialize;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Action {
    Accept,
    Tentative,
    Decline,
    Cancel,
}
impl Action {
    pub(crate) fn response(self) -> &'static str {
        match self {
            Self::Accept => "accepted",
            Self::Tentative => "tentative",
            Self::Decline => "declined",
            Self::Cancel => "cancelled",
        }
    }
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Prompt {
    pub event: Meeting,
    pub identities: Vec<String>,
    pub saved: Option<Record>,
    pub owner: String,
}
fn db(a: &Account) -> Result<Store> {
    Store::open(&data_dir()?, &a.sender_key()?)
}
pub(crate) fn agenda(a: &Account) -> Result<Vec<Record>> {
    db(a)?.meetings(&a.profile_key()?)
}
pub(crate) fn prompt(a: &Account, e: Meeting, from: Option<&str>) -> Result<Option<Prompt>> {
    ensure!(
        from.is_some_and(|s| s.eq_ignore_ascii_case(&e.organizer)),
        "The message sender does not match the meeting organizer"
    );
    let owner = a.profile_key()?;
    let saved = db(a)?.meeting(&owner, &e)?;
    let identities = identities::book(a)?
        .list()?
        .into_iter()
        .filter_map(|i| canonical(&i.from))
        .filter(|s| {
            e.attendees.iter().any(|p| p.eq_ignore_ascii_case(s))
                || (e.method == Method::Cancel
                    && e.attendees.is_empty()
                    && saved
                        .as_ref()
                        .is_some_and(|p| p.attendee.eq_ignore_ascii_case(s)))
        })
        .collect::<Vec<_>>();
    if identities.is_empty() {
        return Ok(None);
    }
    Ok(Some(Prompt {
        event: e,
        identities,
        saved,
        owner,
    }))
}
impl Prompt {
    pub(crate) fn choose(
        &self,
        a: &Account,
        identity: Option<&str>,
        target: &str,
        action: Action,
        offline: bool,
    ) -> Result<Record> {
        ensure!(
            a.profile_key()? == self.owner,
            "The receiving account changed"
        );
        ensure!(
            (action == Action::Cancel) == (self.event.method == Method::Cancel),
            "This action does not match the organizer's method"
        );
        let selected = if let Some(addr) = identity {
            self.identities
                .iter()
                .find(|s| s.eq_ignore_ascii_case(addr))
                .context("Choose an invited identity")?
        } else {
            let [only] = self.identities.as_slice() else {
                anyhow::bail!("Choose one of the invited identities")
            };
            only
        };
        let id = identities::book(a)?
            .list()?
            .into_iter()
            .find(|i| canonical(&i.from).is_some_and(|s| s.eq_ignore_ascii_case(selected)))
            .context("Sending identity changed")?;
        let outgoing = (action != Action::Cancel)
            .then(|| freeze(&self.event, &id, selected, action))
            .transpose()?;
        let (mode, folder) = a.sent_copy_settings();
        let (saved, changed) = db(a)?.apply_meeting(Change {
            owner: &self.owner,
            event: &self.event,
            target: target.trim(),
            attendee: selected,
            response: action.response(),
            reply: outgoing,
            incoming: &a.incoming_key()?,
            policy: Policy::parse(mode.as_deref().unwrap_or(""))?,
            folder: folder.as_deref(),
        })?;
        if changed
            && !offline
            && let Some(item) = saved.outbox
        {
            transport::submit_queued(a, item)?;
            return db(a)?
                .meeting(&self.owner, &self.event)?
                .context("Reload meeting response");
        }
        Ok(saved)
    }
    pub(crate) fn retry(&self, a: &Account, offline: bool) -> Result<Record> {
        ensure!(
            !offline && self.owner == a.profile_key()?,
            "Reconnect to the invited account to retry the RSVP"
        );
        let saved = db(a)?
            .meeting(&self.owner, &self.event)?
            .context("No stored response")?;
        ensure!(
            saved.event.sequence == self.event.sequence && saved.event.stamp == self.event.stamp,
            "This invitation has been superseded"
        );
        let item = saved.outbox.context("No outgoing RSVP")?;
        match saved.delivery.as_deref() {
            Some("queued") => transport::submit_queued(a, item)?,
            Some("deferred" | "rejected") => transport::retry_delivery(a, item)?,
            _ => anyhow::bail!("Use the outbox to inspect the delivery state"),
        };
        db(a)?
            .meeting(&self.owner, &self.event)?
            .context("Reload meeting response")
    }
}
fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace('\n', "\\n")
}
fn line(out: &mut String, s: &str) {
    let mut width = 0;
    for c in s.chars() {
        if width + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            width = 1;
        }
        out.push(c);
        width += c.len_utf8();
    }
    out.push_str("\r\n");
}
fn uri(addr: &str) -> String {
    use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
    const UNSAFE: &AsciiSet = &CONTROLS
        .add(b'%')
        .add(b'?')
        .add(b'#')
        .add(b' ')
        .add(b'"')
        .add(b'<')
        .add(b'>');
    format!("mailto:{}", utf8_percent_encode(addr, UNSAFE))
}
fn freeze(e: &Meeting, identity: &Identity, from: &str, action: Action) -> Result<Frozen> {
    let now = chrono::Utc::now();
    let mut ics = String::from(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//GanDesktop//Mail//EN\r\nMETHOD:REPLY\r\n",
    );
    ics.push_str(&e.recurrence_zone);
    ics.push_str("BEGIN:VEVENT\r\n");
    line(&mut ics, &format!("UID:{}", escape(&e.uid)));
    line(&mut ics, &format!("SEQUENCE:{}", e.sequence));
    line(
        &mut ics,
        &format!("DTSTAMP:{}", now.format("%Y%m%dT%H%M%SZ")),
    );
    if !e.recurrence_line.is_empty() {
        line(&mut ics, &e.recurrence_line);
    }
    line(&mut ics, &format!("ORGANIZER:{}", uri(&e.organizer)));
    line(
        &mut ics,
        &format!(
            "ATTENDEE;PARTSTAT={}:{}",
            action.response().to_ascii_uppercase(),
            uri(from)
        ),
    );
    ics.push_str("END:VEVENT\r\nEND:VCALENDAR\r\n");
    let payload = STANDARD.encode(ics);
    let encoded = payload
        .as_bytes()
        .chunks(76)
        .map(std::str::from_utf8)
        .collect::<Result<Vec<_>, _>>()?
        .join("\r\n");
    let message_id = format!(
        "<{}@{}>",
        Uuid::new_v4(),
        from.rsplit_once('@').context("Invalid invited identity")?.1
    );
    let subject = format!("Meeting response: {}", action.response());
    let envelope = if identity.envelope.is_empty() {
        from.to_owned()
    } else {
        mailbox(&identity.envelope)?
    };
    let mime=format!("From: <{from}>\r\nTo: <{}>\r\nDate: {}\r\nMessage-ID: {message_id}\r\nSubject: {subject}\r\nMIME-Version: 1.0\r\nContent-Type: text/calendar; charset=utf-8; method=REPLY\r\nContent-Transfer-Encoding: base64\r\n\r\n{encoded}\r\n",e.organizer,now.to_rfc2822()).into_bytes();
    Ok(Frozen {
        clouds: vec![],
        subject,
        sender: envelope,
        recipients: vec![e.organizer.clone()],
        message_id,
        mime,
    })
}
