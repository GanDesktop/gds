//! Explicit CalDAV refresh and single-occurrence edits with conditional PUT.
pub(crate) mod banner;
use crate::shared::network::dav::collection_url;
use crate::{
    entities::calendar::dav::{Occurrence, Snapshot, Source, Store},
    features::transport::Account,
    shared::{
        data::data_dir,
        keyring::{keyring, keyring_operation},
    },
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    process::{Command, Stdio},
};
use uuid::Uuid;

pub fn sources(a: &Account) -> Result<Vec<Source>> {
    db()?.list(&a.profile_key()?)
}
fn db() -> Result<Store> {
    Store::open(&data_dir()?)
}
fn lock(id: &str) -> Result<File> {
    let id = Uuid::parse_str(id)?;
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(data_dir()?.join(format!("caldav-{id}.lock")))?;
    f.lock()?;
    Ok(f)
}
fn attrs(s: &Source) -> [(&str, &str); 2] {
    [
        ("xdg:schema", "io.github.GanDesktop.Mail.CalDAV"),
        ("collection", &s.credential),
    ]
}
fn password(s: &Source) -> Result<String> {
    if s.login.is_empty() {
        return Ok(String::new());
    }
    keyring_operation(async {
        let items = keyring().await?.search_items(&attrs(s)).await?;
        let item = items
            .first()
            .context("Reconnect the calendar to store its password")?;
        item.unlock().await?;
        Ok(String::from_utf8(item.secret().await?.as_bytes().to_vec())?)
    })
}
fn save_secret(s: &Source, secret: &str) -> Result<()> {
    if !s.login.is_empty() {
        keyring_operation(async {
            keyring()
                .await?
                .create_item(
                    &format!("GDS Mail · CalDAV · {}", s.name),
                    &attrs(s),
                    oo7::Secret::blob(secret.as_bytes()),
                    true,
                )
                .await?;
            Ok(())
        })?;
    }
    Ok(())
}
fn erase(s: &Source) -> Result<()> {
    if !s.login.is_empty() {
        keyring_operation(async {
            keyring().await?.delete(&attrs(s)).await?;
            Ok(())
        })?;
    }
    Ok(())
}
fn request(a: &Account, s: &Source, secret: &str, mut input: Value) -> Result<Value> {
    input["url"] = json!(s.url);
    input["login"] = json!(s.login);
    input["password"] = json!(secret);
    let mut cmd = Command::new(
        std::env::var_os("GDS_MAIL_CALENDAR_PYTHON").unwrap_or_else(|| "python3".into()),
    );
    cmd.env_clear();
    if let Some(tz) = std::env::var_os("TZ") {
        cmd.env("TZ", tz);
    }
    a.configure_network(&mut cmd)?;
    let worker = crate::shared::network::python(concat!(
        include_str!("dav/events.py"),
        "\n",
        include_str!("dav/wire.py")
    ));
    let mut child = cmd
        .args(["-I", "-c", &worker])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let written = child
        .stdin
        .take()
        .context("Open calendar worker pipe")?
        .write_all(&serde_json::to_vec(&input)?);
    let output = child.wait_with_output()?;
    written?;
    ensure!(
        output.status.success(),
        "Calendar runtime unavailable or calendar exceeded processing limits"
    );
    let mut result: Value = serde_json::from_slice(&output.stdout)?;
    if let Some(code) = result["status"].as_i64() {
        if code == 401 || code == 403 {
            let write = input["action"] != "list" && code == 403;
            db()?.denied(&a.profile_key()?, &s.id, if write { 1 } else { 2 })?;
            bail!(
                "CalDAV HTTP {code}: {}",
                if write {
                    "write permission denied; calendar stays readable"
                } else {
                    "access denied; check credentials and collection permissions"
                }
            );
        }
        if matches!(code, 404 | 409 | 412) {
            bail!("CalDAV HTTP {code}: server version changed; refresh before editing");
        }
        bail!("CalDAV HTTP {code}");
    }
    if let Some(error) = result["error"].as_str() {
        bail!("{error}");
    }
    let value = result["ok"].take();
    ensure!(!value.is_null(), "Invalid calendar response");
    ensure!(
        value.get("precondition").is_none(),
        "The server version changed; refresh before editing"
    );
    Ok(value)
}
fn read(a: &Account, s: &Source, secret: &str) -> Result<Snapshot> {
    Ok(serde_json::from_value(request(
        a,
        s,
        secret,
        json!({"action":"list"}),
    )?)?)
}
pub fn add(a: &Account, name: &str, url: &str, login: &str, secret: &str) -> Result<Source> {
    let url = collection_url(url)?;
    let (name, login) = (name.trim(), login.trim());
    ensure!(
        !name.is_empty()
            && !name.chars().any(char::is_control)
            && !login.contains(':')
            && !login.chars().any(char::is_control)
            && login.is_empty() == secret.is_empty(),
        "Enter a calendar name and matching credentials"
    );
    let owner = a.profile_key()?;
    let s = Source {
        id: Uuid::new_v4().to_string(),
        credential: Uuid::new_v4().to_string(),
        name: name.into(),
        url,
        login: login.into(),
    };
    let snapshot = read(a, &s, secret)?;
    save_secret(&s, secret)?;
    if let Err(err) = db().and_then(|db| db.add(&owner, &s, &snapshot)) {
        erase(&s)?;
        return Err(err);
    }
    Ok(s)
}
pub fn refresh(a: &Account, id: &str, replacement: Option<&str>) -> Result<()> {
    let _guard = lock(id)?;
    let owner = a.profile_key()?;
    let db = db()?;
    let s = db.source(&owner, id)?;
    let secret = replacement.map_or_else(|| password(&s), |v| Ok(v.to_string()))?;
    ensure!(
        s.login.is_empty() == secret.is_empty(),
        "Enter this calendar's password"
    );
    let snapshot = read(a, &s, &secret)?;
    if replacement.is_some() {
        save_secret(&s, &secret)?;
    }
    db.update(&owner, id, &snapshot)
}
pub fn forget(a: &Account, id: &str) -> Result<()> {
    let _guard = lock(id)?;
    let owner = a.profile_key()?;
    let db = db()?;
    erase(&db.source(&owner, id)?)?;
    db.forget(&owner, id)
}
pub fn cached(a: &Account, id: &str) -> Result<(Snapshot, i64)> {
    db()?.snapshot(&a.profile_key()?, id)
}
pub fn edit(a: &Account, id: &str, e: &Occurrence, action: &str, value: &str) -> Result<()> {
    let _guard = lock(id)?;
    let owner = a.profile_key()?;
    let db = db()?;
    let s = db.source(&owner, id)?;
    let (mut snap, denied) = db.snapshot(&owner, id)?;
    ensure!(
        denied == 0 && snap.writable != Some(false),
        "Calendar permission changed; refresh to check write access"
    );
    ensure!(
        e.editable,
        "Manage invited meetings through their invitation"
    );
    let secret = password(&s)?;
    request(
        a,
        &s,
        &secret,
        json!({"href":e.href,"etag":e.etag,"uid":e.uid,"rid":e.rid,"action":action,"value":value}),
    )?;
    // A successful PUT covers this exact occurrence. Its old alarm must not fire if
    // the subsequent refresh cannot reach the server.
    snap.rows
        .retain(|old| old.href != e.href || old.rid != e.rid);
    db.update(&owner, id, &snap)?;
    let snapshot = read(a, &s, &secret)
        .context("Calendar edit was accepted; refresh to load the server version")?;
    db.update(&owner, id, &snapshot)
}
pub fn due(a: &Account, online: bool) -> Result<Vec<String>> {
    let dir = crate::shared::data::location()?;
    if !dir.join("calendars.sqlite3").exists() {
        return Ok(Vec::new());
    }
    let mut store = Store::open(&dir)?;
    let owner = a.profile_key()?;
    let now = chrono::Utc::now().timestamp();
    let mut deferred = Vec::new();
    if online {
        for s in store.list(&owner)? {
            let (check, pending) = store.poll(&owner, &s.id, now)?;
            let verified = check && refresh(a, &s.id, None).is_ok();
            if pending && !verified {
                deferred.push(s.id);
            }
        }
    }
    store.due(&owner, now, &deferred)
}
