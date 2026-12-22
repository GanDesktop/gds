//! OAuth2 Authorization Code + PKCE (`S256`) loopback authentication flow and token refresh
//! rotation for Google Calendar API v3 and Microsoft 365 Graph.

use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use url::{Url, form_urlencoded};
use uuid::Uuid;

use super::caldav::{HttpMethod, send_http_request};
use super::keyring::{AccountSecret, CredentialStore, OAuthGrant, item_label};

const MAX_CALLBACK_HEAD_BYTES: usize = 16 * 1024;
const TOKEN_EXPIRY_SKEW_SECS: i64 = 60;

/// Supported OAuth2 calendar providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OAuthProviderKind {
    Google,
    Microsoft,
}

/// Endpoint URLs, scopes, and extra authorize query parameters for an OAuth2 provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthEndpoints {
    pub auth_url: String,
    pub token_url: String,
    pub scopes: Vec<String>,
    pub extra_auth_params: Vec<(String, String)>,
}

impl OAuthEndpoints {
    /// Standard Google Calendar API v3 OAuth2 endpoints.
    #[must_use]
    pub fn google() -> Self {
        Self {
            auth_url: "https://accounts.google.com/o/oauth2/v2/auth".to_owned(),
            token_url: "https://oauth2.googleapis.com/token".to_owned(),
            scopes: vec![
                "https://www.googleapis.com/auth/calendar".to_owned(),
                "https://www.googleapis.com/auth/userinfo.email".to_owned(),
            ],
            extra_auth_params: vec![
                ("access_type".to_owned(), "offline".to_owned()),
                ("prompt".to_owned(), "consent".to_owned()),
            ],
        }
    }

    /// Microsoft identity platform v2.0 endpoints for Microsoft 365 Graph (`common` when empty).
    #[must_use]
    pub fn microsoft(tenant: &str) -> Self {
        let tenant = {
            let trimmed = tenant.trim();
            if trimmed.is_empty() {
                "common"
            } else {
                trimmed
            }
        };
        Self {
            auth_url: format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/authorize"),
            token_url: format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token"),
            scopes: vec![
                "offline_access".to_owned(),
                "Calendars.ReadWrite".to_owned(),
                "User.Read".to_owned(),
            ],
            extra_auth_params: Vec::new(),
        }
    }
}

/// RFC 7636 PKCE (`S256`) code verifier, derived challenge, and CSRF `state` token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PkceChallenge {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

impl PkceChallenge {
    /// Generates a fresh 32-byte random PKCE verifier (43 base64url chars) and CSRF `state`.
    #[must_use]
    pub fn generate() -> Self {
        let mut bytes = [0_u8; 32];
        let a = *Uuid::new_v4().as_bytes();
        let b = *Uuid::new_v4().as_bytes();
        bytes[..16].copy_from_slice(&a);
        bytes[16..].copy_from_slice(&b);
        let verifier = URL_SAFE_NO_PAD.encode(bytes);
        let state = Uuid::new_v4().simple().to_string();
        Self::from_verifier_and_state(verifier, state)
    }

    /// Deterministically computes the `S256` challenge from an existing verifier and `state`.
    #[must_use]
    pub fn from_verifier_and_state(verifier: impl Into<String>, state: impl Into<String>) -> Self {
        let verifier = verifier.into();
        let state = state.into();
        let digest = Sha256::digest(verifier.as_bytes());
        let challenge = URL_SAFE_NO_PAD.encode(digest);
        Self {
            verifier,
            challenge,
            state,
        }
    }
}

/// Errors produced during OAuth2 loopback authorization, token exchange, or refresh.
#[derive(Debug, thiserror::Error)]
pub enum OAuthError {
    #[error("invalid OAuth2 configuration: {0}")]
    InvalidConfig(String),
    #[error("OAuth2 authorization cancelled")]
    Cancelled,
    #[error("OAuth2 state mismatch")]
    StateMismatch,
    #[error("OAuth2 provider denied authorization: {error}")]
    ProviderDenied {
        error: String,
        description: Option<String>,
    },
    #[error("OAuth2 HTTP error: {0}")]
    Http(String),
    #[error("OAuth2 response parse error: {0}")]
    Parse(String),
    #[error("OAuth2 keyring error: {0}")]
    Keyring(String),
    #[error("OAuth2 I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Ephemeral `127.0.0.1` loopback HTTP listener receiving the OAuth2 redirect callback.
pub struct LoopbackOAuthCallback {
    listener: TcpListener,
    callback_path: String,
    redirect_uri: String,
}

impl LoopbackOAuthCallback {
    /// Binds `127.0.0.1:0` and computes `http://127.0.0.1:<port><normalized_path>`.
    ///
    /// # Errors
    ///
    /// Returns [`OAuthError::Io`] if binding the loopback socket or inspecting its address fails.
    pub async fn bind(callback_path: &str) -> Result<Self, OAuthError> {
        let trimmed = callback_path.trim();
        let normalized_path = if trimmed.is_empty() {
            "/oauth2/callback".to_owned()
        } else if trimmed.starts_with('/') {
            trimmed.to_owned()
        } else {
            format!("/{trimmed}")
        };
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let redirect_uri = format!("http://127.0.0.1:{port}{normalized_path}");
        Ok(Self {
            listener,
            callback_path: normalized_path,
            redirect_uri,
        })
    }

