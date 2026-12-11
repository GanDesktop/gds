//! Queued SMTP submissions and IMAP sent-copy checks share an immutable message.
//! Network entry points run on the caller's blocking task, with its own captured account.
use super::{Account, Outgoing, Protocol};
use crate::{
    entities::outbox::{Attempt, Final, Frozen, Item, Policy, Recipient, Store},
    shared::data::data_dir,
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};
use uuid::Uuid;

mod gmail;
pub(crate) use gmail::submit_via_gmail;
pub(super) mod schedule;

const SCRIPT: &str = concat!(
    "__name__ = 'gds_outbox'\n",
    include_str!("mail_worker.py"),
    "\n",
    include_str!("outbox_worker.py")
);

#[derive(Deserialize, Serialize)]
pub(crate) struct Observation {
    inbox_count: u64,
    sent_count: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    provider_rewrote_message_id: bool,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct SentObservation {
    folder: String,
    sent_count: u64,
    message_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "lowercase")]
enum Event {
    Observed(Observation),
    #[serde(rename = "observed_sent")]
    ObservedSent(SentObservation),
    Frozen {
        sender: String,
        recipients: Vec<String>,
        message_id: String,
        mime: String,
    },
    Envelope {
        recipients: Vec<Recipient>,
        will_send: bool,
    },
    Result {
        state: String,
        code: i64,
        detail: String,
        #[serde(default)]
        smtp_auth_disabled: bool,
        #[serde(default)]
        tls_failed: bool,
        #[serde(default)]
        gmail_id: Option<String>,
    },
    Append {
        folder: String,
    },
    Archive {
        state: String,
        folder: Option<String>,
        detail: String,
    },
}
fn conversation(
    account: &Account,
    proto: Option<Protocol>,
    operation: &str,
    request: &Value,
    mut gate: impl FnMut(&Event) -> Result<()>,
) -> Result<Event> {
    let python = std::env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into());
    let mut cmd = Command::new(python);
    cmd.args([
        "-I",
        "-c",
        &crate::shared::network::python(if operation == "gmail-submit" {
            include_str!("outbox/gmail.py")
        } else if proto.is_some() && account.ews().is_some() {
            super::ews::SCRIPT
        } else if proto.is_some() && account.graph().is_some() {
            super::graph::SCRIPT
        } else if proto.is_some() && account.jmap().is_some() {
            super::jmap::SCRIPT
        } else {
            SCRIPT
        }),
        operation,
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    if let Some(proto) = proto {
        account.configure_worker(&mut cmd, proto)?;
    }
    let mut child = cmd
        .spawn()
        .context("Could not start the mail outbox worker")?;
    let result = (|| -> Result<Option<Event>> {
        let mut stdin = child.stdin.take().context("Missing outbox input")?;
        serde_json::to_writer(&mut stdin, request)?;
        stdin.write_all(b"\n")?;
        stdin.flush()?;
        let mut stdout = BufReader::new(child.stdout.take().context("Missing outbox output")?);
        loop {
            let mut line = String::new();
            if stdout.read_line(&mut line)? == 0 {
                return Ok(None);
            }
            let event: Event = serde_json::from_str(&line)?;
            match event {
                Event::Envelope { .. } | Event::Append { .. } => {
                    gate(&event)?;
                    stdin.write_all(b"continue\n")?;
                    stdin.flush()?;
                }
                _ => return Ok(Some(event)),
            }
        }
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let exit = child.wait_with_output()?;
    if let Some(event) = result? {
        return Ok(event);
    }
    let reason = String::from_utf8_lossy(&exit.stderr);
    bail!(
        "{}",
        if reason.trim().is_empty() {
            "Outbox worker exited before the operation completed"
        } else {
            reason.trim()
        }
    )
}
fn store(account: &Account) -> Result<Store> {
    Store::open(&data_dir()?, &account.sender_key()?)
}
fn freeze(
    account: &Account,
    message: &Outgoing,
    clouds: Vec<crate::entities::cloud::Seal>,
) -> Result<Frozen> {
    let mut draft = serde_json::to_value(message)?;
    if !clouds.is_empty() {
        let mut plain = message.plain.clone();
        let mut html = message.html.clone();
        for share in &clouds {
            plain.push_str(&format!("\n\n{}\n{}", share.name, share.grant.url));
            if let Some(body) = html.as_mut() {
                let name = crate::entities::rich_body::escape(&share.name);
                let url = crate::entities::rich_body::escape(&share.grant.url);
                let link = format!("<p><a href=\"{url}\">{name}</a></p>");
                let end = body.rfind("</body>").unwrap_or(body.len());
                body.insert_str(end, &link);
            }
        }
        draft["plain"] = json!(plain);
        draft["html"] = json!(html);
    }
    let sender = account
        .sender_address()
        .context("Set the sender address before queueing a message")?;
    let event = conversation(
        account,
        None,
        "freeze",
        &json!({"draft":draft,"sender":sender}),
        |_| bail!("Unexpected MIME worker request"),
    )?;
    let Event::Frozen {
        sender,
        recipients,
        message_id,
        mime,
    } = event
    else {
        bail!("Invalid frozen message")
    };
    let mime = if message.protection.enabled() {
        let author = message
            .identity
            .as_ref()
            .map(|id| id.from.clone())
            .or_else(|| account.sender_address())
            .context("Select a sender identity")?;
        crate::features::protection::seal(
            account,
            message.protection,
            &author,
            &recipients,
            &message.bcc,
            STANDARD.decode(mime)?,
        )?
    } else {
        STANDARD.decode(mime)?
    };
    Ok(Frozen {
        clouds,
        subject: message.subject.clone(),
        sender,
        recipients,
        message_id,
        mime,
    })
}
pub(crate) fn queue_message(
    account: &Account,
    message: &Outgoing,
    source: Option<&str>,
) -> Result<Item> {
    schedule::queue_with_choice(
        account,
        message,
        source,
        crate::entities::outbox::schedule::Choice::Now,
    )
}
pub(crate) fn outbox_items(account: &Account) -> Result<Vec<Item>> {
    let mut db = store(account)?;
    db.ids()?
        .into_iter()
        .map(|id| {
            if db.item(id)?.restore_review {
                return db.item(id);
            }
            let _lease = db.acquire(id)?;
            db.item(id)
        })
        .collect()
}
fn observation_event(account: &Account, id: Uuid, operation: &str) -> Result<Event> {
    ensure!(
        account.has_incoming() && !account.object_mail(),
        "An IMAP account is required"
    );
    let target = Store::observation_target(
        &crate::shared::data::location()?,
        &account.sender_key()?,
        &account.incoming_key()?,
        id,
    )?;
    let gmail_id = target.gmail_id;
    let folder = if gmail_id.is_some() {
        None
    } else {
        target.folder
    };
    conversation(
        account,
        Some(Protocol::Imap),
        operation,
        &json!({"message_id": target.message_id, "folder": folder, "gmail_id": gmail_id}),
        |_| bail!("Unexpected write request during read-only observation"),
    )
}
pub(crate) fn observe_sent(account: &Account, id: Uuid) -> Result<SentObservation> {
    let Event::ObservedSent(result) = observation_event(account, id, "observe-sent")? else {
        bail!("Invalid IMAP sent observation result")
    };
    Ok(result)
}
pub(crate) fn observe_outbox(account: &Account, id: Uuid) -> Result<Observation> {
    let Event::Observed(counts) = observation_event(account, id, "observe")? else {
        bail!("Invalid IMAP observation result")
    };
    Ok(counts)
}
pub(crate) fn review_restored(account: &Account, id: Uuid) -> Result<Item> {
    store(account)?.reviewed(id)
}
pub(crate) fn outbox_attempts(account: &Account, id: Uuid) -> Result<Vec<Attempt>> {
    store(account)?.attempts(id)
}
fn submit(
    account: &Account,
    db: &mut Store,
    lease: &crate::entities::outbox::Lease,
    id: Uuid,
) -> Result<()> {
    let payload = db.payload(id)?;
    let attempt = db.begin_smtp(lease)?;
    let _cloud_guards = match super::cloud::verify(account, &db.cloud_links(id)?) {
        Ok(guards) => guards,
        Err(error) => {
            return db.postpone(lease, attempt, &format!("Cloud attachment check: {error}"));
        }
    };
    let mut crossed = false;
    let request = json!({"sender":payload.sender,"recipients":payload.recipients,"mime":STANDARD.encode(payload.mime)});
    let result = conversation(account, Some(Protocol::Smtp), "submit", &request, |event| {
        let Event::Envelope {
            recipients,
            will_send,
        } = event
        else {
            bail!("Unexpected SMTP operation")
        };
        ensure!(!crossed, "Repeated SMTP DATA");
        db.envelope(lease, attempt, *will_send, recipients)?;
        crossed = *will_send;
        Ok(())
    });
    use crate::entities::diagnostics::{Check, Outcome};
    let diagnostic = match &result {
        Ok(Event::Result {
            smtp_auth_disabled: true,
            ..
        }) => Outcome::SmtpAuthDisabled,
        Ok(Event::Result {
            tls_failed: true, ..
        }) => Outcome::Tls,
        Ok(Event::Result {
            state,
            code,
            detail,
            ..
        }) => match (*code, state.as_str()) {
            (530 | 534 | 535 | 538, _) => Outcome::Authentication,
            (_, _)
                if detail
                    .split_whitespace()
                    .nth(1)
                    .is_some_and(|v| matches!(v, "4.2.2" | "5.2.2" | "4.3.1" | "5.3.1")) =>
            {
                Outcome::Quota
            }
            (_, "accepted") => Outcome::Ok,
            (_, "postponed" | "unknown") => Outcome::Connection,
            _ => Outcome::Server,
        },
        Err(e) => super::diagnostics::outcome(e),
        _ => Outcome::Server,
    };
    crate::entities::diagnostics::record(Check::Smtp, diagnostic);
    match result {
        Ok(Event::Result {
            state,
            code,
            detail,
            ..
        }) => {
            let outcome = match state.as_str() {
                "accepted" if crossed => Final::Accepted(code),
                "rejected" => Final::Rejected(code),
                "no_recipients" if !crossed => Final::NoRecipients,
                "deferred" => Final::Deferred(code),
                "unknown" if crossed => Final::Unknown,
                "postponed" if !crossed => return db.postpone(lease, attempt, &detail),
                _ => bail!("Invalid SMTP final reply"),
            };
            db.end_submission(lease, attempt, outcome, &detail)
        }
        Ok(_) => bail!("Unexpected SMTP result"),
        Err(error) if crossed => {
            db.end_submission(lease, attempt, Final::Unknown, &error.to_string())
        }
        Err(error) => db.postpone(lease, attempt, &error.to_string()),
    }
}
fn archive(
    account: &Account,
    db: &mut Store,
    lease: &crate::entities::outbox::Lease,
    id: Uuid,
    check_delivery: bool,
) -> Result<()> {
    let mut item = db.item(id)?;
    if item.policy == Policy::Unconfigured {
        let (mode, folder) = account.sent_copy_settings();
        if let Some(mode) = mode {
            let policy = match Policy::parse(&mode) {
                Ok(policy) => policy,
                Err(err) => {
                    let attempt = db.begin_archive(lease)?;
                    return db.archive_result(
                        lease,
                        attempt,
                        &item.archive,
                        None,
                        &err.to_string(),
                    );
                }
            };
            if policy != Policy::Unconfigured {
                db.set_policy(
                    lease,
                    policy,
                    folder.as_deref(),
                    account.incoming_key().ok().as_deref(),
                )?;
                item = db.item(id)?;
            }
        }
    }
    if !check_delivery && (item.archive == "complete" || item.archive == "waiting") {
        return Ok(());
    }
    if item.policy == Policy::Unconfigured {
        return Ok(());
    }
    let payload = db.payload(id)?;
    let attempt = db.begin_archive(lease)?;
    if !account
        .incoming_key()
        .is_ok_and(|key| payload.archive_account.as_deref() == Some(&key))
    {
        return db.archive_result(
            lease,
            attempt,
            &item.archive,
            None,
            "Set the original IMAP account before checking its sent mailbox",
        );
    }
    let may_append = !check_delivery && item.policy == Policy::Append && item.archive == "pending";
    let folder = if item.gmail_submission {
        // Gmail applies its system Sent label. A locally remapped folder can also contain a self-copy.
        None
    } else if item.folder.is_some() || account.object_mail() {
        item.folder
    } else {
        match super::roles::load(account) {
            Ok(mapped) => mapped.get(&super::roles::Role::Sent).cloned(),
            Err(error) => {
                return db.archive_result(lease, attempt, &item.archive, None, &error.to_string());
            }
        }
    };
    let gmail_id = if item.gmail_submission {
        db.accepted_gmail_id(&account.incoming_key()?, id)?
    } else {
        None
    };
    let request = json!({"starting":item.archive,"folder":folder,"message_id":payload.message_id,
        "gmail_id":gmail_id,"allow_append":may_append,"mime":if may_append{STANDARD.encode(payload.mime)}else{String::new()}});
    let mut crossed = false;
    let result = conversation(
        account,
        Some(Protocol::Imap),
        "archive",
        &request,
        |event| {
            let Event::Append { folder } = event else {
                bail!("Unexpected IMAP operation")
            };
            ensure!(may_append && !crossed, "Unexpected APPEND");
            db.allow_append(lease, folder)?;
            crossed = true;
            Ok(())
        },
    );
    match result {
        Ok(Event::Archive {
            state,
            folder,
            detail,
        }) => {
            if check_delivery
                && state == "complete"
                && item.delivery == "unknown"
                && item.policy == Policy::Server
                && !item
                    .recipients
                    .iter()
                    .any(|r| matches!(r.state.as_str(), "accepted" | "observed"))
            {
                db.mark_observed(
                    lease,
                    "The server retained a message with this exact Message-ID. The final submission reply is unavailable.",
                )?;
            }
            db.archive_result(lease, attempt, &state, folder.as_deref(), &detail)
        }
        Ok(_) => bail!("Invalid IMAP result"),
        Err(e) => db.archive_result(
            lease,
            attempt,
            if crossed { "unknown" } else { &item.archive },
            None,
            &e.to_string(),
        ),
    }
}
pub(crate) fn submit_queued(account: &Account, id: Uuid) -> Result<Item> {
    let mut db = store(account)?;
    if let Some(lease) = db.acquire(id)? {
        db.release(&lease, false)?;
        schedule::dispatch(account, &mut db, &lease, id)?;
    }
    db.item(id)
}
pub(crate) fn retry_delivery(account: &Account, id: Uuid) -> Result<Item> {
    let mut db = store(account)?;
    let lease = db.acquire(id)?.context("Outbox operation in progress")?;
    ensure!(
        !db.item(id)?.gmail_submission,
        "Retry this message using the Gmail API action"
    );
    db.retry_recipients(&lease, true)?;
    submit(account, &mut db, &lease, id)?;
    if db.item(id)?.archive == "pending" {
        archive(account, &mut db, &lease, id, false)?;
    }
    db.item(id)
}
pub(crate) fn retry_archive(account: &Account, id: Uuid) -> Result<Item> {
    let mut db = store(account)?;
    let lease = db.acquire(id)?.context("Outbox operation in progress")?;
    let waiting = db.item(id)?.archive == "waiting";
    archive(account, &mut db, &lease, id, waiting)?;
    db.item(id)
}
pub(crate) fn reconcile_delivery(account: &Account, id: Uuid) -> Result<Item> {
    let mut db = store(account)?;
    let lease = db.acquire(id)?.context("Outbox operation in progress")?;
    let row = db.item(id)?;
    ensure!(
        row.delivery == "unknown" || row.archive == "unknown",
        "No uncertain result to reconcile"
    );
    archive(account, &mut db, &lease, id, true)?;
    db.item(id)
}
pub(crate) fn flush_outbox(account: &Account) -> Result<Vec<Item>> {
    let mut db = store(account)?;
    let mut out = Vec::new();
    for id in db.ids()?.into_iter().rev() {
        let row = db.item(id)?;
        if row.restore_review {
            out.push(row);
            continue;
        }
        let Some(lease) = db.acquire(id)? else {
            continue;
        };
        db.release(&lease, false)?;
        let row = db.item(id)?;
        if !row.gmail_submission
            && row.delivery != "unknown"
            && row.recipients.iter().any(|r| r.state == "deferred")
        {
            db.retry_recipients(&lease, false)?;
        }
        if !row.gmail_submission && db.item(id)?.delivery == "queued" {
            submit(account, &mut db, &lease, id)?;
        }
        let archived = db.item(id)?.archive;
        if archived == "pending" || archived == "waiting" && account.object_mail() {
            archive(account, &mut db, &lease, id, archived == "waiting")?;
        }
        out.push(db.item(id)?);
    }
    Ok(out)
}
