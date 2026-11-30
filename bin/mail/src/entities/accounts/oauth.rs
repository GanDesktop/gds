//! Public registration metadata. Codes, tokens and registration secrets never enter this model.
use super::{Endpoint, Security, Settings};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum Provider {
    Google,
    MicrosoftGraph(super::graph::Graph),
    Microsoft { tenant: String },
    Custom { issuer: String, scope: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Registration {
    pub client_id: String,
    #[serde(flatten)]
    pub service: Provider,
}

impl Provider {
    /// Separate the registered return paths for different issuers, including
    /// providers which omit RFC 9207's iss response parameter (RFC 9700 §4.4.2).
    pub fn callback_path(&self) -> String {
        use sha2::{Digest, Sha256};
        match self {
            Self::Google => "/".into(),
            Self::MicrosoftGraph(g) => format!("/oauth2/graph/{}", g.tenant),
            Self::Microsoft { tenant } => format!("/oauth2/microsoft/{tenant}"),
            Self::Custom { issuer, .. } => {
                format!("/oauth2/{:x}", Sha256::digest(issuer.as_bytes()))
            }
        }
    }
}

impl Registration {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.client_id.trim().is_empty()
                && self.client_id.len() <= 512
                && !self.client_id.chars().any(char::is_whitespace),
            "Enter a valid registered desktop client ID"
        );
        match &self.service {
            Provider::MicrosoftGraph(g) => g.validate()?,
            Provider::Microsoft { tenant } => ensure!(
                matches!(tenant.as_str(), "consumers" | "organizations" | "common")
                    || uuid::Uuid::parse_str(tenant).is_ok(),
                "Use consumers, organizations, common or a Microsoft tenant UUID"
            ),
            Provider::Custom { issuer, scope } => {
                let url = url::Url::parse(issuer)?;
                let local = matches!(url.host(), Some(url::Host::Ipv4(ip)) if ip.is_loopback())
                    || matches!(url.host(), Some(url::Host::Ipv6(ip)) if ip.is_loopback());
                ensure!(
                    url.has_host()
                        && url.username().is_empty()
                        && url.password().is_none()
                        && url.query().is_none()
                        && url.fragment().is_none()
                        && (url.scheme() == "https" || (url.scheme() == "http" && local)),
                    "Issuer must be HTTPS or an explicit loopback IP for testing"
                );
                ensure!(
                    !scope.trim().is_empty()
                        && scope.len() <= 4096
                        && scope.bytes().all(|c| (32..=126).contains(&c)),
                    "Enter the scopes required for mailbox access and refreshing tokens"
                );
            }
            Provider::Google => {}
        }
        Ok(())
    }

    pub fn mailbox(&self, settings: &mut Settings) -> Result<()> {
        self.validate()?;
        if let Provider::MicrosoftGraph(g) = &self.service {
            ensure!(
                settings.jmap.is_none(),
                "Remove the JMAP session URL before choosing Graph"
            );
            let addresses = mailparse::addrparse(&settings.from)?;
            let [mailparse::MailAddr::Single(a)] = &addresses[..] else {
                anyhow::bail!("Enter the sign-in email address")
            };
            let url = url::Url::parse(&g.api())?;
            let e = Endpoint {
                host: url
                    .host_str()
                    .unwrap_or_default()
                    .trim_matches(['[', ']'])
                    .into(),
                port: url.port_or_known_default().unwrap_or(443),
                security: if url.scheme() == "http" {
                    Security::PlainLocal
                } else {
                    Security::Tls
                },
                user: a.addr.clone(),
            };
            settings.imap = e.clone();
            settings.smtp = e;
            settings.sent_mode = Some("server".into());
            return Ok(());
        }
        let (imap, smtp, port, security) = match self.service {
            Provider::Google => ("imap.gmail.com", "smtp.gmail.com", 465, Security::Tls),
            Provider::Microsoft { .. } => (
                "outlook.office365.com",
                "smtp.office365.com",
                587,
                Security::Starttls,
            ),
            Provider::Custom { .. } | Provider::MicrosoftGraph(_) => return Ok(()),
        };
        let addresses = mailparse::addrparse(&settings.from)?;
        let [mailparse::MailAddr::Single(address)] = &addresses[..] else {
            anyhow::bail!("Enter one mailbox address");
        };
        let endpoint = |host: &str, port, security| Endpoint {
            host: host.to_owned(),
            port,
            security,
            user: address.addr.clone(),
        };
        settings.imap = endpoint(imap, 993, Security::Tls);
        settings.smtp = endpoint(smtp, port, security);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issuers_and_tenants_have_distinct_registered_return_paths() {
        let provider = |issuer: &str| Provider::Custom {
            issuer: issuer.into(),
            scope: "mail".into(),
        };
        let first = provider("https://example.test/tenant-a").callback_path();
        let second = provider("https://example.test/tenant-b").callback_path();
        assert_ne!(first, second);
        assert_ne!(first, Provider::Google.callback_path());
        assert_ne!(
            Provider::Microsoft {
                tenant: "organizations".into()
            }
            .callback_path(),
            Provider::Microsoft {
                tenant: "consumers".into()
            }
            .callback_path()
        );
    }

    #[test]
    fn issuer_validation_rejects_cleartext_external_urls_and_embedded_credentials() {
        for issuer in [
            "https://user@example.test",
            "https://id.example.test?extra=true",
            "http://example.test",
            "https://id.example.test/#fragment",
        ] {
            let r = Registration {
                client_id: "native".into(),
                service: Provider::Custom {
                    issuer: issuer.into(),
                    scope: "mail".into(),
                },
            };
            assert!(r.validate().is_err(), "{issuer}");
        }
        let local: Registration=serde_json::from_str(r#"{"provider":"custom","client_id":"native","issuer":"http://127.0.0.1:8102","scope":"mail offline_access"}"#).unwrap();
        assert!(local.validate().is_ok());
    }
}
