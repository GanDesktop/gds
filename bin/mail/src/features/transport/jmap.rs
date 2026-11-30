//! JMAP Core, Mail and Submission transport. Saved and environment accounts use
//! the same HTTP worker, native MIME cache and durable outbox.
use super::{Account, Protocol};
use crate::{entities::accounts::jmap::Jmap, shared::data::data_dir};
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::{env, process::Command};

pub(super) const SCRIPT: &str = concat!(
    include_str!("object_cache.py"),
    "\n",
    include_str!("jmap/session.py"),
    "\n",
    include_str!("jmap/state.py"),
    "\n",
    include_str!("jmap/actions.py"),
    "\n",
    include_str!("jmap/dispatch.py")
);

pub(super) fn environment() -> Option<Jmap> {
    Some(Jmap {
        bearer: env::var("GDS_MAIL_JMAP_AUTH").is_ok_and(|v| v == "bearer"),
        session_url: env::var("GDS_MAIL_JMAP_URL")
            .ok()
            .filter(|s| !s.is_empty())?,
        user: env::var("GDS_MAIL_JMAP_USER")
            .or_else(|_| env::var("GDS_MAIL_USER"))
            .unwrap_or_default(),
        account_id: env::var("GDS_MAIL_JMAP_ACCOUNT")
            .ok()
            .filter(|s| !s.is_empty()),
    })
}
pub(super) fn key(j: &Jmap, p: Protocol) -> Result<String> {
    j.endpoint()?;
    Ok(serde_json::to_string(&(
        match p {
            Protocol::Imap => "JMAP Mail",
            Protocol::Smtp => "JMAP Submission",
        },
        url::Url::parse(&j.session_url)?.to_string(),
        &j.user,
        &j.account_id,
    ))?)
}
pub(super) fn mirror_path(key: &str) -> Result<std::path::PathBuf> {
    Ok(data_dir()?.join(format!("jmap-{:x}.sqlite3", Sha256::digest(key.as_bytes()))))
}
pub(crate) fn configure(cmd: &mut Command, j: &Jmap, password: &str, key: &str) -> Result<()> {
    j.endpoint()?;
    for (k, _) in env::vars_os() {
        if k.as_encoded_bytes().starts_with(b"GDS_MAIL_") {
            cmd.env_remove(k);
        }
    }
    cmd.env("GDS_MAIL_JMAP_URL", &j.session_url)
        .env(
            "GDS_MAIL_JMAP_AUTH",
            if j.bearer { "bearer" } else { "basic" },
        )
        .env("GDS_MAIL_JMAP_USER", &j.user)
        .env("GDS_MAIL_JMAP_PASSWORD", password)
        .env("GDS_MAIL_JMAP_MIRROR", mirror_path(key)?);
    if let Some(id) = &j.account_id {
        cmd.env("GDS_MAIL_JMAP_ACCOUNT", id);
    }
    Ok(())
}
pub(super) fn configured(cmd: &Command) -> bool {
    cmd.get_envs()
        .any(|(k, v)| k == "GDS_MAIL_JMAP_URL" && v.is_some())
}
pub(crate) fn session(account: &Account) -> Result<serde_json::Value> {
    ensure!(
        account.jmap().is_some(),
        "Select or configure a JMAP account"
    );
    Ok(serde_json::from_slice(&super::worker(
        account,
        Protocol::Imap,
        "session",
        b"{}",
    )?)?)
}
