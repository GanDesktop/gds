use super::*;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{io::Write, process::Stdio};
#[derive(Debug)]
struct Http(i64);
impl std::fmt::Display for Http {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "CardDAV HTTP {} · {}",
            self.0,
            match self.0 {
                401 | 403 => "Access refused. Check directory permissions and reconnect",
                404 => "Resource no longer exists",
                409 | 412 => "The server version changed",
                _ => "Directory request failed",
            }
        )
    }
}
impl std::error::Error for Http {}
pub(crate) fn status(error: &anyhow::Error) -> Option<i64> {
    error.downcast_ref::<Http>().map(|h| h.0)
}
pub(super) struct Client<'a> {
    pub source: &'a Source,
    pub password: &'a str,
    pub network: Network<'a>,
}
impl Client<'_> {
    fn request<T: DeserializeOwned>(&self, mut request: Value) -> Result<T> {
        request["source"] = serde_json::to_value(self.source)?;
        request["password"] = json!(self.password);
        let program = std::env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into());
        let mut cmd = Command::new(program);
        cmd.env_clear();
        for key in [
            "PATH",
            "SSL_CERT_FILE",
            "SSL_CERT_DIR",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "https_proxy",
            "http_proxy",
            "all_proxy",
            "no_proxy",
        ] {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        (self.network)(&mut cmd)?;
        let mut child = cmd
            .args([
                "-I",
                "-c",
                &crate::shared::network::python(include_str!("../carddav_wire.py")),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let written = child
            .stdin
            .take()
            .context("Open CardDAV request pipe")?
            .write_all(&serde_json::to_vec(&request)?);
        let response = child.wait_with_output()?;
        written?;
        ensure!(
            response.status.success(),
            "CardDAV connection could not complete"
        );
        let mut body: Value =
            serde_json::from_slice(&response.stdout).context("Invalid CardDAV response")?;
        if let Some(code) = body["status"].as_i64() {
            return Err(Http(code).into());
        }
        if let Some(message) = body["error"].as_str() {
            bail!("{message}")
        }
        ensure!(body.get("ok").is_some(), "Incomplete CardDAV response");
        Ok(serde_json::from_value(body["ok"].take())?)
    }
    pub fn snapshot(&self, cached: &[Card]) -> Result<BTreeMap<String, Remote>> {
        let tags: BTreeMap<String, String> = self.request(json!({"action":"list"}))?;
        let mut previous: BTreeMap<_, _> = cached
            .iter()
            .filter_map(|c| c.server.as_ref().map(|r| (c.href.as_str(), r)))
            .collect();
        let mut result = BTreeMap::new();
        let mut changed = Vec::new();
        for (href, tag) in tags {
            if let Some(known) = previous.remove(href.as_str()).filter(|r| r.etag == tag) {
                result.insert(href, known.clone());
            } else {
                changed.push(href);
            }
        }
        for hrefs in changed.chunks(32) {
            let batch: Result<BTreeMap<String, Remote>> =
                self.request(json!({"action":"multiget","hrefs":hrefs}));
            match batch {
                Ok(items) => result.extend(items),
                Err(e) if matches!(status(&e), Some(405 | 501)) => {
                    for href in hrefs {
                        result.insert(
                            href.clone(),
                            self.request(json!({"action":"get","href":href}))?,
                        );
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Ok(result)
    }
    pub fn submit(&self, c: &Card) -> Result<Option<Remote>> {
        self.request(json!({"action":"submit","href":c.href,"card":c}))
    }
}