    #[must_use]
    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// Builds the provider authorization URL with PKCE `S256`, `state`, scopes, and extra params.
    ///
    /// # Errors
    ///
    /// Returns [`OAuthError::InvalidConfig`] when `client_id` is empty or `endpoints.auth_url`
    /// is invalid.
    pub fn authorization_url(
        &self,
        endpoints: &OAuthEndpoints,
        client_id: &str,
        pkce: &PkceChallenge,
        login_hint: Option<&str>,
    ) -> Result<Url, OAuthError> {
        let client_id = client_id.trim();
        if client_id.is_empty() {
            return Err(OAuthError::InvalidConfig(
                "OAuth2 client_id must not be empty".to_owned(),
            ));
        }
        let mut url = Url::parse(&endpoints.auth_url)
            .map_err(|err| OAuthError::InvalidConfig(format!("invalid auth_url: {err}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("response_type", "code");
            pairs.append_pair("client_id", client_id);
            pairs.append_pair("redirect_uri", &self.redirect_uri);
            if !endpoints.scopes.is_empty() {
                pairs.append_pair("scope", &endpoints.scopes.join(" "));
            }
            pairs.append_pair("state", &pkce.state);
            pairs.append_pair("code_challenge", &pkce.challenge);
            pairs.append_pair("code_challenge_method", "S256");
            if let Some(hint) = login_hint.map(str::trim).filter(|s| !s.is_empty()) {
                pairs.append_pair("login_hint", hint);
            }
            for (k, v) in &endpoints.extra_auth_params {
                pairs.append_pair(k, v);
            }
        }
        Ok(url)
    }

    /// Waits for the browser redirect on `callback_path` or cancellation via `cancel`.
    ///
    /// Non-callback browser requests (such as `/favicon.ico`) receive `404 Not Found` and are
    /// ignored while continuing to wait for the real authorization callback.
    ///
    /// # Errors
    ///
    /// Returns [`OAuthError::Cancelled`], [`OAuthError::ProviderDenied`],
    /// [`OAuthError::StateMismatch`], [`OAuthError::Parse`], or [`OAuthError::Io`].
    pub async fn wait_for_code(
        self,
        expected_state: &str,
        mut cancel: oneshot::Receiver<()>,
    ) -> Result<String, OAuthError> {
        loop {
            let (mut stream, _) = tokio::select! {
                _ = &mut cancel => return Err(OAuthError::Cancelled),
                accepted = self.listener.accept() => accepted?,
            };
            let Some(target) = read_request_target(&mut stream).await? else {
                let _ = write_plain_response(&mut stream, 400, "Bad Request", "Bad Request").await;
                continue;
            };
            let Ok(parsed) = Url::parse(&format!("http://127.0.0.1{target}")) else {
                let _ = write_plain_response(&mut stream, 400, "Bad Request", "Bad Request").await;
                continue;
            };
            if parsed.path() != self.callback_path {
                let _ = write_plain_response(&mut stream, 404, "Not Found", "Not Found").await;
                continue;
            }

            let mut code: Option<String> = None;
            let mut state: Option<String> = None;
            let mut error: Option<String> = None;
            let mut error_description: Option<String> = None;
            for (k, v) in parsed.query_pairs() {
                match k.as_ref() {
                    "code" => code = Some(v.into_owned()),
                    "state" => state = Some(v.into_owned()),
                    "error" => error = Some(v.into_owned()),
                    "error_description" => error_description = Some(v.into_owned()),
                    _ => {}
                }
            }

            if let Some(err) = error.filter(|s| !s.is_empty()) {
                let detail = error_description
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&err);
                let _ = write_html_response(
                    &mut stream,
                    "Authorization Failed",
                    &format!("Authorization was denied ({detail}). You may close this tab."),
                )
                .await;
                return Err(OAuthError::ProviderDenied {
                    error: err,
                    description: error_description,
                });
            }

            if state.as_deref() != Some(expected_state) {
                let _ = write_html_response(
                    &mut stream,
                    "Authorization Failed",
                    "Security state verification failed. You may close this tab and try again.",
                )
                .await;
                return Err(OAuthError::StateMismatch);
            }

            if let Some(auth_code) = code.filter(|s| !s.is_empty()) {
                let _ = write_html_response(
                    &mut stream,
                    "Authorization Complete",
                    "GDS Calendar is now connected. You may close this tab.",
                )
                .await;
                return Ok(auth_code);
            }

            let _ = write_html_response(
                &mut stream,
                "Authorization Failed",
                "No authorization code was returned. You may close this tab and try again.",
            )
            .await;
            return Err(OAuthError::Parse(
                "missing authorization code in callback".to_owned(),
            ));
        }
    }
}

#[derive(Debug, Deserialize)]
struct TokenEndpointResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
    token_type: Option<String>,
    scope: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

/// Exchanges an authorization code and PKCE verifier for an [`OAuthGrant`].
///
/// # Errors
///
/// Returns [`OAuthError::InvalidConfig`], [`OAuthError::Http`], or [`OAuthError::Parse`].
#[allow(clippy::too_many_arguments)]
pub async fn exchange_code(
    token_url: &str,
    client_id: &str,
    client_secret: Option<&str>,
    redirect_uri: &str,
    code: &str,
    code_verifier: &str,
    now_unix: i64,
    tls_config: Option<&Arc<rustls::ClientConfig>>,
) -> Result<OAuthGrant, OAuthError> {
    if client_id.trim().is_empty() {
        return Err(OAuthError::InvalidConfig(
            "OAuth2 client_id must not be empty".to_owned(),
        ));
    }
    let clean_secret = client_secret.map(str::trim).filter(|s| !s.is_empty());
    let body = {
        let mut form = form_urlencoded::Serializer::new(String::new());
        form.append_pair("grant_type", "authorization_code")
            .append_pair("code", code)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("client_id", client_id.trim())
            .append_pair("code_verifier", code_verifier);
        if let Some(secret) = clean_secret {
            form.append_pair("client_secret", secret);
        }
        form.finish()
    };
    let parsed = post_token_form(token_url, &body, tls_config).await?;
    let access_token = parsed
        .access_token
        .filter(|s| !s.is_empty())
        .ok_or_else(|| OAuthError::Parse("token response missing access_token".to_owned()))?;
    Ok(OAuthGrant {
        access_token,
        refresh_token: parsed.refresh_token.filter(|s| !s.is_empty()),
        expires_at_unix: parsed.expires_in.map(|secs| now_unix.saturating_add(secs)),
        token_type: parsed
            .token_type
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Bearer".to_owned()),
        scope: parsed.scope.filter(|s| !s.is_empty()),
        client_secret: clean_secret.map(str::to_owned),
    })
}

/// Refreshes an [`OAuthGrant`], rotating `refresh_token` when the server returns a new one.
///
/// # Errors
///
/// Returns [`OAuthError::InvalidConfig`] when `refresh_token` is absent, or HTTP/parse errors.
pub async fn refresh_grant(
    token_url: &str,
    client_id: &str,
    current: &OAuthGrant,
    now_unix: i64,
    tls_config: Option<&Arc<rustls::ClientConfig>>,
) -> Result<OAuthGrant, OAuthError> {
    let refresh_token = current
        .refresh_token
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            OAuthError::InvalidConfig(
                "cannot refresh OAuth2 grant without refresh_token".to_owned(),
            )
        })?;
    let body = {
        let mut form = form_urlencoded::Serializer::new(String::new());
        form.append_pair("grant_type", "refresh_token")
            .append_pair("refresh_token", refresh_token)
            .append_pair("client_id", client_id.trim());
        if let Some(secret) = current.client_secret.as_deref().filter(|s| !s.is_empty()) {
            form.append_pair("client_secret", secret);
        }
        form.finish()
    };
    let parsed = post_token_form(token_url, &body, tls_config).await?;
    let access_token = parsed
        .access_token
        .filter(|s| !s.is_empty())
        .ok_or_else(|| OAuthError::Parse("refresh response missing access_token".to_owned()))?;
    Ok(OAuthGrant {
        access_token,
        refresh_token: parsed
            .refresh_token
            .filter(|s| !s.is_empty())
            .or_else(|| current.refresh_token.clone()),
        expires_at_unix: parsed.expires_in.map(|secs| now_unix.saturating_add(secs)),
        token_type: parsed
            .token_type
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| current.token_type.clone()),
        scope: parsed
            .scope
            .filter(|s| !s.is_empty())
            .or_else(|| current.scope.clone()),
        client_secret: current.client_secret.clone(),
    })
}

