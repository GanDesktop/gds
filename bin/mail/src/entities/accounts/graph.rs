//! Microsoft Graph delegated account metadata. Tokens are owned by the OAuth keyring.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use url::{Host, Url};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Graph {
    pub tenant: String,
    #[serde(default)]
    pub mailbox: Option<String>,
    #[serde(default)]
    pub send: bool,
    #[serde(default)]
    pub write: bool,
    /// Explicit private issuer + Graph fixture. Both share this numeric loopback origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_origin: Option<String>,
}
impl Graph {
    pub fn granted(&self, scopes: &str, permission: &str) -> bool {
        let shared = format!("{permission}.Shared");
        scopes.split_whitespace().any(|s| {
            let name = s.rsplit('/').next().unwrap_or(s);
            name.eq_ignore_ascii_case(&shared)
                || (self.mailbox.is_none() && name.eq_ignore_ascii_case(permission))
        })
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            uuid::Uuid::parse_str(&self.tenant).is_ok(),
            "Enter the organization's Microsoft Entra tenant UUID"
        );
        ensure!(
            self.mailbox.as_ref().is_none_or(|s| !s.is_empty()
                && s.contains('@')
                && !s
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || "/?#".contains(c))),
            "Enter the shared mailbox UPN or leave it empty"
        );
        if let Some(test) = &self.test_origin {
            let root = Url::parse(test)?;
            ensure!(
                root.scheme() == "http"
                    && (matches!(root.host(),Some(Host::Ipv4(ip)) if ip.is_loopback())
                        || matches!(root.host(),Some(Host::Ipv6(ip)) if ip.is_loopback()))
                    && root.username().is_empty()
                    && root.password().is_none()
                    && root.fragment().is_none()
                    && root.query().is_none()
                    && root.path() == "/",
                "A Graph test issuer must be a numeric loopback origin"
            );
        }
        Ok(())
    }
    pub fn api(&self) -> String {
        format!(
            "{}/v1.0",
            self.test_origin
                .as_deref()
                .unwrap_or("https://graph.microsoft.com")
                .trim_end_matches('/')
        )
    }
    pub fn scopes(&self) -> String {
        let suffix = if self.mailbox.is_some() {
            ".Shared"
        } else {
            ""
        };
        let mut scopes = vec![
            "offline_access".to_owned(),
            "https://graph.microsoft.com/User.Read".to_owned(),
            format!(
                "https://graph.microsoft.com/Mail.{}{suffix}",
                if self.write { "ReadWrite" } else { "Read" }
            ),
        ];
        if self.send {
            scopes.push(format!("https://graph.microsoft.com/Mail.Send{suffix}"));
        }
        scopes.join(" ")
    }
}
