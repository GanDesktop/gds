//! Credential-free provider lookup and certificate inspection. Only public request
//! fields enter this process. Keyring and transport credentials are never inherited.
use crate::entities::accounts::{Endpoint, Security};
use crate::features::transport::Protocol;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Candidate {
    pub endpoint: Endpoint,
    pub source: String,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct Candidates {
    pub imap: Vec<Candidate>,
    pub smtp: Vec<Candidate>,
}
#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Certificate {
    pub host: String,
    pub port: u16,
    pub tls: String,
    pub subject: String,
    pub issuer: String,
    pub expires: String,
    pub sha256: String,
}

fn request<T: DeserializeOwned>(
    input: serde_json::Value,
    route: &crate::shared::network::Route,
) -> Result<T> {
    let executable = std::env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into());
    let mut command = Command::new(executable);
    command.env_clear();
    for key in ["PATH", "SSL_CERT_FILE", "SSL_CERT_DIR", "LANG", "LC_ALL"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    route.configure(&mut command)?;
    let mut child = command
        .env("RES_OPTIONS", "attempts:1 timeout:2")
        .args([
            "-I",
            "-c",
            &crate::shared::network::python(include_str!("discovery_worker.py")),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Start server discovery")?;
    child
        .stdin
        .take()
        .context("Open discovery input")?
        .write_all(&serde_json::to_vec(&input)?)?;
    let output = child.wait_with_output()?;
    ensure!(output.status.success(), "{}", {
        let message = String::from_utf8_lossy(&output.stderr);
        if message.trim().is_empty() {
            "Server lookup timed out".into()
        } else {
            message.trim().to_owned()
        }
    });
    Ok(serde_json::from_slice(&output.stdout)?)
}

pub(crate) fn discover(address: &str, route: &crate::shared::network::Route) -> Result<Candidates> {
    request(serde_json::json!({"address": address}), route)
}

pub(crate) fn inspect(
    protocol: Protocol,
    host: &str,
    port: u16,
    security: Security,
    route: &crate::shared::network::Route,
) -> Result<Certificate> {
    request(
        serde_json::json!({"proto": match protocol {Protocol::Imap=>"imap", Protocol::Smtp=>"smtp"},
        "host":host.trim(), "port":port,"mode":security.wire()}),
        route,
    )
}
