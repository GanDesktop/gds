//! Sign-in identity at authorization time. Mailbox access is checked separately.
use super::provider::{Grant, google_profile};
use crate::{
    entities::accounts::{Settings, oauth::Provider},
    shared::network::Route,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

const CONSUMER: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";

#[derive(Clone, Serialize, Deserialize, Eq, PartialEq, Debug)]
pub(crate) struct Principal {
    issuer: String,
    subject: String,
}

impl Principal {
    pub(crate) fn personal(&self) -> bool {
        self.issuer == format!("https://login.microsoftonline.com/{CONSUMER}/v2.0")
    }
}

pub(crate) fn verify(
    settings: &Settings,
    grant: &mut Grant,
    nonce: &str,
    route: &Route,
) -> Result<()> {
    let registration = settings
        .oauth
        .as_ref()
        .context("Missing OAuth registration")?;
    let login = &settings.imap.user;
    match &registration.service {
        Provider::Google => verify_google(grant, login, route)?,
        Provider::Microsoft { tenant } => {
            let token = grant
                .id_token
                .take()
                .context("Microsoft did not return an ID token for sign-in verification")?;
            grant.principal = Some(microsoft(
                &token,
                tenant,
                &registration.client_id,
                nonce,
                login,
                super::provider::now(),
            )?);
        }
        Provider::MicrosoftGraph(_) | Provider::Custom { .. } => {}
    }
    Ok(())
}

pub(super) fn verify_google(grant: &mut Grant, login: &str, route: &Route) -> Result<()> {
    let address = google_profile(&grant.access_token, route)?;
    ensure!(
        address.eq_ignore_ascii_case(login),
        "Google authorized a different mailbox. Use the primary Gmail or Workspace address for sign-in and configure sending aliases separately."
    );
    grant.google_mailbox = Some(address);
    Ok(())
}

fn microsoft(
    raw: &str,
    tenant: &str,
    client: &str,
    nonce: &str,
    login: &str,
    now: u64,
) -> Result<Principal> {
    // OIDC Core §3.1.3.7(6) permits validated token-endpoint TLS for this
    // code flow. This function only receives the direct response of the fixed
    // Microsoft HTTPS token endpoint, never browser-supplied or access tokens.
    let mut parts = raw.split('.');
    let decode = |text: Option<&str>| -> Result<Value> {
        Ok(serde_json::from_slice(&URL_SAFE_NO_PAD.decode(
            text.context("Missing Microsoft ID token segment")?,
        )?)?)
    };
    let header = decode(parts.next())?;
    let claims = decode(parts.next())?;
    ensure!(
        header["alg"] == "RS256"
            && parts
                .next()
                .and_then(|s| URL_SAFE_NO_PAD.decode(s).ok())
                .is_some_and(|signature| !signature.is_empty())
            && parts.next().is_none(),
        "Invalid Microsoft ID token"
    );
    let tid =
        Uuid::parse_str(claims["tid"].as_str().context("Missing Microsoft tenant")?)?.to_string();
    let issuer = format!("https://login.microsoftonline.com/{tid}/v2.0");
    let tenant_ok = match tenant {
        "common" => true,
        "consumers" => tid == CONSUMER,
        "organizations" => tid != CONSUMER,
        id => tid.eq_ignore_ascii_case(id),
    };
    ensure!(
        tenant_ok
            && claims["iss"] == issuer
            && claims["aud"] == client
            && claims.get("azp").is_none_or(|p| p == client),
        "Microsoft issued an ID token for a different application or tenant"
    );
    ensure!(
        claims["nonce"] == nonce
            && claims["exp"].as_u64().is_some_and(|exp| exp > now)
            && claims["iat"]
                .as_u64()
                .is_some_and(|iat| iat <= now.saturating_add(60))
            && claims
                .get("nbf")
                .is_none_or(|n| n.as_u64().is_some_and(|t| t <= now.saturating_add(60))),
        "Microsoft sign-in expired or belongs to another request"
    );
    let subject = claims["sub"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 255)
        .context("Microsoft did not return the sign-in subject")?;
    ensure!(
        claims["preferred_username"]
            .as_str()
            .is_some_and(|u| u.eq_ignore_ascii_case(login)),
        "Microsoft authorized a different sign-in name. Use your primary Microsoft sign-in name or organizational UPN. Configure sending aliases separately, or use Graph for a delegated mailbox."
    );
    Ok(Principal {
        issuer,
        subject: subject.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const ORG: &str = "a57a38bd-84cf-4dd7-aebb-ba2f7a18ba88";
    fn claims() -> Value {
        json!({"iss":format!("https://login.microsoftonline.com/{ORG}/v2.0"),"tid":ORG,"aud":"desktop",
            "sub":"user-a","nonce":"request","preferred_username":"User@org.example","iat":1000,"exp":1500})
    }
    fn token(claims: &Value) -> String {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256"}"#);
        let body = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap());
        format!("{header}.{body}.c2ln")
    }
    #[test]
    fn returned_claims_must_match_the_local_client_request_and_authority() {
        let verify = |v: &Value, tenant: &str| {
            microsoft(
                &token(v),
                tenant,
                "desktop",
                "request",
                "user@org.example",
                1200,
            )
        };
        for tenant in [ORG, "organizations", "common"] {
            assert!(verify(&claims(), tenant).is_ok());
        }
        assert!(verify(&claims(), "consumers").is_err());
        for (key, bad) in [
            ("iss", json!("https://other.invalid")),
            ("tid", json!(CONSUMER)),
            ("aud", json!("another-client")),
            ("azp", json!("another-client")),
            ("nonce", json!("replayed")),
            ("iat", json!(1600)),
            ("nbf", json!(1600)),
            ("exp", json!(1200)),
            ("sub", json!("")),
        ] {
            let mut invalid = claims();
            invalid[key] = bad;
            assert!(verify(&invalid, "common").is_err(), "{key}");
        }
        let mut external = claims();
        external["preferred_username"] = json!("somebody@org.example");
        external["email"] = json!("user@org.example");
        assert!(verify(&external, ORG).is_err());
    }
}
