//! OpenPGP operations use a separate GnuPG home for each account's keys and verified bindings.
use crate::entities::protection::{Inspection, Verdict};
use anyhow::{Context, Result, bail, ensure};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::DirBuilder,
    io::Write,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    process::{Command, Stdio},
};
fn home(scope: &str) -> Result<PathBuf> {
    let root = directories::BaseDirs::new()
        .context("Cannot locate account key storage")?
        .data_dir()
        .join("gds-mail-keys");
    let dir = root
        .join(URL_SAFE_NO_PAD.encode(Sha256::digest(scope.as_bytes())))
        .join("pgp");
    DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    Ok(dir)
}
pub fn run(scope: &str, mut input: Value) -> Result<Value> {
    input["home"] = json!(home(scope)?);
    let program = std::env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into());
    let mut cmd = Command::new(program);
    cmd.env_clear();
    for k in [
        "PATH",
        "HOME",
        "LANG",
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_DIRS",
        "DBUS_SESSION_BUS_ADDRESS",
        "GPG_TTY",
        "PINENTRY_USER_DATA",
    ] {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    let mut proc = cmd
        .args([
            "-I",
            "-c",
            concat!(
                include_str!("../shared/mime_protection.py"),
                "\n",
                include_str!("openpgp/keyring.py"),
                "\n",
                include_str!("openpgp/mime.py")
            ),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Open isolated OpenPGP worker")?;
    let sent = proc
        .stdin
        .take()
        .context("OpenPGP request pipe")?
        .write_all(&serde_json::to_vec(&input)?);
    let output = proc.wait_with_output()?;
    sent?;
    ensure!(output.status.success(), "OpenPGP worker failed");
    let mut result: Value =
        serde_json::from_slice(&output.stdout).context("Invalid OpenPGP response")?;
    if let Some(error) = result["error"].as_str() {
        bail!("{error}")
    }
    result
        .get_mut("ok")
        .map(Value::take)
        .context("Incomplete OpenPGP response")
}
pub fn seal(
    scope: &str,
    sender: &str,
    recipients: &[String],
    raw: &[u8],
    sign: bool,
    encrypt: bool,
) -> Result<Vec<u8>> {
    ensure!(
        raw.len() <= 32 * 1024 * 1024,
        "OpenPGP MIME message exceeds 32 MiB"
    );
    let r = run(
        scope,
        json!({"action":"seal","sender":sender,"recipients":recipients,"data":STANDARD.encode(raw),"sign":sign,"encrypt":encrypt}),
    )?;
    Ok(STANDARD.decode(r.as_str().context("Missing protected message")?)?)
}
#[derive(Deserialize)]
struct Checked {
    verdict: Verdict,
    signer: Option<String>,
    detail: String,
    content: Option<String>,
}
pub fn inspect(scope: &str, raw: &[u8], decrypt: bool) -> Result<Inspection> {
    ensure!(
        raw.len() <= 48 * 1024 * 1024,
        "Encrypted MIME message exceeds 48 MiB"
    );
    let v: Checked = serde_json::from_value(run(
        scope,
        json!({"action":"inspect","data":STANDARD.encode(raw),"decrypt":decrypt}),
    )?)?;
    Ok(Inspection {
        verdict: v.verdict,
        signer: v.signer,
        detail: v.detail,
        content: v.content.map(|s| STANDARD.decode(s)).transpose()?,
    })
}
