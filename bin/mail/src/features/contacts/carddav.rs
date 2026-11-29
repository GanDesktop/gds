//! Merge complete CardDAV snapshots with local edits. A collection lock serializes independent windows.
mod wire;
use super::book;
use crate::{
    entities::contacts::{
        Book,
        dav::{Access, Card, Change, Fields, Remote, Source},
    },
    shared::{
        data::data_dir,
        keyring::{keyring, keyring_operation},
    },
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    os::unix::fs::OpenOptionsExt,
    process::Command,
};
use url::{Host, Url};
use uuid::Uuid;
pub(crate) use wire::status as http_status;

pub(crate) type Network<'a> = &'a dyn Fn(&mut Command) -> Result<()>;
const SCHEMA: &str = "io.github.GanDesktop.Mail.CardDAV";
fn attributes(id: &str) -> [(&str, &str); 2] {
    [("xdg:schema", SCHEMA), ("collection", id)]
}
fn secret(source: &Source) -> Result<String> {
    if source.login.is_empty() {
        return Ok(String::new());
    }
    let slot = book()?.dav_credential_slot(&source.id)?;
    keyring_operation(async {
        let ring = keyring().await?;
        let list = ring.search_items(&attributes(&slot)).await?;
        let item = list
            .first()
            .context("Reconnect the directory to store its password")?;
        item.unlock().await?;
        Ok(String::from_utf8(item.secret().await?.as_bytes().to_vec())?)
    })
}
fn store_secret(s: &Source, value: &str) -> Result<()> {
    if s.login.is_empty() {
        return Ok(());
    }
    let slot = book()?.dav_credential_slot(&s.id)?;
    keyring_operation(async {
        keyring()
            .await?
            .create_item(
                &format!("GDS Mail · CardDAV · {}", s.label),
                &attributes(&slot),
                oo7::Secret::blob(value.as_bytes()),
                true,
            )
            .await?;
        Ok(())
    })
}
fn erase(s: &Source) -> Result<()> {
    if s.login.is_empty() {
        return Ok(());
    }
    let slot = book()?.dav_credential_slot(&s.id)?;
    keyring_operation(async {
        keyring().await?.delete(&attributes(&slot)).await?;
        Ok(())
    })
}
fn lock(id: &str) -> Result<File> {
    let id = Uuid::parse_str(id)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(data_dir()?.join(format!("carddav-{id}.lock")))?;
    file.lock()?;
    Ok(file)
}
fn find(db: &Book, owner: &str, id: &str) -> Result<Source> {
    db.dav_sources(owner)?
        .into_iter()
        .find(|s| s.id == id)
        .context("Directory is unavailable for this account")
}
fn collection_url(value: &str) -> Result<String> {
    let mut url = Url::parse(value.trim())?;
    let local = matches!(url.host(),Some(Host::Ipv4(ip)) if ip.is_loopback())
        || matches!(url.host(),Some(Host::Ipv6(ip)) if ip.is_loopback());
    ensure!(
        url.host().is_some() && (url.scheme() == "https" || url.scheme() == "http" && local),
        "Use HTTPS or a loopback test server"
    );
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "Enter credentials separately from the collection URL"
    );
    if !url.path().ends_with('/') {
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("Invalid collection URL"))?
            .push("");
    }
    Ok(url.into())
}
pub(crate) fn add(
    owner: &str,
    label: &str,
    url: &str,
    login: &str,
    password: &str,
    network: Network<'_>,
) -> Result<String> {
    let label = label.trim();
    let login = login.trim();
    ensure!(
        !label.is_empty() && !label.chars().any(char::is_control),
        "Enter the directory name"
    );
    ensure!(
        !login.contains(':')
            && !login.chars().any(char::is_control)
            && login.is_empty() == password.is_empty(),
        "Enter both login and password, or leave both blank for anonymous access"
    );
    let source = Source {
        id: Uuid::new_v4().to_string(),
        label: label.into(),
        url: collection_url(url)?,
        login: login.into(),
        blocked: false,
        read_only: false,
    };
    let client = wire::Client {
        source: &source,
        password,
        network,
    };
    let mut db = book()?;
    let snapshot = client.snapshot(&[])?;
    store_secret(&source, password)?;
    if let Err(error) = db.dav_add(owner, &source, snapshot) {
        erase(&source)?;
        return Err(error);
    }
    Ok(source.id)
}
pub(crate) fn reconnect(owner: &str, id: &str, password: &str, network: Network<'_>) -> Result<()> {
    let _guard = lock(id)?;
    let mut db = book()?;
    let s = find(&db, owner, id)?;
    ensure!(
        s.login.is_empty() == password.is_empty(),
        "Enter the directory password"
    );
    let client = wire::Client {
        source: &s,
        password,
        network,
    };
    let snapshot = client.snapshot(&db.dav_cards(id)?)?;
    store_secret(&s, password)?;
    db.dav_observe(id, snapshot)?;
    db.dav_access(id, Access::Available)
}
pub(crate) fn forget(owner: &str, id: &str) -> Result<()> {
    let _guard = lock(id)?;
    let db = book()?;
    let source = find(&db, owner, id)?;
    ensure!(
        !db.dav_cards(id)?.iter().any(|c| c.pending.is_some()),
        "Synchronize or discard pending edits before removing the directory"
    );
    erase(&source)?;
    db.dav_forget(id)
}
pub(crate) enum Edit<'a> {
    Create(Fields),
    Change(&'a str, i64, Change),
    Resolve(&'a str, i64, bool),
}
pub(crate) fn edit(owner: &str, id: &str, edit: Edit<'_>) -> Result<String> {
    let _guard = lock(id)?;
    let db = book()?;
    let s = find(&db, owner, id)?;
    ensure!(
        !s.read_only || matches!(edit, Edit::Resolve(..)),
        "Directory write permission is unavailable"
    );
    match edit {
        Edit::Create(fields) => db.dav_create(&s, fields),
        Edit::Change(href, rev, change) => {
            db.dav_edit(id, href, rev, change)?;
            Ok(href.into())
        }
        Edit::Resolve(href, rev, local) => {
            db.dav_resolve(id, href, rev, local)?;
            Ok(href.into())
        }
    }
}
pub(crate) fn synchronize(owner: &str, id: &str, network: Network<'_>) -> Result<()> {
    let _guard = lock(id)?;
    let mut db = book()?;
    let source = find(&db, owner, id)?;
    ensure!(
        !source.blocked,
        "Directory access paused. Reconnect to check permission"
    );
    let password = secret(&source)?;
    let client = wire::Client {
        source: &source,
        password: &password,
        network,
    };
    let result = (|| {
        let snapshot = client.snapshot(&db.dav_cards(id)?)?;
        db.dav_observe(id, snapshot)?;
        if source.read_only {
            return Ok(());
        }
        for card in db.dav_cards(id)? {
            if card.pending.is_none() || card.conflict {
                continue;
            }
            match client.submit(&card) {
                Ok(next) => db.dav_ack(id, &card, next.as_ref())?,
                Err(err) if matches!(wire::status(&err), Some(404 | 409 | 412)) => {
                    let snapshot = client.snapshot(&db.dav_cards(id)?)?;
                    db.dav_observe(id, snapshot)?;
                    // A 409 can denote a UID collision at another resource URL.
                    if db
                        .dav_cards(id)?
                        .iter()
                        .any(|r| r.href == card.href && r.pending.is_some() && !r.conflict)
                    {
                        return Err(err);
                    }
                }
                Err(err) if matches!(wire::status(&err), Some(401 | 403)) => {
                    let snapshot = client.snapshot(&db.dav_cards(id)?)?;
                    db.dav_observe(id, snapshot)?;
                    db.dav_access(id, Access::ReadOnly)?;
                    bail!("Directory is readable but refused a write. Local edits are kept");
                }
                Err(err) => return Err(err),
            }
        }
        Ok(())
    })();
    if let Err(e) = &result
        && matches!(wire::status(e), Some(401 | 403))
    {
        db.dav_access(id, Access::Denied)?;
    }
    result
}
