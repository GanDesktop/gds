use super::{Account, Protocol, roles, worker};
use crate::entities::draft_replica::{Reply, Request};
use anyhow::Result;

pub(crate) fn synchronize(account: &Account, request: &Request) -> Result<Reply> {
    let mappings = roles::load(account)?;
    let input = serde_json::json!({"folder": mappings.get(&roles::Role::Drafts), "account":account.incoming_key()?,
        "sender":account.sender_address(), "request":request});
    Ok(serde_json::from_slice(&worker(
        account,
        Protocol::Imap,
        "draft-replica",
        &serde_json::to_vec(&input)?,
    )?)?)
}

/// A queued draft can be accepted after the compose window has already closed.
pub(crate) fn accepted_sources(account: &Account) -> Result<Vec<String>> {
    if !account.has_outgoing() {
        return Ok(Vec::new());
    }
    Ok(super::outbox_items(account)?
        .into_iter()
        .filter(|row| !row.restore_review && row.delivery == "accepted")
        .filter_map(|row| row.source)
        .collect())
}
