//! OAuth-only Microsoft Graph mail transport, including delegated shared mailboxes.
use super::{Account, Protocol};
use crate::{
    entities::accounts::{Settings, graph::Graph},
    shared::data::data_dir,
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{env, process::Command};

pub(super) const SCRIPT: &str = concat!(
    include_str!("object_cache.py"),
    "\n",
    include_str!("graph/http.py"),
    "\n",
    include_str!("graph/delta.py"),
    "\n",
    include_str!("graph/operations.py")
);
pub(super) fn path(key: &str) -> Result<std::path::PathBuf> {
    Ok(data_dir()?.join(format!(
        "graph-{:x}.sqlite3",
        Sha256::digest(key.as_bytes())
    )))
}
pub(crate) fn configure(
    cmd: &mut Command,
    settings: &Settings,
    token: &str,
    scope: &str,
    key: &str,
) -> Result<()> {
    let g = settings.graph().context("Missing Graph profile")?;
    g.validate()?;
    for (k, _) in env::vars_os() {
        if k.as_encoded_bytes().starts_with(b"GDS_MAIL_") {
            cmd.env_remove(k);
        }
    }
    cmd.env("GDS_MAIL_GRAPH_URL", g.api())
        .env("GDS_MAIL_GRAPH_CONFIG", serde_json::to_string(g)?)
        .env("GDS_MAIL_GRAPH_OWNER", &settings.imap.user)
        .env("GDS_MAIL_GRAPH_TOKEN", token)
        .env("GDS_MAIL_GRAPH_SCOPES", scope)
        .env("GDS_MAIL_GRAPH_STORE", path(key)?);
    if let Some(mailbox) = &g.mailbox {
        cmd.env("GDS_MAIL_GRAPH_MAILBOX", mailbox);
    }
    Ok(())
}
pub(super) fn configured(cmd: &Command) -> bool {
    cmd.get_envs()
        .any(|(k, v)| k == "GDS_MAIL_GRAPH_URL" && v.is_some())
}
pub(crate) fn session(account: &Account) -> Result<serde_json::Value> {
    ensure!(
        account.graph().is_some(),
        "Select a saved Exchange Online Graph account"
    );
    Ok(serde_json::from_slice(&super::worker(
        account,
        Protocol::Imap,
        "session",
        b"{}",
    )?)?)
}
impl Account {
    pub(crate) fn graph(&self) -> Option<&Graph> {
        match self {
            Self::Saved(p) => p.settings.graph(),
            Self::Environment => None,
        }
    }
}
