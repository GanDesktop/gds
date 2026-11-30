//! On-premises Exchange EWS profile. Passwords live in Secret Service.
use super::{Endpoint, Security};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use url::{Host, Url};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ews {
    pub url: String,
    pub user: String,
    #[serde(default)]
    pub mailbox: Option<String>,
    #[serde(default)]
    pub write: bool,
    #[serde(default)]
    pub send: bool,
}
impl Ews {
    pub fn endpoint(&self) -> Result<Endpoint> {
        let url = Url::parse(self.url.trim()).context("Invalid Exchange EWS URL")?;
        let local = matches!(url.host(),Some(Host::Ipv4(ip)) if ip.is_loopback())
            || matches!(url.host(),Some(Host::Ipv6(ip)) if ip.is_loopback());
        ensure!(
            url.scheme() == "https" || url.scheme() == "http" && local,
            "EWS requires HTTPS, except on a numeric loopback test server"
        );
        ensure!(
            url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && url.path() != "/",
            "Enter the EWS service URL without credentials, query, or fragment"
        );
        ensure!(
            !self.user.contains(':'),
            "HTTP Basic usernames cannot contain a colon"
        );
        if let Some(mail) = &self.mailbox {
            let addrs = mailparse::addrparse(mail)?;
            ensure!(
                matches!(&addrs[..],[mailparse::MailAddr::Single(a)] if a.addr==*mail && a.addr.contains('@')),
                "Enter the shared mailbox SMTP address"
            );
        }
        let mut e = Endpoint {
            host: url
                .host_str()
                .context("Missing EWS server")?
                .trim_matches(['[', ']'])
                .into(),
            port: url.port_or_known_default().context("Missing port")?,
            security: if url.scheme() == "https" {
                Security::Tls
            } else {
                Security::PlainLocal
            },
            user: self.user.clone(),
        };
        e.normalize()?;
        Ok(e)
    }
}