/// Loads an account's [`OAuthGrant`] from `creds`, refreshing and persisting it if expiring
/// within 60 seconds of `now_unix`.
///
/// # Errors
///
/// Returns [`OAuthError::Keyring`], [`OAuthError::InvalidConfig`], [`OAuthError::Http`], or
/// [`OAuthError::Parse`].
pub async fn ensure_fresh_access_token(
    account_id: &str,
    display_name: &str,
    token_url: &str,
    client_id: &str,
    creds: &CredentialStore,
    now_unix: i64,
    tls_config: Option<&Arc<rustls::ClientConfig>>,
) -> Result<OAuthGrant, OAuthError> {
    let grant = match creds
        .load(account_id)
        .await
        .map_err(|err| OAuthError::Keyring(err.to_string()))?
    {
        Some(AccountSecret::OAuth(g)) => g,
        Some(AccountSecret::Password { .. }) => {
            return Err(OAuthError::InvalidConfig(
                "stored credential is a password, not an OAuth2 grant".to_owned(),
            ));
        }
        None => {
            return Err(OAuthError::Keyring(
                "no OAuth2 credential stored for account".to_owned(),
            ));
        }
    };

    if grant
        .expires_at_unix
        .is_none_or(|exp| exp > now_unix.saturating_add(TOKEN_EXPIRY_SKEW_SECS))
    {
        return Ok(grant);
    }

    let refreshed = refresh_grant(token_url, client_id, &grant, now_unix, tls_config).await?;
    creds
        .store(
            account_id,
            &item_label(display_name, account_id),
            &AccountSecret::OAuth(refreshed.clone()),
        )
        .await
        .map_err(|err| OAuthError::Keyring(err.to_string()))?;
    Ok(refreshed)
}

