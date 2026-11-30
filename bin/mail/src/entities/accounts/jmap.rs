use super::{Endpoint, Security};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use url::{Host, Url};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Jmap {
    #[serde(default)]
    pub bearer: bool,
    pub session_url: String,
    pub user: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
}

impl Jmap {
    pub fn endpoint(&self) -> Result<Endpoint> {
        let url = Url::parse(self.session_url.trim()).context("Invalid JMAP session URL")?;
        let local = matches!(url.host(), Some(Host::Ipv4(ip)) if ip.is_loopback())
            || matches!(url.host(), Some(Host::Ipv6(ip)) if ip.is_loopback());
        ensure!(
            (url.scheme() == "https" || url.scheme() == "http" && local)
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
                && url.query().is_none(),
            "Use a JMAP HTTPS session URL or an HTTP numeric loopback address without embedded credentials"
        );
        ensure!(
            self.account_id
                .as_ref()
                .is_none_or(|id| !id.is_empty() && !id.chars().any(char::is_control)),
            "Invalid JMAP account ID"
        );
        let mut endpoint = Endpoint {
            host: url
                .host_str()
                .context("Missing JMAP hostname")?
                .trim_matches(['[', ']'])
                .into(),
            port: url.port_or_known_default().context("Invalid JMAP port")?,
            security: if url.scheme() == "https" {
                Security::Tls
            } else {
                Security::PlainLocal
            },
            user: self.user.clone(),
        };
        endpoint.normalize()?;
        Ok(endpoint)
    }
}
