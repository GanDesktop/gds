//! Exchange Server SOAP transport. Only the saved EWS endpoint receives the IIS password.
use super::{Account, Protocol};
use crate::{
    entities::accounts::{Settings, ews::Ews},
    shared::data::data_dir,
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{env, process::Command};

pub(super) const SCRIPT: &str = concat!(
    include_str!("object_cache.py"),
    "\n",
    include_str!("ews/soap.py"),
    "\n",
    include_str!("ews/sync.py"),
    "\n",
    include_str!("ews/operations.py")
);
pub(super) fn path(key: &str) -> Result<std::path::PathBuf> {
    Ok(data_dir()?.join(format!("ews-{:x}.sqlite3", Sha256::digest(key.as_bytes()))))
}
pub(crate) fn configure(
    cmd: &mut Command,
    settings: &Settings,
    secret: &str,
    key: &str,
) -> Result<()> {
    let cfg = settings.ews.as_ref().context("Missing EWS profile")?;
    cfg.endpoint()?;
    let addresses = mailparse::addrparse(&settings.from)?;
    let [mailparse::MailAddr::Single(owner)] = &addresses[..] else {
        anyhow::bail!("Enter the SMTP address of your Exchange mailbox")
    };
    for (k, _) in env::vars_os() {
        if k.as_encoded_bytes().starts_with(b"GDS_MAIL_") {
            cmd.env_remove(k);
        }
    }
    cmd.env("GDS_MAIL_EWS_CONFIG", serde_json::to_string(cfg)?)
        .env("GDS_MAIL_EWS_OWNER", &owner.addr)
        .env("GDS_MAIL_EWS_PASSWORD", secret)
        .env("GDS_MAIL_EWS_STORE", path(key)?);
    Ok(())
}
pub(super) fn configured(cmd: &Command) -> bool {
    cmd.get_envs()
        .any(|(k, v)| k == "GDS_MAIL_EWS_CONFIG" && v.is_some())
}
pub(crate) fn session(account: &Account) -> Result<serde_json::Value> {
    ensure!(
        account.ews().is_some(),
        "Select an on-premises Exchange EWS profile"
    );
    Ok(serde_json::from_slice(&super::worker(
        account,
        Protocol::Imap,
        "session",
        b"{}",
    )?)?)
}
impl Account {
    pub(crate) fn ews(&self) -> Option<&Ews> {
        match self {
            Self::Saved(p) => p.settings.ews.as_ref(),
            Self::Environment => None,
        }
    }
    pub(crate) fn object_mail(&self) -> bool {
        self.ews().is_some() || self.graph().is_some() || self.jmap().is_some()
    }
}
