use super::*;
use crate::entities::outbox::schedule::Choice;
use chrono::Utc;

pub(crate) fn queue_with_choice(
    account: &Account,
    message: &Outgoing,
    source: Option<&str>,
    choice: Choice,
) -> Result<Item> {
    queue_clouds_with_choice(account, message, source, choice, vec![])
}
pub(crate) fn queue_clouds_with_choice(
    account: &Account,
    message: &Outgoing,
    source: Option<&str>,
    choice: Choice,
    clouds: Vec<crate::entities::cloud::Seal>,
) -> Result<Item> {
    if let Choice::At(plan) = &choice {
        plan.future()?;
    }
    let snapshot = freeze(account, message, clouds)?;
    let (mode, folder) = account.sent_copy_settings();
    let mut db = store(account)?;
    let id = db.enqueue_choice(
        snapshot,
        source,
        account.incoming_key().ok().as_deref(),
        Policy::parse(mode.as_deref().unwrap_or(""))?,
        folder.as_deref(),
        choice,
    )?;
    db.item(id)
}
pub(crate) fn cancel_scheduled(account: &Account, id: Uuid) -> Result<Item> {
    let mut db = store(account)?;
    let lease = db
        .acquire(id)?
        .context("Submission is in progress. Check the outbox before taking further action.")?;
    db.cancel_hold(&lease)
}
pub(crate) fn send_scheduled_now(account: &Account, id: Uuid) -> Result<Item> {
    let mut db = store(account)?;
    if let Some(lease) = db.acquire(id)? {
        db.release(&lease, true)?;
        dispatch(account, &mut db, &lease, id)?;
    }
    db.item(id)
}
/// Return the earliest next wake and accounts whose durable queue changed. No secrets are
/// requested until a due item matches an enabled account's original SMTP storage key.
pub(crate) fn service_schedules() -> Result<(i64, Vec<String>)> {
    let now = Utc::now().timestamp();
    let mut next = now + 5;
    let plans = Store::upcoming(&data_dir()?)?;
    let mut due = Vec::new();
    for (key, id, at) in plans {
        if at <= now {
            due.push((key, id));
        } else {
            next = next.min(at);
        }
    }
    if due.is_empty() {
        return Ok((next, vec![]));
    }
    let mut accounts: Vec<_> = crate::entities::accounts::registry()?
        .list()?
        .into_iter()
        .filter(|p| p.enabled)
        .map(|p| Account::Saved(p.into()))
        .collect();
    if Account::Environment.has_outgoing() {
        accounts.push(Account::Environment);
    }
    let accounts: std::collections::HashMap<_, _> = accounts
        .into_iter()
        .filter_map(|a| Some((a.sender_key().ok()?, a)))
        .collect();
    let mut changed = Vec::new();
    for (key, id) in due {
        let Some(account) = accounts.get(&key) else {
            continue;
        };
        let mut db = store(account)?;
        if db.item(id)?.restore_review {
            continue;
        }
        let Some(lease) = db.acquire(id)? else {
            continue;
        };
        if !db.claim_due(id)? {
            continue;
        }
        db.release(&lease, false)?;
        let row = db.item(id)?;
        if row.gmail_submission {
            continue;
        }
        if row.delivery == "deferred" {
            db.retry_recipients(&lease, false)?;
        }
        if db.item(id)?.delivery == "queued" {
            dispatch(account, &mut db, &lease, id)?;
            if !changed.contains(&key) {
                changed.push(key);
            }
        }
    }
    Ok((next, changed))
}

pub(super) fn dispatch(
    account: &Account,
    db: &mut Store,
    lease: &crate::entities::outbox::Lease,
    id: Uuid,
) -> Result<()> {
    let item = db.item(id)?;
    if item.delivery == "queued" {
        ensure!(
            !item.gmail_submission,
            "This message uses Gmail API. Use the explicit Gmail submission action."
        );
        submit(account, db, lease, id)?;
    }
    if db.item(id)?.archive == "pending" {
        archive(account, db, lease, id, false)?;
    }
    Ok(())
}
