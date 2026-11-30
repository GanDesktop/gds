//! Keep named profiles in SQLite and put their independent IMAP and SMTP passwords
//! in a versioned Secret Service item. Reading metadata never prompts for a password.
pub(crate) mod discovery;
pub(crate) mod oauth;
pub(crate) mod pop3;
use std::{
    fs::{File, OpenOptions},
    os::unix::fs::OpenOptionsExt,
    process::Command,
};

use crate::shared::keyring::{keyring, keyring_operation};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::accounts::{Profile, Profiles, Settings},
    features::transport::{self, Account, Protocol},
    shared::data::data_dir,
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

fn stored<T: serde::de::DeserializeOwned>(profile: &Profile) -> Result<T> {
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

fn put(profile: &Profile, credential_value: &impl Serialize, replace: bool) -> Result<()> {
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

fn clean_retired(store: &Profiles) -> Result<()> {
    for (profile, credential) in store.retired()? {
        erase(&profile, &credential)?;
        store.clear_retired(&credential)?;
    }
    Ok(())
}

fn mutation_lock() -> Result<File> {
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

pub(crate) fn registry() -> Result<Profiles> {
    Profiles::open(&data_dir()?)
}

pub(crate) fn save(
    previous: Option<&Profile>,
    mut settings: Settings,
    mut replacement: Passwords,
) -> Result<Profile> {
    settings.normalize()?;
    if (settings.jmap.is_some() || settings.ews.is_some()) && !replacement.imap.is_empty() {
        replacement.smtp.clone_from(&replacement.imap);
    }
    if settings.oauth.is_some() || previous.is_some_and(|p| p.settings.oauth.is_some()) {
        ensure!(
            previous.is_some_and(|old| old.settings.oauth == settings.oauth
                && old.settings.from == settings.from
                && old.settings.imap == settings.imap
                && old.settings.smtp == settings.smtp
                && !old.credential.is_nil())
                && replacement.imap.is_empty()
                && replacement.smtp.is_empty(),
            "Use browser sign-in to authorize changed OAuth settings"
        );
    }
    let _lock = mutation_lock()?;
    let network_changed = previous.is_some_and(|old| {
        old.settings.network.authenticated && !settings.network.same_proxy(&old.settings.network)
    }) || settings.network.authenticated
        && previous.is_none_or(|p| !settings.network.same_proxy(&p.settings.network));
    let needs_new = previous.is_none()
        || !replacement.imap.is_empty()
        || !replacement.smtp.is_empty()
        || replacement.proxy.is_some()
        || network_changed;
    if let Some(old) = previous {
        ensure!(
            old.settings.jmap == settings.jmap && old.settings.same_ews_destination(&settings)
                || !replacement.imap.is_empty() && !replacement.smtp.is_empty(),
            "Enter the password again for the changed mail service"
        );
        for (old_endpoint, new_endpoint, given) in [
            (&old.settings.imap, &settings.imap, &replacement.imap),
            (&old.settings.smtp, &settings.smtp, &replacement.smtp),
        ] {
            ensure!(
                old_endpoint == new_endpoint || !given.is_empty(),
                "Enter the password again for the changed server or login"
            );
        }
    }
    let secret = if needs_new {
        let proxy = route(previous, &settings.network, replacement.proxy.take())?.login;
        if settings.oauth.is_some() {
            let mut value: serde_json::Value =
                stored(previous.context("Use browser sign-in for this account")?)?;
            value["proxy"] = serde_json::to_value(proxy)?;
            Some(value)
        } else {
            if let Some(old) = previous.filter(|p| !p.credential.is_nil())
                && (replacement.imap.is_empty() || replacement.smtp.is_empty())
            {
                let saved = passwords(old)?;
                if replacement.imap.is_empty() {
                    replacement.imap = saved.imap
                }
                if replacement.smtp.is_empty() {
                    replacement.smtp = saved.smtp
                }
            }
            ensure!(
                !replacement.imap.is_empty() && !replacement.smtp.is_empty(),
                "Enter both IMAP and SMTP passwords"
            );
            ensure!(
                !replacement
                    .imap
                    .chars()
                    .chain(replacement.smtp.chars())
                    .any(|c| matches!(c, '\0' | '\r' | '\n')),
                "Passwords may not contain control characters"
            );
            replacement.proxy = proxy;
            Some(serde_json::to_value(replacement)?)
        }
    } else {
        None
    };
    let mut profile = Profile {
        id: previous.map_or_else(Uuid::new_v4, |p| p.id),
        revision: previous.map_or(0, |p| p.revision),
        enabled: previous.is_none_or(|p| p.enabled),
        credential: previous
            .filter(|_| !needs_new)
            .map_or_else(Uuid::new_v4, |p| p.credential),
        settings,
    };
    let mut store = registry()?;
    clean_retired(&store)?;
    if let Some(secret) = secret {
        store.stage_credential(&profile)?;
        put(&profile, &secret, false)?;
    }
    if let Err(error) = store.save(&profile) {
        if needs_new {
            clean_retired(&store)?;
        }
        return Err(error);
    }
    profile.revision += 1;
    clean_retired(&store).context("Account saved; previous keyring entry still needs cleanup")?;
    Ok(profile)
}

pub(crate) fn set_enabled(previous: &Profile, enabled: bool) -> Result<Profile> {
    ensure!(
        !enabled || !previous.credential.is_nil(),
        "Authorize this account before enabling connections"
    );
    let _lock = mutation_lock()?;
    let mut profile = previous.clone();
    profile.enabled = enabled;
    registry()?.save(&profile)?;
    profile.revision += 1;
    Ok(profile)
}

pub(crate) fn remove_with_cache(profile: &Profile, clear_received_cache: bool) -> Result<()> {
    let _lock = mutation_lock()?;
    let mut store = registry()?;
    store.remove(profile.id, profile.revision)?;
    if clear_received_cache {
        clear_removed(&store, profile.id)?;
    }
    clean_retired(&store)
        .context("Account removed; unlock the keyring to finish deleting credentials")
}

fn clear_removed(store: &Profiles, id: Uuid) -> Result<()> {
    ensure!(
        !store.list()?.iter().any(|p| p.id == id),
        "Remove the account before clearing its received data"
    );
    for (incoming, _) in store.storage(id)? {
        transport::purge_received(&incoming)?;
        crate::features::workspace::clear_account(&incoming)?;
    }
    store.forget_storage(id)
}

pub(crate) fn cleanup_credentials(clear_received: Option<Uuid>) -> Result<()> {
    let _lock = mutation_lock()?;
    let store = registry()?;
    if let Some(id) = clear_received {
        clear_removed(&store, id)?;
    }
    clean_retired(&store)
}

/// Authenticate only the selected endpoint. A saved password is only reusable with
/// its original hostname, port, encryption mode and username.
pub(crate) fn test_connection(
    previous: Option<&Profile>,
    settings: &Settings,
    replacement: &Passwords,
    protocol: Protocol,
) -> Result<()> {
    if let Some(g) = settings.graph() {
        let p = previous.context("Authorize Graph in your system browser before testing")?;
        ensure!(
            p.settings.graph() == Some(g) && p.settings.imap.user == settings.imap.user,
            "Sign in again before testing a changed Graph account"
        );
        let (token, scope) = self::oauth::access(p)?;
        let mut cmd =
            Command::new(std::env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into()));
        transport::graph::configure(
            &mut cmd,
            settings,
            &token,
            &scope.unwrap_or_else(|| g.scopes()),
            &p.storage_key(true),
        )?;
        route(previous, &settings.network, replacement.proxy.clone())?.configure(&mut cmd)?;
        transport::worker_command(
            cmd,
            match protocol {
                Protocol::Imap => "test-imap",
                Protocol::Smtp => "test-smtp",
            },
            b"{}",
        )?;
        return Ok(());
    }
    let (mut endpoint, given, operation) = match protocol {
        Protocol::Imap => (settings.imap.clone(), &replacement.imap, "test-imap"),
        Protocol::Smtp => (settings.smtp.clone(), &replacement.smtp, "test-smtp"),
    };
    endpoint.normalize()?;
    let oauth = previous.is_some_and(|p| p.settings.oauth.is_some());
    let secret = if oauth {
        let p = previous.context("Missing OAuth account")?;
        let saved = match protocol {
            Protocol::Imap => &p.settings.imap,
            Protocol::Smtp => &p.settings.smtp,
        };
        ensure!(
            given.is_empty() && saved == &endpoint,
            "Use browser sign-in again before testing a different OAuth mailbox"
        );
        self::oauth::token(p)?
    } else if given.is_empty() {
        let prior = previous.context("Enter the password to test this connection")?;
        let saved_endpoint = match protocol {
            Protocol::Imap => &prior.settings.imap,
            Protocol::Smtp => &prior.settings.smtp,
        };
        ensure!(
            saved_endpoint == &endpoint
                && prior.settings.jmap == settings.jmap
                && prior.settings.same_ews_destination(settings),
            "Enter the password again for the changed server or login"
        );
        let saved = passwords(prior)?;
        match protocol {
            Protocol::Imap => saved.imap,
            Protocol::Smtp => saved.smtp,
        }
    } else {
        ensure!(
            !given.chars().any(|c| matches!(c, '\r' | '\n' | '\0')),
            "Invalid password"
        );
        given.to_owned()
    };
    let mut cmd =
        Command::new(std::env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into()));
    if settings.ews.is_some() {
        let key = previous
            .map(|p| p.storage_key(true))
            .unwrap_or_else(|| format!("test:{:?}", settings.ews));
        transport::ews::configure(&mut cmd, settings, &secret, &key)?;
    } else if let Some(j) = &settings.jmap {
        transport::jmap::configure(&mut cmd, j, &secret, "account-test")?;
    } else {
        Account::set_worker(&mut cmd, protocol, &endpoint, secret, &settings.from);
    }
    if oauth {
        cmd.env(format!("GDS_MAIL_{}_AUTH", protocol.name()), "xoauth2");
    }
    route(previous, &settings.network, replacement.proxy.clone())?.configure(&mut cmd)?;
    transport::worker_command(cmd, operation, b"")?;
    Ok(())
}
