use super::{Profile, Profiles, Scan, State, folders, regular};
use crate::entities::accounts::{Endpoint, Security, Settings};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

type Prefs = HashMap<String, Value>;
fn limited(file: impl Read, limit: u64) -> Result<String> {
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "Profile metadata exceeds the supported size"
    );
    String::from_utf8(bytes).context("Profile metadata is not UTF-8")
}
fn allowed(key: &str) -> bool {
    if matches!(
        key,
        "mail.accountmanager.accounts" | "mail.smtp.defaultserver"
    ) {
        return true;
    }
    let p: Vec<_> = key.split('.').collect();
    if let ["mail", group, id, field] = p[..] {
        let (tag, fields): (&str, &[&str]) = match group {
            "account" => ("account", &["server", "identities"]),
            "server" => (
                "server",
                &[
                    "type",
                    "name",
                    "hostname",
                    "port",
                    "userName",
                    "socketType",
                    "directory-rel",
                    "directory",
                    "uid",
                    "authMethod",
                ],
            ),
            "identity" => ("id", &["useremail", "smtpServer"]),
            "smtpserver" => (
                "smtp",
                &["hostname", "port", "username", "try_ssl", "authMethod"],
            ),
            _ => return false,
        };
        return id
            .strip_prefix(tag)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
            && fields.contains(&field);
    }
    false
}
/// Mozilla writes one user_pref per line. Parse only whitelisted scalar literals and never execute profile JavaScript.
fn prefs(input: &str) -> Prefs {
    let mut out = Prefs::new();
    for line in input.lines() {
        let Some(args) = line
            .trim()
            .strip_prefix("user_pref(")
            .and_then(|s| s.strip_suffix(");"))
        else {
            continue;
        };
        let Some((raw_key, raw_value)) = args.split_once(',') else {
            continue;
        };
        let Ok(key) = serde_json::from_str::<String>(raw_key.trim()) else {
            continue;
        };
        if allowed(&key)
            && let Ok(value) = serde_json::from_str::<Value>(raw_value.trim())
            && (value.is_string() || value.is_i64())
        {
            out.insert(key, value);
        }
    }
    out
}
fn string<'a>(p: &'a Prefs, section: &str, key: &str) -> Option<&'a str> {
    p.get(&format!("{section}.{key}"))
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
}
fn number(p: &Prefs, section: &str, key: &str) -> Option<i64> {
    p.get(&format!("{section}.{key}")).and_then(Value::as_i64)
}
fn path(p: &Prefs, section: &str, root: &Path) -> Result<PathBuf> {
    let rel = if let Some(rel) = string(p, section, "directory-rel") {
        PathBuf::from(
            rel.strip_prefix("[ProfD]")
                .context("Store location is outside this profile")?,
        )
    } else {
        Path::new(string(p, section, "directory").context("No account store location in prefs.js")?)
            .strip_prefix(root)
            .context("External account store was not selected")?
            .to_owned()
    };
    ensure!(
        rel.components().all(|c| matches!(c, Component::Normal(_)))
            && rel.components().count() >= 2
            && (rel.starts_with("Mail") || rel.starts_with("ImapMail") || rel.starts_with("News")),
        "Unrecognized or external account store path"
    );
    Ok(rel)
}
fn endpoint(p: &Prefs, section: &str, imap: bool) -> Result<Endpoint> {
    ensure!(
        matches!(number(p, section, "authMethod"), None | Some(3)),
        "This authentication method needs manual setup"
    );
    let security = match number(p, section, if imap { "socketType" } else { "try_ssl" }) {
        Some(3) => Security::Tls,
        Some(2) => Security::Starttls,
        None | Some(0) => Security::PlainLocal,
        _ => bail!("Unsupported connection security mode"),
    };
    let port = match number(p, section, "port") {
        None | Some(-1) if security == Security::Tls => {
            if imap {
                993
            } else {
                465
            }
        }
        None | Some(-1) if imap => 143,
        None | Some(-1) => bail!("The outgoing port is unspecified; configure it manually"),
        Some(n) => u16::try_from(n).context("Invalid server port")?,
    };
    Ok(Endpoint {
        host: string(p, section, "hostname")
            .context("Missing mail server")?
            .into(),
        port,
        security,
        user: string(p, section, if imap { "userName" } else { "username" })
            .context("Missing server login")?
            .into(),
    })
}
fn key(p: &Prefs, section: &str, created: &str, server: &str) -> Uuid {
    if let Some(id) = string(p, section, "uid").and_then(|s| Uuid::parse_str(s).ok()) {
        return id;
    }
    let hash =
        Sha256::digest(format!("GDS Mail Thunderbird import\0{created}\0{server}").as_bytes());
    let mut id = [0; 16];
    id.copy_from_slice(&hash[..16]);
    id[6] = (id[6] & 15) | 0x80;
    id[8] = (id[8] & 63) | 0x80;
    Uuid::from_bytes(id)
}
fn settings(p: &Prefs, account: &str, srv: &str, name: &str) -> Result<Settings> {
    let ids = string(p, &format!("mail.account.{account}"), "identities")
        .context("No account identity")?;
    let id = ids.split(',').next().context("No primary identity")?.trim();
    let identity = format!("mail.identity.{id}");
    let smtp = string(p, &identity, "smtpServer")
        .or_else(|| p.get("mail.smtp.defaultserver").and_then(Value::as_str))
        .context("No SMTP server linked to this identity")?;
    let mut settings = Settings {
        name: name.into(),
        from: string(p, &identity, "useremail")
            .context("No sender address")?
            .into(),
        imap: endpoint(p, srv, true)?,
        smtp: endpoint(p, &format!("mail.smtpserver.{smtp}"), false)?,
        sent_mode: None,
        sent_folder: None,
        ews: None,
        jmap: None,
        oauth: None,
        network: Default::default(),
    };
    settings.normalize()?;
    Ok(settings)
}
fn account(
    scan: &mut Scan<'_>,
    p: &Prefs,
    existing: &[Profile],
    created: &str,
    acct: &str,
    srv: &str,
) -> Result<()> {
    let section = format!("mail.server.{srv}");
    let name = string(p, &section, "name").unwrap_or(srv);
    let settings = settings(p, acct, &section, name)?;
    let profile = Profile {
        id: key(p, &section, created, srv),
        revision: 0,
        enabled: false,
        settings,
        credential: Uuid::nil(),
    };
    let s = &profile.settings;
    let target = format!("Account · {}", s.name);
    let source = format!("prefs.js · {acct} / {srv}");
    if let Some(old) = existing
        .iter()
        .chain(&scan.plan.profiles)
        .find(|x| x.id == profile.id || x.settings.name == s.name)
    {
        if old.settings == *s {
            scan.note(
                source,
                &target,
                State::Existing,
                "Identical account settings already present",
            );
        } else {
            scan.note(
                source,
                &target,
                State::Conflict,
                "Account ID or name already has different settings; existing account is preserved",
            );
        }
        return Ok(());
    }
    let detail = format!(
        "{} · From {} · IMAP {}:{} ({}, {}) · SMTP {}:{} ({}, {}). Saved disabled. Edit both passwords and enable this account. Additional identities, authentication secrets, rules, signatures and Sent options are not transferred.",
        profile.id,
        s.from,
        s.imap.host,
        s.imap.port,
        s.imap.security.wire(),
        s.imap.user,
        s.smtp.host,
        s.smtp.port,
        s.smtp.security.wire(),
        s.smtp.user
    );
    scan.rows.push(super::PreviewRow {
        source,
        target,
        state: State::New,
        detail,
    });
    scan.plan.profiles.push(profile);
    Ok(())
}
pub(super) fn load_prefs(root: &Path) -> Result<(String, [u8; 32])> {
    let text = limited(regular(root, Path::new("prefs.js"))?, 32 * 1024 * 1024)?;
    let hash = Sha256::digest(text.as_bytes()).into();
    Ok((text, hash))
}
pub(super) fn scan(scan: &mut Scan<'_>, prefix: &str) -> Result<()> {
    let root = scan.plan.root.clone();
    let compatibility = limited(regular(&root, Path::new("compatibility.ini"))?, 64 * 1024)?;
    let version = compatibility
        .lines()
        .find_map(|l| l.strip_prefix("LastVersion="))
        .and_then(|v| v.split(['_', '/']).next());
    ensure!(
        matches!(version, Some("153.4.0" | "153.4.0esr")),
        "This importer supports Thunderbird 153.4.0esr profiles; found {}",
        version.unwrap_or("unknown")
    );
    let (text, digest) = load_prefs(&root)?;
    scan.plan.prefs = Some(digest);
    let p = prefs(&text);
    let created = regular(&root, Path::new("times.json"))
        .ok()
        .and_then(|f| limited(f, 65536).ok())
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.get("created").and_then(Value::as_u64))
        .map(|v| v.to_string())
        .unwrap_or_else(|| root.display().to_string());
    let profiles = Profiles::inspect(scan.data)?;
    let mut seen = HashSet::new();
    let mut used = HashSet::new();
    let accounts = p
        .get("mail.accountmanager.accounts")
        .and_then(Value::as_str)
        .unwrap_or_default();
    for acct in accounts.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if !(scan.running)() {
            return Ok(());
        }
        let Some(srv) = string(&p, &format!("mail.account.{acct}"), "server") else {
            scan.note(
                acct,
                prefix,
                State::Failed,
                "Missing account to server mapping",
            );
            continue;
        };
        if !seen.insert(srv) {
            continue;
        }
        let section = format!("mail.server.{srv}");
        let typ = string(&p, &section, "type").unwrap_or("unknown");
        let label = string(&p, &section, "name")
            .unwrap_or(srv)
            .replace('/', "∕")
            .replace(char::is_control, " ");
        let destination = format!("{prefix}/{label} [{srv}]");
        if typ == "imap" {
            if let Err(e) = account(scan, &p, &profiles, &created, acct, srv) {
                scan.note(
                    format!("prefs.js · {acct}"),
                    &destination,
                    State::Unsupported,
                    format!("Account needs manual setup: {e:#}"),
                );
            }
        } else if typ != "none" {
            scan.note(
                format!("prefs.js · {acct}"),
                &destination,
                State::Unsupported,
                format!("{typ} account connection needs manual setup"),
            );
        }
        match path(&p, &section, &root) {
            Ok(dir) if used.insert(dir.clone()) => {
                if let Err(e) = folders::store(scan, &dir, &destination) {
                    scan.note(
                        dir.display().to_string(),
                        &destination,
                        State::Failed,
                        format!("{e:#}"),
                    );
                }
            }
            Ok(dir) => scan.note(
                dir.display().to_string(),
                &destination,
                State::Conflict,
                "Other account already maps this physical store",
            ),
            Err(e) => scan.note(
                format!("prefs.js · {srv}"),
                &destination,
                State::Unsupported,
                e.to_string(),
            ),
        }
    }
    for parent in ["Mail", "ImapMail"] {
        let store = root.join(parent);
        if !fs::symlink_metadata(&store).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let mut entries = fs::read_dir(store)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for e in entries {
            if !(scan.running)() {
                return Ok(());
            }
            let dir = Path::new(parent).join(e.file_name());
            if used.contains(&dir) || !e.file_type()?.is_dir() {
                continue;
            }
            let Some(name) = dir
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.chars().any(char::is_control))
            else {
                scan.note(
                    dir.display().to_string(),
                    prefix,
                    State::Unsupported,
                    "Unsupported store name",
                );
                continue;
            };
            let target = format!("{prefix}/{parent}/{name}");
            if let Err(error) = folders::store(scan, &dir, &target) {
                scan.note(
                    dir.display().to_string(),
                    &target,
                    State::Failed,
                    format!("{error:#}"),
                );
            }
        }
    }
    if root.join("abook.sqlite").try_exists()? || root.join("history.sqlite").try_exists()? {
        scan.note("Thunderbird address books",prefix,State::Unsupported,"Export Thunderbird contacts to vCard or CSV, then run the corresponding contact import");
    }
    Ok(())
}
