//! User-authorized Nextcloud shares. Every network operation runs off the UI thread.
use super::Account;
use crate::{
    entities::cloud::{Asset, Grant, Reference, Seal, Site, Store},
    shared::{
        data::data_dir,
        keyring::{keyring, keyring_operation},
    },
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use uuid::Uuid;

#[derive(Default)]
pub(crate) struct Control {
    cancelled: AtomicBool,
    sharing: AtomicBool,
    child: Mutex<Option<Child>>,
}
impl Control {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(child) = self
            .child
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            let _ = child.kill();
        }
    }
}
fn run(
    account: &Account,
    input: &Value,
    control: &Control,
    mut progress: impl FnMut(u64),
) -> Result<Value> {
    ensure!(
        !control.cancelled.load(Ordering::Acquire),
        "Cloud upload cancelled"
    );
    let mut cmd =
        Command::new(std::env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into()));
    cmd.args([
        "-I",
        "-c",
        &crate::shared::network::python(include_str!("cloud/wire.py")),
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    account.configure_network(&mut cmd)?;
    let mut child = cmd.spawn()?;
    let mut input_fd = child.stdin.take().context("No cloud worker input")?;
    let output = child.stdout.take().context("No cloud worker output")?;
    {
        let mut slot = control.child.lock().unwrap_or_else(|e| e.into_inner());
        if control.cancelled.load(Ordering::Acquire) {
            let _ = child.kill();
        }
        *slot = Some(child);
    }
    let response = (|| -> Result<Value> {
        serde_json::to_writer(&mut input_fd, input)?;
        input_fd.write_all(b"\n")?;
        drop(input_fd);
        for line in BufReader::new(output).lines() {
            let row: Value = serde_json::from_str(&line?)?;
            if row["sharing"] == true {
                control.sharing.store(true, Ordering::Release);
            } else if let Some(bytes) = row["progress"].as_u64() {
                progress(bytes);
            } else if let Some(value) = row.get("result") {
                return Ok(value.clone());
            }
        }
        anyhow::bail!("The file service closed the request")
    })();
    let child = control
        .child
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .context("Missing cloud worker")?;
    let ended = child.wait_with_output()?;
    ensure!(
        !control.cancelled.load(Ordering::Acquire),
        "Cloud upload cancelled"
    );
    ensure!(
        ended.status.success(),
        "{}",
        String::from_utf8_lossy(&ended.stderr).trim()
    );
    response
}
fn attrs(id: &str) -> [(&str, &str); 2] {
    [
        ("xdg:schema", "io.github.GanDesktop.Mail.Nextcloud"),
        ("credential", id),
    ]
}
fn password(site: &Site) -> Result<String> {
    ensure!(!site.slot.is_nil(), "Authorize this file service again");
    read_secret(
        &attrs(&site.slot.to_string()),
        "Authorize this file service again",
    )
}
fn reader_attrs(id: &str) -> [(&str, &str); 2] {
    [
        ("xdg:schema", "io.github.GanDesktop.Mail.NextcloudReader"),
        ("attachment", id),
    ]
}
fn read_secret(attrs: &[(&str, &str); 2], missing: &str) -> Result<String> {
    keyring_operation(async {
        let items = keyring().await?.search_items(attrs).await?;
        let item = items.first().with_context(|| missing.to_owned())?;
        item.unlock().await?;
        Ok(String::from_utf8(item.secret().await?.as_bytes().to_vec())?)
    })
}
fn db() -> Result<Store> {
    Store::open(&data_dir()?)
}
fn owner(a: &Account) -> Result<String> {
    let incoming = a.has_incoming().then(|| a.incoming_key()).transpose()?;
    Ok(serde_json::to_string(&(incoming, a.sender_key()?))?)
}
fn site(a: &Account, id: Uuid) -> Result<Site> {
    sites(a)?
        .into_iter()
        .find(|s| s.id == id)
        .context("Authorize the original file service for this account")
}
pub(crate) fn sites(a: &Account) -> Result<Vec<Site>> {
    db()?.sites(&owner(a)?)
}
pub(crate) fn assets(a: &Account) -> Result<Vec<Asset>> {
    db()?.assets(&owner(a)?)
}
fn asset(a: &Account, id: Uuid) -> Result<Asset> {
    assets(a)?
        .into_iter()
        .find(|v| v.reference.id == id)
        .context("Unknown cloud attachment for this account")
}
fn lock(id: Uuid) -> Result<File> {
    let f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(data_dir()?.join(format!("cloud-{id}.lock")))?;
    f.try_lock()
        .context("Another transfer or submission is using this cloud attachment")?;
    Ok(f)
}
pub(crate) fn authorize(a: &Account, base: &str, login: &str, secret: &str) -> Result<Site> {
    let mut url = url::Url::parse(base.trim())?;
    let local = matches!(url.host(),Some(url::Host::Ipv4(ip)) if ip.is_loopback())
        || matches!(url.host(),Some(url::Host::Ipv6(ip)) if ip.is_loopback());
    ensure!(
        url.has_host()
            && (url.scheme() == "https" || url.scheme() == "http" && local)
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.query().is_none(),
        "Use an HTTPS file-service URL and enter credentials separately"
    );
    ensure!(
        !login.is_empty()
            && !login.contains([':', '/', '\\'])
            && !login.chars().any(char::is_control)
            && !secret.is_empty(),
        "Enter the Nextcloud user ID and app password"
    );
    url.path_segments_mut()
        .map_err(|()| anyhow::anyhow!("Invalid service URL"))?
        .pop_if_empty();
    let base = url.as_str().trim_end_matches('/').to_owned();
    let key = owner(a)?;
    let store = db()?;
    run(
        a,
        &json!({"action":"authorize","base":base,"login":login,"password":secret}),
        &Control::default(),
        |_| {},
    )?;
    // Installation of a credential and rotation of its old keyring slot are serialized.
    let _registration = lock(Uuid::nil())?;
    let old = store
        .sites(&key)?
        .into_iter()
        .find(|s| s.base == base && s.login == login);
    let s = Site {
        id: old.as_ref().map_or_else(Uuid::new_v4, |s| s.id),
        base,
        login: login.to_owned(),
        slot: Uuid::new_v4(),
    };
    let slot = s.slot.to_string();
    keyring_operation(async {
        keyring()
            .await?
            .create_item(
                "GDS Mail · Nextcloud",
                &attrs(&slot),
                oo7::Secret::blob(secret.as_bytes()),
                false,
            )
            .await?;
        Ok(())
    })?;
    if let Err(e) = store.save_site(&key, &s) {
        let _ = keyring_operation(async {
            keyring().await?.delete(&attrs(&slot)).await?;
            Ok(())
        });
        return Err(e);
    }
    if let Some(old) = old
        && !old.slot.is_nil()
    {
        keyring_operation(async {
            keyring()
                .await?
                .delete(&attrs(&old.slot.to_string()))
                .await?;
            Ok(())
        })?;
    }
    Ok(s)
}
pub(crate) fn add(
    a: &Account,
    draft: Uuid,
    site_id: Uuid,
    path: &Path,
    expires: &str,
    protected: bool,
) -> Result<Reference> {
    site(a, site_id)?;
    let expiry = chrono::NaiveDate::parse_from_str(expires, "%Y-%m-%d")?;
    ensure!(
        expiry > chrono::Local::now().date_naive(),
        "Choose a future expiry date"
    );
    let path = path.canonicalize()?;
    let md = path.metadata()?;
    ensure!(md.is_file(), "Choose a regular file");
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .context("Choose a file with a UTF-8 filename")?
        .to_owned();
    ensure!(
        !name.chars().any(char::is_control) && !name.contains('\\'),
        "Invalid cloud filename"
    );
    let stamp = [
        md.len().try_into()?,
        md.mtime()
            .checked_mul(1_000_000_000)
            .and_then(|v| v.checked_add(md.mtime_nsec()))
            .context("File timestamp is out of range")?,
        md.dev().try_into()?,
        md.ino().try_into()?,
    ];
    let reference = Reference {
        id: Uuid::new_v4(),
        name,
        size: md.len(),
    };
    db()?.insert(
        &owner(a)?,
        &Asset {
            reference: reference.clone(),
            draft,
            site: site_id,
            expires: expires.to_owned(),
            protected,
            state: "pending".into(),
            grant: None,
            path: vec![],
            stamp,
        },
        &path,
    )?;
    Ok(reference)
}
fn job(a: &Account, asset: &Asset, action: &str) -> Result<Value> {
    let s = site(a, asset.site)?;
    Ok(
        json!({"action":action,"base":s.base,"login":s.login,"password":password(&s)?,"id":asset.reference.id,"name":asset.reference.name,"size":asset.reference.size,"expires":asset.expires,"protected":asset.protected,"stamp":asset.stamp,"path":STANDARD.encode(&asset.path),"grant":asset.grant}),
    )
}
pub(crate) fn upload(
    a: &Account,
    id: Uuid,
    share_password: &str,
    c: &Control,
    progress: impl FnMut(u64),
) -> Result<Grant> {
    let _guard = lock(id)?;
    let asset = asset(a, id)?;
    let key = owner(a)?;
    let store = db()?;
    ensure!(
        matches!(asset.state.as_str(), "pending" | "failed" | "cancelled"),
        "Select a new attachment after revocation"
    );
    ensure!(
        !asset.protected || !share_password.is_empty(),
        "Enter a share password for this upload"
    );
    ensure!(
        chrono::NaiveDate::parse_from_str(&asset.expires, "%Y-%m-%d")?
            > chrono::Local::now().date_naive(),
        "Choose a new attachment with a future expiry date"
    );
    let mut j = job(a, &asset, "upload")?;
    if asset.protected {
        let attachment = id.to_string();
        keyring_operation(async {
            keyring()
                .await?
                .create_item(
                    "GDS Mail · Nextcloud reader password",
                    &reader_attrs(&attachment),
                    oo7::Secret::blob(share_password.as_bytes()),
                    true,
                )
                .await?;
            Ok(())
        })?;
    }
    j["share_password"] = json!(share_password);
    store.state(&key, id, "pending", None)?;
    match run(a, &j, c, progress).and_then(|v| Ok(serde_json::from_value(v)?)) {
        Ok(grant) => {
            store.state(&key, id, "ready", Some(&grant))?;
            Ok(grant)
        }
        Err(e) => {
            if c.sharing.load(Ordering::Acquire) {
                store.state(&key, id, "revoking", None)?;
                j["action"] = json!("revoke");
                run(a, &j, &Control::default(), |_| {}).context(
                    "The share request was interrupted. Retry revocation to confirm its status",
                )?;
            }
            store.state(
                &key,
                id,
                if c.cancelled.load(Ordering::Acquire) {
                    "cancelled"
                } else {
                    "failed"
                },
                None,
            )?;
            Err(e)
        }
    }
}
pub(crate) fn revoke(a: &Account, id: Uuid) -> Result<()> {
    let _guard = lock(id)?;
    let asset = asset(a, id)?;
    let key = owner(a)?;
    let store = db()?;
    store.state(&key, id, "revoking", asset.grant.as_ref())?;
    run(a, &job(a, &asset, "revoke")?, &Control::default(), |_| {})?;
    store.state(&key, id, "revoked", None)?;
    if asset.protected {
        let attachment = id.to_string();
        keyring_operation(async {
            keyring().await?.delete(&reader_attrs(&attachment)).await?;
            Ok(())
        })?;
    }
    Ok(())
}
pub(crate) fn seal(a: &Account, draft: Uuid, refs: &[Reference]) -> Result<Vec<Seal>> {
    if refs.is_empty() {
        return Ok(vec![]);
    }
    db()?.submit_seals(&owner(a)?, draft, refs)
}
pub(crate) fn verify(a: &Account, seals: &[Seal]) -> Result<Vec<File>> {
    let mut sorted = seals.to_vec();
    sorted.sort_by_key(|s| s.id);
    let mut guards = Vec::new();
    for s in sorted {
        guards.push(lock(s.id)?);
        let asset = asset(a, s.id)?;
        ensure!(
            asset.state == "ready" && asset.grant.as_ref() == Some(&s.grant),
            "Cloud link was revoked or replaced. Review the draft"
        );
        let mut check = job(a, &asset, "verify")?;
        if asset.protected {
            check["share_password"] = json!(read_secret(
                &reader_attrs(&s.id.to_string()),
                "The original reader password is unavailable. Remove this reference and choose the file again"
            )?);
        }
        run(a, &check, &Control::default(), |_| {})?;
    }
    Ok(guards)
}