async fn post_token_form(
    token_url: &str,
    form_body: &str,
    tls_config: Option<&Arc<rustls::ClientConfig>>,
) -> Result<TokenEndpointResponse, OAuthError> {
    let resp = send_http_request(
        HttpMethod::Post,
        token_url,
        None,
        &[
            ("Content-Type", "application/x-www-form-urlencoded"),
            ("Accept", "application/json"),
        ],
        form_body.as_bytes(),
        tls_config,
    )
    .await
    .map_err(|err| OAuthError::Http(err.to_string()))?;

    if !(200..300).contains(&resp.status) {
        if let Ok(err_body) = serde_json::from_slice::<TokenEndpointResponse>(&resp.body)
            && let Some(code) = err_body.error
        {
            let desc = err_body
                .error_description
                .map(|d| format!(": {d}"))
                .unwrap_or_default();
            return Err(OAuthError::Http(format!(
                "token endpoint HTTP {}: {code}{desc}",
                resp.status
            )));
        }
        let detail = String::from_utf8_lossy(&resp.body);
        return Err(OAuthError::Http(format!(
            "token endpoint HTTP {}: {detail}",
            resp.status
        )));
    }

    serde_json::from_slice(&resp.body)
        .map_err(|err| OAuthError::Parse(format!("invalid token JSON: {err}")))
}

async fn read_request_target(stream: &mut TcpStream) -> Result<Option<String>, OAuthError> {
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
        if buf.len() >= MAX_CALLBACK_HEAD_BYTES {
            return Ok(None);
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let text = String::from_utf8_lossy(&buf);
    let Some(first_line) = text.lines().next() else {
        return Ok(None);
    };
    let mut parts = first_line.split_whitespace();
    let _method = parts.next();
    Ok(parts.next().map(str::to_owned))
}

async fn write_plain_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body: &str,
) -> std::io::Result<()> {
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await
}

async fn write_html_response(
    stream: &mut TcpStream,
    heading: &str,
    message: &str,
) -> std::io::Result<()> {
    let body = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>{}</title></head><body><h1>{}</h1><p>{}</p></body></html>",
        escape_html(heading),
        escape_html(heading),
        escape_html(message),
    );
    let resp = format!(
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await
}

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests;
