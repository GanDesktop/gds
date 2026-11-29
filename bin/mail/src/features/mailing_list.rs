//! Only an endpoint extracted from the verified message can issue an RFC 8058 POST.
use crate::entities::mailing_list::List;
use anyhow::{Context, Result, ensure};
use std::{
    env,
    io::Write,
    process::{Command, Stdio},
};
use url::Url;

#[derive(Clone, Debug)]
pub(crate) struct VerifiedEndpoint(Url);

fn worker(operation: &str, input: &[u8], route: &crate::shared::network::Route) -> Result<Vec<u8>> {
    let mut cmd =
        Command::new(env::var_os("GDS_MAIL_AUTH_PYTHON").unwrap_or_else(|| "python3".into()));
    cmd.env_clear().args([
        "-I",
        "-B",
        "-c",
        &crate::shared::network::python(include_str!("mailing_list/worker.py")),
        operation,
    ]);
    for name in ["SSL_CERT_FILE", "SSL_CERT_DIR"] {
        if let Some(value) = env::var_os(name) {
            cmd.env(name, value);
        }
    }
    route.configure(&mut cmd)?;
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Cannot start the mailing-list worker")?;
    let written = child
        .stdin
        .take()
        .context("Missing worker input")?
        .write_all(input);
    let output = child.wait_with_output()?;
    ensure!(
        output.status.success(),
        "The mailing-list service did not return a verified result"
    );
    written?;
    Ok(output.stdout)
}

pub(crate) fn verify(raw: &[u8]) -> Result<Option<VerifiedEndpoint>> {
    let (headers, _) = mailparse::parse_headers(raw)?;
    let Some(list) = List::read(&headers) else {
        return Ok(None);
    };
    let Some(url) = list.one_click_candidate() else {
        return Ok(None);
    };
    let valid: bool = serde_json::from_slice(&worker("verify", raw, &Default::default())?)?;
    Ok(valid.then(|| VerifiedEndpoint(url.clone())))
}

impl VerifiedEndpoint {
    pub(crate) fn url(&self) -> &Url {
        &self.0
    }

    /// Submit once after explicit approval; callers must not replay an uncertain response.
    pub(crate) fn submit(&self, route: &crate::shared::network::Route) -> Result<u16> {
        Ok(serde_json::from_slice(&worker(
            "submit",
            self.0.as_str().as_bytes(),
            route,
        )?)?)
    }
}
