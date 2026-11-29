use super::{Account, Protocol, cache::account_lock, worker};
pub(crate) use crate::entities::sieve::{Active, Site};
use crate::{
    entities::{accounts::Security, sieve::Store},
    shared::data::{data_dir, database_path},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::env;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Script {
    pub name: String,
    pub active: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Listing {
    pub scripts: Vec<Script>,
    pub active: Active,
    pub version: String,
    pub implementation: String,
    pub extensions: Vec<String>,
    #[serde(default)]
    pub rollback: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}
#[derive(Clone)]
pub(crate) enum Selection {
    Revision(String),
    Existing(String),
}
fn store() -> Result<Store> {
    Store::open(&data_dir()?.join("sieve.sqlite3"))
}
fn user(a: &Account) -> String {
    match a {
        Account::Saved(p) => p.settings.imap.user.clone(),
        Account::Environment => env::var("GDS_MAIL_IMAP_USER")
            .or_else(|_| env::var("GDS_MAIL_USER"))
            .unwrap_or_default(),
    }
}
pub(crate) fn site(a: &Account) -> Result<Site> {
    if let Some(site) = store()?.site(&a.incoming_key()?)? {
        return Ok(site);
    }
    let host = match a {
        Account::Saved(p) => p.settings.imap.host.clone(),
        Account::Environment => {
            env::var("GDS_MAIL_IMAP_HOST").context("Configure an IMAP account first")?
        }
    };
    Ok(Site {
        host,
        port: 4190,
        security: Security::Starttls,
    })
}
pub(crate) fn configure(a: &Account, endpoint: Site) -> Result<Site> {
    let key = a.incoming_key()?;
    let _lock = account_lock(&database_path()?, &key)?;
    let target = endpoint.normalize(&user(a))?;
    store()?.set(&key, &target)?;
    Ok(target)
}
fn exchange<T: DeserializeOwned>(a: &Account, site: &Site, mut request: Value) -> Result<T> {
    request["site"] = serde_json::to_value(site)?;
    Ok(serde_json::from_slice(&worker(
        a,
        Protocol::Imap,
        "sieve",
        &serde_json::to_vec(&request)?,
    )?)?)
}
fn listing(a: &Account, site: &Site, db: &Store, key: &str) -> Result<Listing> {
    let mut listing: Listing = exchange(a, site, json!({"action":"list"}))?;
    listing.rollback = db.rollback(key, site, &listing.active)?.is_some();
    Ok(listing)
}
pub(crate) fn list(a: &Account, at: &Site) -> Result<Listing> {
    ensure!(
        site(a)? == *at,
        "ManageSieve settings changed. Reopen the editor"
    );
    listing(a, at, &store()?, &a.incoming_key()?)
}
pub(crate) fn get(a: &Account, at: &Site, name: &str) -> Result<String> {
    ensure!(site(a)? == *at, "ManageSieve settings changed");
    exchange(a, at, json!({"action":"get","name":name}))
}
fn source(text: &str) -> Result<String> {
    let canonical = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n");
    ensure!(
        canonical.len() <= 1024 * 1024 && !canonical.contains('\0'),
        "Sieve scripts must be UTF-8 text up to 1 MiB"
    );
    Ok(canonical)
}
pub(crate) fn check(a: &Account, at: &Site, text: &str) -> Result<Option<String>> {
    ensure!(site(a)? == *at, "ManageSieve settings changed");
    exchange(a, at, json!({"action":"check","text":source(text)?}))
}
pub(crate) fn revision_label(name: &str) -> &str {
    name.rsplit_once('-')
        .filter(|(_, suffix)| suffix.len() == 32 && uuid::Uuid::parse_str(suffix).is_ok())
        .map_or(name, |(label, _)| label)
}
fn unique(name: &str) -> Result<String> {
    let name = name.trim();
    ensure!(
        !name.is_empty()
            && name.chars().count() <= 95
            && !name
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')),
        "Enter a script label of 1–95 characters, without control characters or line breaks"
    );
    Ok(format!("{name}-{}", uuid::Uuid::new_v4().simple()))
}
fn activate(a: &Account, at: &Site, prior: &Active, target: &Active, upload: bool) -> Result<()> {
    let _: Active = exchange(
        a,
        at,
        json!({"action":"activate","expected":{"name":prior.name,"digest":prior.digest},"name":target.name,"text":target.text,"upload":upload}),
    )?;
    Ok(())
}
pub(crate) fn apply(
    a: &Account,
    at: &Site,
    expected: &str,
    mode: Selection,
    text: &str,
) -> Result<Listing> {
    let key = a.incoming_key()?;
    let _lock = account_lock(&database_path()?, &key)?;
    let db = store()?;
    ensure!(site(a)? == *at, "ManageSieve settings changed");
    let previous = listing(a, at, &db, &key)?.active;
    ensure!(
        previous.token()? == expected,
        "The active server script changed; reload it first"
    );
    let (name, data, upload) = match mode {
        Selection::Revision(label) => (unique(&label)?, source(text)?, true),
        Selection::Existing(name) => {
            let server: String = exchange(a, at, json!({"action":"get","name":name}))?;
            ensure!(
                server == text,
                "The selected script changed. Reload before activation"
            );
            (name, server, false)
        }
    };
    let target = Active {
        name: Some(name),
        digest: format!("{:x}", Sha256::digest(data.as_bytes())),
        text: data,
    };
    let warning: Option<String> = exchange(a, at, json!({"action":"check","text":target.text}))?;
    let change = db.prepare(&key, at, &previous, &target)?;
    if let Err(error) = activate(a, at, &previous, &target, upload) {
        if super::monitor::worker_code(&error) == Some(74) {
            db.forget_change(change, &key)?;
        }
        return Err(error);
    }
    let mut next = listing(a, at, &db, &key)?;
    next.warning = warning;
    Ok(next)
}
pub(crate) fn rollback(a: &Account, at: &Site, expected: &str) -> Result<Listing> {
    let key = a.incoming_key()?;
    let _lock = account_lock(&database_path()?, &key)?;
    let db = store()?;
    ensure!(site(a)? == *at, "ManageSieve settings changed");
    let current = listing(a, at, &db, &key)?;
    ensure!(
        current.active.token()? == expected,
        "The active server script changed; reload it first"
    );
    let (id, mut previous) = db
        .rollback(&key, at, &current.active)?
        .context("There is no rollback saved for this active server script")?;
    let mut upload = false;
    if let Some(name) = &previous.name {
        let unchanged = if current.scripts.iter().any(|s| &s.name == name) {
            exchange::<String>(a, at, json!({"action":"get","name":name}))? == previous.text
        } else {
            false
        };
        if !unchanged {
            previous.name = Some(unique("gds-restored")?);
            upload = true;
        }
    }
    activate(a, at, &current.active, &previous, upload)?;
    db.forget_change(id, &key)?;
    listing(a, at, &db, &key)
}
pub(crate) fn clear(account: &str) -> Result<()> {
    let path = data_dir()?.join("sieve.sqlite3");
    if path.exists() {
        Store::open(&path)?.clear(account)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_edits_keep_the_revision_label_and_encode_wire_lines_once() {
        let name = unique("年度-报表").unwrap();
        assert_eq!(revision_label(&name), "年度-报表");
        assert_eq!(revision_label("ops-support"), "ops-support");
        assert_eq!(source("keep;\r\n# ABC\n").unwrap(), "keep;\r\n# ABC\r\n");
        assert!(source("keep;\0").is_err());
        assert!(unique("one\ntwo").is_err());
    }
}
