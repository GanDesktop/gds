//! Native authorization-code flow. A unique loopback listener and PKCE verifier stay
//! with the request until consent finishes, is cancelled, or its window closes.
mod callback;
mod desktop;
mod google;
mod identity;
mod provider;
use super::{clean_retired, mutation_lock, put, registry, stored};
use crate::entities::accounts::{
    Profile, Settings,
    oauth::{Provider, Registration},
};
use anyhow::{Context, Result, ensure};
use callback::Callback;
pub(crate) use desktop::microsoft_desktop;
pub(crate) use google::{GmailProfileError, google_desktop};
use provider::{Endpoints, Grant};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use url::Url;
use uuid::Uuid;

pub(crate) struct Flow {
    callback: Callback,
    identity_nonce: String,
    endpoints: Endpoints,
    url: Url,
    settings: Settings,
    client_secret: String,
    route: crate::shared::network::Route,
}
impl Flow {
    pub fn begin(
        mut settings: Settings,
        client: Registration,
        client_secret: String,
        route: crate::shared::network::Route,
    ) -> Result<Self> {
        if matches!(client.service, Provider::MicrosoftGraph(_)) {
            ensure!(
                client_secret.is_empty(),
                "Use a public desktop registration with delegated Graph permissions"
            );
        }
        ensure!(
            settings.ews.is_none() && settings.jmap.is_none(),
            "Choose a separate profile for OAuth, EWS or JMAP"
        );
        client.mailbox(&mut settings)?;
        if settings.name.trim().is_empty() {
            settings.name = settings.from.clone();
        }
        settings.normalize()?;
        let (endpoints, scope) = Endpoints::load(&client, &route)?;
        let callback = Callback::bind(&client.service.callback_path())?;
        let identity_nonce = callback::nonce()?;
        let mut url = endpoints.authorization_endpoint.clone();
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("response_type", "code")
                .append_pair("client_id", &client.client_id)
                .append_pair("redirect_uri", callback.redirect.as_str())
                .append_pair("scope", &scope)
                .append_pair("state", &callback.state)
                .append_pair("code_challenge", &callback.challenge())
                .append_pair("code_challenge_method", "S256")
                .append_pair("login_hint", &settings.imap.user);
            if matches!(client.service, Provider::Microsoft { .. }) {
                query.append_pair("nonce", &identity_nonce);
            }
            if matches!(client.service, Provider::Google) {
                query
                    .append_pair("access_type", "offline")
                    .append_pair("prompt", "consent");
            }
        }
        settings.oauth = Some(client);
        Ok(Self {
            callback,
            identity_nonce,
            endpoints,
            url,
            settings,
            client_secret,
            route,
        })
    }
    pub fn url(&self) -> &Url {
        &self.url
    }
    pub fn finish(
        mut self,
        previous: Option<&Profile>,
        cancel: &AtomicBool,
        verify_mailbox: impl FnOnce(&Settings, &str, &crate::shared::network::Route) -> Result<()>,
    ) -> Result<Profile> {
        let code = self.callback.wait(
            &self.endpoints.issuer,
            self.endpoints
                .authorization_response_iss_parameter_supported,
            cancel,
        )?;
        let client = self
            .settings
            .oauth
            .as_ref()
            .context("Missing registration")?;
        let secret = if self.client_secret.is_empty() {
            if let Some(old) = previous
                .filter(|p| !p.credential.is_nil() && p.settings.oauth.as_ref() == Some(client))
            {
                let prior: Grant = stored(old)?;
                prior.client_secret
            } else {
                String::new()
            }
        } else {
            self.client_secret
        };
        let mut grant = Grant::exchange(
            self.endpoints,
            client,
            secret,
            json!({"grant_type":"authorization_code","code":code,
            "redirect_uri":self.callback.redirect,"code_verifier":self.callback.verifier}),
            None,
            &self.route,
        )?;
        ensure!(!cancel.load(Ordering::Acquire), "Authorization cancelled");
        identity::verify(
            &self.settings,
            &mut grant,
            &self.identity_nonce,
            &self.route,
        )?;
        if let Provider::Microsoft { tenant } = &client.service
            && tenant != "consumers"
            && grant
                .principal
                .as_ref()
                .is_some_and(identity::Principal::personal)
        {
            // A common authority resolves the user's tenant only after the token exchange.
            self.settings.smtp.host = "smtp-mail.outlook.com".into();
        }
        if let Some(principal) = &grant.principal
            && let Some(old) = previous.filter(|p| {
                !p.credential.is_nil()
                    && p.settings.oauth.as_ref().is_some_and(|old| {
                        old.client_id == client.client_id
                            && matches!(old.service, Provider::Microsoft { .. })
                    })
            })
        {
            let previous_grant: Grant = stored(old)?;
            ensure!(
                previous_grant
                    .principal
                    .as_ref()
                    .is_none_or(|prior| prior == principal),
                "Microsoft authorized a different organizational or personal account. The existing profile was kept."
            );
        }
        // The provider's login_hint is advisory. Bind the grant to the mailbox
        // through a mailbox request before replacing the old credentials.
        verify_mailbox(&self.settings, &grant.access_token, &self.route)
            .context("The authorized account could not access the specified mailbox")?;
        if let Some(reg) = self.settings.oauth.as_mut()
            && let Provider::MicrosoftGraph(g) = &mut reg.service
            && let Some(scope) = &grant.scope
        {
            g.send &= g.granted(scope, "Mail.Send");
            g.write &= g.granted(scope, "Mail.ReadWrite");
        }
        let _lock = mutation_lock()?;
        ensure!(!cancel.load(Ordering::Acquire), "Authorization cancelled");
        let mut store = registry()?;
        let mut profile = Profile {
            id: previous.map_or_else(Uuid::new_v4, |p| p.id),
            revision: previous.map_or(0, |p| p.revision),
            enabled: true,
            credential: Uuid::new_v4(),
            settings: self.settings,
        };
        clean_retired(&store)?;
        store.stage_credential(&profile)?;
        put(&profile, &grant, false)?;
        if let Err(err) = store.save(&profile) {
            clean_retired(&store)?;
            return Err(err);
        }
        profile.revision += 1;
        clean_retired(&store)?;
        Ok(profile)
    }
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

#[derive(Clone, Copy)]
pub(crate) enum Revoked {
    Provider,
    Local,
    Unavailable,
}

/// Disable local connections and retire both tokens even when the provider has
/// no per-grant revocation endpoint or cannot be reached.
pub(crate) fn disconnect(profile: &Profile) -> Result<(Profile, Revoked)> {
    let _lock = mutation_lock()?;
    let mut store = registry()?;
    let mut current = store.get(profile.id)?;
    ensure!(
        current.revision == profile.revision,
        "Account changed before disconnect"
    );
    let client = current
        .settings
        .oauth
        .as_ref()
        .context("This account does not use OAuth")?
        .clone();
    let grant: Grant = stored(&current)?;
    current.enabled = false;
    current.credential = Uuid::nil();
    store.save(&current)?;
    current.revision += 1;
    let route = crate::shared::network::Route {
        network: current.settings.network.clone(),
        login: grant.proxy.clone(),
    };
    let result = match grant.revoke(&client, &route) {
        Ok(true) => Revoked::Provider,
        Ok(false) => Revoked::Local,
        Err(_) => Revoked::Unavailable,
    };
    clean_retired(&store)?;
    Ok((current, result))
}
