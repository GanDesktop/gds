use crate::{
    entities::inbox::{
        Store,
        conversation::{Location, OptionKind, Summary, Thread},
    },
    shared::data::database_path,
};
use anyhow::{Context, Result};

#[derive(Clone)]
pub(crate) enum Lookup {
    Location(Location),
    Token(String),
}
fn store(account: &str) -> Result<Store> {
    let mut db = Store::open(&database_path()?)?;
    db.prepare_conversations(account)?;
    Ok(db)
}
pub(crate) fn read(account: &str, target: &Lookup, baseline: Option<i64>) -> Result<Thread> {
    let mut db = store(account)?;
    let token = match target {
        Lookup::Location(location) => db.conversation_node(account, location)?,
        Lookup::Token(token) => token.clone(),
    };
    db.conversation(account, &token, baseline, true)?
        .context("Conversation is no longer available in the local mailbox")
}
pub(crate) fn watched(account: &str) -> Result<Vec<Summary>> {
    store(account)?.watched_conversations(account)
}
pub(crate) fn setting(
    account: &str,
    node: &str,
    kind: OptionKind,
    enabled: bool,
    baseline: i64,
) -> Result<Thread> {
    let mut db = store(account)?;
    db.set_conversation_option(account, node, kind, enabled)?;
    db.conversation(account, node, Some(baseline), true)?
        .context("Conversation is no longer available in the local mailbox")
}

pub(crate) fn notices(account: &str) -> Result<Vec<String>> {
    let notices = Store::open(&database_path()?)?.conversation_notices(account)?;
    Ok(
        if notices.is_empty()
            || crate::features::workspace::allows(
                account,
                crate::features::workspace::Notice::Watched,
            )
        {
            notices
        } else {
            Vec::new()
        },
    )
}
