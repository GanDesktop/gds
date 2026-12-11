//! Explicit HTTPS submission of the same frozen item. Automatic queue processing never sends it again.
use super::*;

pub(crate) fn submit_via_gmail(account: &Account, id: Uuid) -> Result<Item> {
    account.check_gmail_submission_account()?;
    let mut db = store(account)?;
    let lease = db.acquire(id)?.context("Outbox operation in progress")?;
    let payload = db.payload(id)?;
    ensure!(
        payload.archive_account.as_deref() == Some(account.incoming_key()?.as_str()),
        "Select the original Gmail mailbox for this message"
    );
    let attempt = db.begin_gmail(&lease)?;
    let guards = db
        .cloud_links(id)
        .and_then(|links| super::super::cloud::verify(account, &links));
    let _cloud_guards = match guards {
        Ok(guards) => guards,
        Err(error) => {
            db.postpone(&lease, attempt, &format!("Cloud attachment check: {error}"))?;
            return db.item(id);
        }
    };
    // begin_gmail also releases eligible individually rejected recipients on an explicit retry.
    let item = db.item(id)?;
    let addresses: Vec<_> = item.recipients.iter().map(|r| &r.address).collect();
    let request = json!({"sender":payload.sender, "message_id":payload.message_id,
        "recipients":addresses, "mime":STANDARD.encode(payload.mime)});
    let mut crossed = false;
    let result = conversation(
        account,
        Some(Protocol::Smtp),
        "gmail-submit",
        &request,
        |event| {
            let Event::Envelope {
                recipients,
                will_send: true,
            } = event
            else {
                bail!("Unexpected Gmail API operation")
            };
            ensure!(
                !crossed && recipients.iter().all(|r| r.state == "ready"),
                "Invalid Gmail recipient snapshot"
            );
            account.check_gmail_submission_account()?;
            db.envelope(&lease, attempt, true, recipients)?;
            crossed = true;
            Ok(())
        },
    );
    match result {
        Ok(Event::Result {
            state,
            code,
            detail,
            gmail_id,
            ..
        }) => {
            let outcome = match state.as_str() {
                "accepted" if crossed && (200..300).contains(&code) => {
                    if let Some(gmail_id) = gmail_id.filter(|id| {
                        !id.is_empty()
                            && id.len() <= 128
                            && id
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
                    }) {
                        db.end_submission(
                            &lease,
                            attempt,
                            Final::GmailAccepted(code, &gmail_id),
                            &detail,
                        )?;
                        archive(account, &mut db, &lease, id, false)?;
                        return db.item(id);
                    }
                    Final::Unknown
                }
                "deferred" if crossed && matches!(code, 403 | 429) => Final::Deferred(code),
                "rejected" if !crossed || ((400..500).contains(&code) && code != 408) => {
                    Final::Rejected(code)
                }
                _ if crossed => Final::Unknown,
                _ => {
                    db.postpone(&lease, attempt, &detail)?;
                    return db.item(id);
                }
            };
            db.end_submission(&lease, attempt, outcome, &detail)?;
        }
        result => {
            let detail = result.err().map_or_else(
                || "Unexpected Gmail API worker response".to_owned(),
                |e| e.to_string(),
            );
            if crossed {
                db.end_submission(&lease, attempt, Final::Unknown, &detail)?;
            } else {
                db.postpone(&lease, attempt, &detail)?;
            }
        }
    }
    db.item(id)
}
