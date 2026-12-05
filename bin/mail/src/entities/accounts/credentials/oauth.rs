//! Account-bound OAuth grants used by both interactive setup and transport.
mod identity;
mod provider;
use super::{clean_retired, mutation_lock, put, stored};
use crate::entities::accounts::{Profile, oauth::Provider, registry};
use anyhow::{Context, Result, ensure};
pub(crate) use identity::verify;
pub(crate) use provider::{Endpoints, Grant};
use serde::Deserialize;
use uuid::Uuid;
#[derive(Debug, Deserialize, thiserror::Error)]
#[serde(rename_all = "lowercase")]
pub(crate) enum GmailProfileError {
    #[error(
        "Enable the Gmail API in the Google Cloud project for this desktop registration, wait a few minutes, then try again"
    )]
    Disabled,
    #[error("Sign in again and grant the requested Gmail mail permission")]
    Scope,
    #[error(
        "Google denied access to the mailbox profile (HTTP 403). Check account or organization access policies"
    )]
    Forbidden,
    #[error("Google rejected the access token. Sign in again")]
    Unauthenticated,
    #[error("Gmail is temporarily unavailable or rate-limited. Try again later")]
    Retry,
    #[error("Could not connect to Gmail. Check your network and proxy settings")]
    Connection,
    #[error("Could not verify the signed-in Gmail mailbox")]
    Other,
}

pub(crate) fn token(profile: &Profile) -> Result<String> {
    Ok(access(profile)?.0)
}
/// Consult the last token response locally, including any scope reduction during refresh.
pub(crate) fn cached_graph_send(profile: &Profile) -> Result<bool> {
    let graph = profile.settings.graph().context("Missing Graph profile")?;
    let grant: Grant = stored(profile)?;
    Ok(graph.send
        && grant
            .scope
            .as_deref()
            .is_none_or(|scope| graph.granted(scope, "Mail.Send")))
}

pub(crate) fn access(profile: &Profile) -> Result<(String, Option<String>)> {
    let _lock = mutation_lock()?;
    let mut store = registry()?;
    let mut current = store.get(profile.id)?;
    ensure!(
        current.enabled && current.revision == profile.revision && !current.credential.is_nil(),
        "Account disconnected or changed. Reopen Account settings"
    );
    let client = current
        .settings
        .oauth
        .as_ref()
        .context("Missing OAuth registration")?;
    let mut grant: Grant = stored(&current)?;
    ensure!(
        !matches!(client.service, Provider::Microsoft { .. }) || grant.principal.is_some(),
        "Sign in again in Account settings to verify the Microsoft identity of this older profile"
    );
    let route = crate::shared::network::Route {
        network: current.settings.network.clone(),
        login: grant.proxy.clone(),
    };
    let verify_google = matches!(client.service, Provider::Google)
        && !grant
            .google_mailbox
            .as_ref()
            .is_some_and(|m| m.eq_ignore_ascii_case(&current.settings.imap.user));
    if !grant.stale() && !verify_google {
        return Ok((grant.access_token, grant.scope));
    }
    if grant.stale() {
        let next = match grant.refresh(client, &route) {
            Err(error) if error.is::<provider::InvalidGrant>() => {
                current.enabled = false;
                current.credential = Uuid::nil();
                store.save(&current)?;
                clean_retired(&store)?;
                return Err(error);
            }
            result => result?,
        };
        // A migrated grant remains unusable for mail until its owner is
        // verified. Keep a rotated refresh token if the profile API is offline.
        if verify_google && grant.refresh_token != next.refresh_token {
            put(&current, &next, true)?;
        }
        grant = next;
    }
    if verify_google {
        identity::verify_google(&mut grant, &current.settings.imap.user, &route)?;
    }
    put(&current, &grant, true)?;
    Ok((grant.access_token, grant.scope))
}
