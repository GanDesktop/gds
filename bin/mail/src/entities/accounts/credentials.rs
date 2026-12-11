//! Versioned credentials and network routes for a saved account.
pub(crate) mod oauth;
pub(crate) mod pop3;
use super::{Profile, Profiles};
use crate::shared::{
    data::data_dir,
    keyring::{keyring, keyring_operation},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    os::unix::fs::OpenOptionsExt,
};
#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Passwords {
    pub imap: String,
    pub smtp: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<ProxyLogin>,
}

use crate::shared::network::{Network, ProxyLogin, Route};

#[derive(Deserialize)]
struct ProxyCredential {
    #[serde(default)]
    proxy: Option<ProxyLogin>,
}

pub(crate) fn route(
    previous: Option<&Profile>,
    network: &Network,
    supplied: Option<ProxyLogin>,
) -> Result<Route> {
    network.validate()?;
    let login = if network.authenticated {
        let login = if let Some(given) = supplied {
            given
        } else {
            let p = previous
                .filter(|p| !p.credential.is_nil() && network.same_proxy(&p.settings.network))
                .context("Enter the proxy credentials for this server")?;
            stored::<ProxyCredential>(p)?
                .proxy
                .context("Proxy credentials are missing from the desktop keyring")?
        };
        login.validate()?;
        Some(login)
    } else {
        ensure!(
            supplied.is_none(),
            "Choose an authenticated manual proxy before entering proxy credentials"
        );
        None
    };
    Ok(Route {
        network: network.clone(),
        login,
    })
}

const SCHEMA: &str = "io.github.GanDesktop.Mail.Account";
fn attributes<'a>(profile: &'a str, credential: &'a str) -> [(&'static str, &'a str); 3] {
    [
        ("xdg:schema", SCHEMA),
        ("profile", profile),
        ("credential", credential),
    ]
}

pub(crate) fn stored<T: serde::de::DeserializeOwned>(profile: &Profile) -> Result<T> {
    let profile_id = profile.id.to_string();
    let credential = profile.credential.to_string();
    keyring_operation(async {
        let ring = keyring().await?;
        let items = ring
            .search_items(&attributes(&profile_id, &credential))
            .await?;
        let item = items
            .first()
            .context("No keyring credentials for this account. Edit the account to replace them")?;
        item.unlock().await?;
        let secret = item.secret().await?;
        serde_json::from_slice(secret.as_bytes())
            .context("Unreadable account credentials in the keyring")
    })
}

pub(crate) fn passwords(profile: &Profile) -> Result<Passwords> {
    ensure!(
        profile.settings.oauth.is_none(),
        "Use browser sign-in for this account"
    );
    stored(profile)
}

pub(crate) fn put(
    profile: &Profile,
    credential_value: &impl Serialize,
    replace: bool,
) -> Result<()> {
    let profile_id = profile.id.to_string();
    let credential = profile.credential.to_string();
    keyring_operation(async {
        let ring = keyring().await?;
        ring.create_item(
            &format!("GDS Mail · {}", profile.settings.name),
            &attributes(&profile_id, &credential),
            oo7::Secret::blob(serde_json::to_vec(credential_value)?),
            replace,
        )
        .await?;
        Ok(())
    })
}

fn erase(profile: &str, credential: &str) -> Result<()> {
    keyring_operation(async {
        let ring = keyring().await?;
        ring.delete(&attributes(profile, credential)).await?;
        Ok(())
    })
}

pub(crate) fn clean_retired(store: &Profiles) -> Result<()> {
    for (profile, credential) in store.retired()? {
        erase(&profile, &credential)?;
        store.clear_retired(&credential)?;
    }
    Ok(())
}

pub(crate) fn mutation_lock() -> Result<File> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(data_dir()?.join("accounts.lock"))?;
    lock.lock().context("Could not lock account settings")?;
    Ok(lock)
}
