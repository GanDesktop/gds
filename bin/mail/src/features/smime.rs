//! S/MIME account management and CMS processing. Public certificates are stored locally.
//! Secret Service holds private keys scoped by account and SHA-256 public-key identity.
use crate::{
    entities::protection::{Inspection, Verdict},
    shared::{
        data::data_dir,
        keyring::{keyring, keyring_operation},
    },
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Command, Stdio},
};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct Certificate {
    pub fingerprint: String,
    pub subject: String,
    pub issuer: String,
    pub role: String,
    pub emails: Vec<String>,
    pub sign: bool,
    pub encrypt: bool,
    pub not_before: String,
    pub not_after: String,
    pub selected: Vec<String>,
    pub validity: String,
}
fn key(scope: &str, row: &Value) -> Result<Value> {
    let slot = row["slot"]
        .as_str()
        .context("Missing S/MIME key identity")?;
    ensure!(
        slot.len() == 64 && slot.bytes().all(|c| c.is_ascii_hexdigit()),
        "Invalid S/MIME key identity"
    );
    let attrs = [
        ("xdg:schema", "io.github.GanDesktop.Mail.SMIME"),
        ("owner", scope),
        ("spki", slot),
    ];
    keyring_operation(async {
        let ring = keyring().await?;
        match row["keyring"].as_str() {
            Some("get") => {
                let items = ring.search_items(&attrs).await?;
                let item = items
                    .first()
                    .context("Import the original PKCS#12 identity into this account")?;
                item.unlock().await?;
                Ok(json!({"value":STANDARD.encode(item.secret().await?.as_bytes())}))
            }
            Some("put") => {
                let bytes =
                    STANDARD.decode(row["value"].as_str().context("Missing private key")?)?;
                ring.create_item("GDS Mail · S/MIME", &attrs, oo7::Secret::blob(bytes), true)
                    .await?;
                Ok(json!({}))
            }
            _ => bail!("Unexpected S/MIME keyring operation"),
        }
    })
}
fn run(scope: &str, mut request: Value) -> Result<Value> {
    request["scope"] = json!(scope);
    request["root"] = json!(data_dir()?);
    let py = std::env::var_os("GDS_MAIL_SMIME_PYTHON").unwrap_or_else(|| "python3".into());
    let mut child = Command::new(py)
        .args([
            "-I",
            "-c",
            concat!(
                include_str!("../shared/mime_protection.py"),
                "\n",
                include_str!("smime/store.py"),
                "\n",
                include_str!("smime/cms.py")
            ),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Start the S/MIME worker")?;
    let result = (|| -> Result<Value> {
        let mut input = child.stdin.take().context("Missing S/MIME input")?;
        let output = child.stdout.take().context("Missing S/MIME output")?;
        let send = |w: &mut std::process::ChildStdin, data: &Value| -> Result<()> {
            serde_json::to_writer(&mut *w, data)?;
            w.write_all(b"\n")?;
            w.flush()?;
            Ok(())
        };
        send(&mut input, &request)?;
        for line in BufReader::new(output).lines() {
            let row: Value = serde_json::from_str(&line?)?;
            if row.get("keyring").is_some() {
                let response =
                    key(scope, &row).unwrap_or_else(|e| json!({"error":format!("{e:#}")}));
                send(&mut input, &response)?;
            } else if let Some(value) = row.get("result") {
                return Ok(value.clone());
            } else if let Some(msg) = row.get("error").and_then(Value::as_str) {
                bail!("{msg}")
            } else {
                bail!("Invalid S/MIME response")
            }
        }
        bail!("S/MIME worker ended before returning a result")
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let output = child.wait_with_output()?;
    if !output.stderr.is_empty() && !output.status.success() {
        bail!(
            "S/MIME runtime failed: {}",
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .last()
                .unwrap_or("Unknown error")
        );
    }
    result
}
pub(crate) fn read_file(path: &Path) -> Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    ensure!(
        file.metadata()?.is_file(),
        "Select a regular certificate file"
    );
    let mut bytes = Vec::new();
    file.take(16 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 16 * 1024 * 1024,
        "Certificate input exceeds 16 MiB"
    );
    Ok(bytes)
}
pub(crate) fn save_new(path: &Path, data: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(data)?;
    staged.as_file().sync_all()?;
    staged.persist_noclobber(path)?;
    std::fs::File::open(parent)?.sync_all()?;
    Ok(())
}
pub(crate) fn preview(scope: &str, kind: &str, data: &[u8], password: &str) -> Result<String> {
    ensure!(
        data.len() <= 16 * 1024 * 1024,
        "Certificate input exceeds 16 MiB"
    );
    let r = run(
        scope,
        json!({"action":"preview","kind":kind,"bytes":STANDARD.encode(data),"password":password}),
    )?;
    Ok(format!(
        "{}\nSHA-256 {}",
        r["subject"].as_str().unwrap_or_default(),
        r["fingerprint"].as_str().unwrap_or_default()
    ))
}
fn bytes(value: Value) -> Result<Vec<u8>> {
    Ok(STANDARD.decode(value.as_str().context("S/MIME worker returned no bytes")?)?)
}
pub(crate) fn list(scope: &str) -> Result<Vec<Certificate>> {
    Ok(serde_json::from_value(run(
        scope,
        json!({"action":"list"}),
    )?)?)
}
pub(crate) fn import(scope: &str, kind: &str, data: &[u8], password: &str) -> Result<String> {
    ensure!(
        data.len() <= 16 * 1024 * 1024,
        "Certificate input exceeds 16 MiB"
    );
    Ok(serde_json::from_value(run(
        scope,
        json!({"action":"import","kind":kind,"bytes":STANDARD.encode(data),"password":password}),
    )?)?)
}
pub(crate) fn select(scope: &str, fp: &str, address: &str, purpose: &str) -> Result<()> {
    run(
        scope,
        json!({"action":"select","fingerprint":fp,"address":address,"purpose":purpose}),
    )?;
    Ok(())
}
pub(crate) fn distrust(scope: &str, fp: &str) -> Result<()> {
    run(scope, json!({"action":"distrust","fingerprint":fp}))?;
    Ok(())
}
pub(crate) fn request(scope: &str, address: &str) -> Result<Vec<u8>> {
    bytes(run(scope, json!({"action":"request","address":address}))?)
}
pub(crate) fn export(scope: &str, fp: &str, pw: &str) -> Result<Vec<u8>> {
    bytes(run(
        scope,
        json!({"action":"export","fingerprint":fp,"password":pw}),
    )?)
}
pub(crate) fn seal(
    scope: &str,
    sender: &str,
    recipients: &[String],
    raw: &[u8],
    sign: bool,
    encrypt: bool,
) -> Result<Vec<u8>> {
    bytes(run(
        scope,
        json!({"action":"seal","sender":sender,"recipients":recipients,"raw":STANDARD.encode(raw),"sign":sign,"encrypt":encrypt}),
    )?)
}
pub(crate) fn inspect(scope: &str, raw: &[u8], decrypt: bool) -> Result<Inspection> {
    let r = run(
        scope,
        json!({"action":"inspect","raw":STANDARD.encode(raw),"decrypt":decrypt}),
    )?;
    let verdict = match r["verdict"].as_str() {
        Some("Encrypted") => Verdict::Encrypted,
        Some("Unsigned") => Verdict::Unsigned,
        Some("Verified") => Verdict::Verified,
        Some("Untrusted") => Verdict::Untrusted,
        Some("Unknown") => Verdict::Unknown,
        Some("Revoked") => Verdict::Revoked,
        Some("Expired") => Verdict::Expired,
        Some("WrongIdentity") => Verdict::WrongIdentity,
        _ => Verdict::Invalid,
    };
    Ok(Inspection {
        verdict,
        signer: r["signer"].as_str().map(str::to_owned),
        detail: r["detail"].as_str().unwrap_or_default().to_owned(),
        content: r["content"]
            .as_str()
            .map(|v| STANDARD.decode(v))
            .transpose()?,
    })
}
