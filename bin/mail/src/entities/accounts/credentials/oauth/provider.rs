use crate::entities::accounts::oauth::{Provider, Registration};
use crate::shared::network::{ProxyLogin, Route};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
use url::Url;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Endpoints {
    pub issuer: String,
    #[serde(default)]
    pub authorization_response_iss_parameter_supported: bool,
    pub authorization_endpoint: Url,
    pub token_endpoint: Url,
    #[serde(default)]
    pub revocation_endpoint: Option<Url>,
}

#[derive(Debug)]
pub(super) struct InvalidGrant;
impl std::fmt::Display for InvalidGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Authorization expired or was revoked. Sign in again in Account settings")
    }
}
impl std::error::Error for InvalidGrant {}

fn request(url: &Url, form: Option<&Value>, revoke: bool, route: &Route) -> Result<Value> {
    call(url, form, revoke, None, route)
}

pub(super) fn google_profile(token: &str, route: &Route) -> Result<String> {
    let url =
        Url::parse("https://gmail.googleapis.com/gmail/v1/users/me/profile?fields=emailAddress")?;
    let profile = call(&url, None, false, Some(token), route)?;
    Ok(profile["emailAddress"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("Google did not return the signed-in mailbox")?
        .to_owned())
}

fn call(
    url: &Url,
    form: Option<&Value>,
    revoke: bool,
    bearer: Option<&str>,
    route: &Route,
) -> Result<Value> {
    let executable = std::env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into());
    let mut command = Command::new(executable);
    command.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    route.configure(&mut command)?;
    let mut child = command
        .args([
            "-I",
            "-c",
            &crate::shared::network::python(include_str!("http.py")),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Start OAuth connection")?;
    let payload = json!({"url":url,"form":form,"revoke":revoke,"bearer":bearer});
    child
        .stdin
        .take()
        .context("Open OAuth request pipe")?
        .write_all(&serde_json::to_vec(&payload)?)?;
    let result = child.wait_with_output()?;
    ensure!(
        result.status.success(),
        "OAuth provider connection timed out"
    );
    let response: Value =
        serde_json::from_slice(&result.stdout).context("Invalid OAuth provider response")?;
    if let Some(error) = response.get("error") {
        if bearer.is_some() {
            let problem = serde_json::from_value(response["problem"].clone())
                .unwrap_or(super::GmailProfileError::Other);
            return Err(problem.into());
        }
        let message = match error.as_str() {
            Some("invalid_grant") => return Err(InvalidGrant.into()),
            Some("invalid_client" | "unauthorized_client") => {
                "The provider rejected this desktop client registration"
            }
            Some("missing_client_secret") => {
                "The mail provider requires a client secret in the desktop app registration"
            }
            Some("invalid_scope") => "The provider rejected the requested mail permissions",
            Some("access_denied") => "The provider denied authorization",
            _ => "OAuth provider unavailable or request refused",
        };
        anyhow::bail!("{message}");
    }
    Ok(response)
}

impl Endpoints {
    pub fn load(client: &Registration, route: &Route) -> Result<(Self, String)> {
        client.validate()?;
        let (endpoints, scope) = match &client.service {
            Provider::Google => (
                Self {
                    issuer: "https://accounts.google.com".into(),
                    authorization_response_iss_parameter_supported: false,
                    authorization_endpoint: Url::parse(
                        "https://accounts.google.com/o/oauth2/v2/auth",
                    )?,
                    token_endpoint: Url::parse("https://oauth2.googleapis.com/token")?,
                    revocation_endpoint: Some(Url::parse("https://oauth2.googleapis.com/revoke")?),
                },
                "https://mail.google.com/".into(),
            ),
            Provider::MicrosoftGraph(g) => {
                if let Some(origin) = &g.test_origin {
                    let root = origin.trim_end_matches('/');
                    (
                        Self {
                            issuer: root.into(),
                            authorization_response_iss_parameter_supported: false,
                            authorization_endpoint: Url::parse(&format!("{root}/authorize"))?,
                            token_endpoint: Url::parse(&format!("{root}/token"))?,
                            revocation_endpoint: None,
                        },
                        g.scopes(),
                    )
                } else {
                    let registration = Registration {
                        client_id: client.client_id.clone(),
                        service: Provider::Microsoft {
                            tenant: g.tenant.clone(),
                        },
                    };
                    (Self::load(&registration, route)?.0, g.scopes())
                }
            }
            Provider::Microsoft { tenant } => {
                let base = format!("https://login.microsoftonline.com/{tenant}");
                (Self{issuer:format!("{base}/v2.0"),authorization_response_iss_parameter_supported:false,authorization_endpoint:Url::parse(&format!("{base}/oauth2/v2.0/authorize"))?,
                    token_endpoint:Url::parse(&format!("{base}/oauth2/v2.0/token"))?,revocation_endpoint:None},
                    "openid profile offline_access https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send".into())
            }
            Provider::Custom { issuer, scope } => {
                let metadata = Url::parse(&format!(
                    "{}/.well-known/openid-configuration",
                    issuer.trim_end_matches('/')
                ))?;
                let value = request(&metadata, None, false, route)?;
                let endpoints: Self = serde_json::from_value(value)
                    .context("Issuer metadata is missing required endpoints")?;
                ensure!(
                    endpoints.issuer == *issuer,
                    "Issuer metadata does not match the configured issuer"
                );
                for uri in [&endpoints.authorization_endpoint, &endpoints.token_endpoint]
                    .into_iter()
                    .chain(endpoints.revocation_endpoint.as_ref())
                {
                    ensure!(
                        uri.has_host()
                            && uri.username().is_empty()
                            && uri.password().is_none()
                            && uri.fragment().is_none()
                            && (uri.scheme() == "https"
                                || (metadata.scheme() == "http"
                                    && uri.origin() == metadata.origin())),
                        "Issuer published an unsafe endpoint"
                    );
                }
                (endpoints, scope.clone())
            }
        };
        Ok((endpoints, scope))
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Grant {
    pub endpoints: Endpoints,
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal: Option<super::identity::Principal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_mailbox: Option<String>,
    #[serde(skip)]
    pub id_token: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
    pub refresh_token: String,
    pub expires_at: u64,
    pub client_secret: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<ProxyLogin>,
}

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Grant {
    pub fn exchange(
        endpoints: Endpoints,
        client: &Registration,
        secret: String,
        mut form: Value,
        previous: Option<&str>,
        route: &Route,
    ) -> Result<Self> {
        form["client_id"] = json!(client.client_id);
        if !secret.is_empty() {
            form["client_secret"] = json!(secret);
        }
        let tokens = request(&endpoints.token_endpoint, Some(&form), false, route)?;
        ensure!(
            tokens["token_type"]
                .as_str()
                .is_some_and(|v| v.eq_ignore_ascii_case("Bearer")),
            "Provider did not issue a bearer token"
        );
        let valid =
            |v: &str| !v.is_empty() && v.len() <= 32768 && v.bytes().all(|c| matches!(c, 33..=126));
        let access = tokens["access_token"]
            .as_str()
            .filter(|v| valid(v))
            .context("Missing or invalid access token")?;
        let refresh=tokens["refresh_token"].as_str().or(previous).filter(|v|valid(v)).context("Provider did not issue offline access. Check the registration and grant offline consent")?;
        let seconds = tokens["expires_in"]
            .as_u64()
            .or_else(|| tokens["expires_in"].as_str()?.parse().ok())
            .context("Provider did not supply an access token lifetime")?;
        // Refresh just before expiry without continuously refreshing short-lived test/production tokens.
        let expires_at = now().saturating_add(seconds.saturating_sub((seconds / 10).min(60)));
        Ok(Self {
            endpoints,
            access_token: access.into(),
            principal: None,
            google_mailbox: None,
            id_token: tokens["id_token"]
                .as_str()
                .filter(|s| valid(s))
                .map(str::to_owned),
            scope: tokens["scope"].as_str().map(str::to_owned),
            refresh_token: refresh.into(),
            expires_at,
            client_secret: secret,
            proxy: route.login.clone(),
        })
    }
    pub fn stale(&self) -> bool {
        self.expires_at <= now()
    }
    pub fn refresh(&self, client: &Registration, route: &Route) -> Result<Self> {
        let mut next = Self::exchange(
            self.endpoints.clone(),
            client,
            self.client_secret.clone(),
            json!({"grant_type":"refresh_token","refresh_token":self.refresh_token}),
            Some(&self.refresh_token),
            route,
        )?;
        next.principal.clone_from(&self.principal);
        next.google_mailbox.clone_from(&self.google_mailbox);
        if next.scope.is_none() {
            next.scope.clone_from(&self.scope);
        }
        Ok(next)
    }
    pub fn revoke(&self, client: &Registration, route: &Route) -> Result<bool> {
        let Some(endpoint) = self.endpoints.revocation_endpoint.as_ref() else {
            return Ok(false);
        };
        let mut form = json!({"client_id":client.client_id,"token":self.refresh_token,"token_type_hint":"refresh_token"});
        if !self.client_secret.is_empty() {
            form["client_secret"] = json!(self.client_secret);
        }
        request(endpoint, Some(&form), true, route)?;
        Ok(true)
    }
}
