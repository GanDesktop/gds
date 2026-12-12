//! A task keeps its connection settings across folder, account and window switches.
//! The renderer and the parent process never receive a saved profile's passwords.
use super::Protocol;
use crate::entities::accounts::{self, Profile, credentials};
use anyhow::{Context, Result, ensure};
use std::{env, process::Command, sync::Arc};
use uuid::Uuid;

#[derive(Clone, Default)]
pub(crate) enum Account {
    #[default]
    Environment,
    Saved(Arc<Profile>),
}

impl Account {
    pub(crate) fn start(requested: Option<Uuid>) -> Result<Self> {
        if requested.is_none() && (super::incoming_configured() || super::outgoing_configured()) {
            return Ok(Self::Environment);
        }
        let store = accounts::registry()?;
        let Some(id) = requested.or(store.active()?) else {
            return Ok(Self::Environment);
        };
        let config = store
            .list()?
            .into_iter()
            .find(|p| p.id == id && p.enabled)
            .context("Account is missing or disabled")?;
        Ok(Self::Saved(Arc::new(config)))
    }

    pub(crate) fn jmap(&self) -> Option<crate::entities::accounts::jmap::Jmap> {
        match self {
            Self::Saved(p) => p.settings.jmap.clone(),
            Self::Environment => super::jmap::environment(),
        }
    }
    pub(crate) fn has_incoming(&self) -> bool {
        match self {
            Self::Environment => super::incoming_configured(),
            Self::Saved(p) => p.enabled,
        }
    }
    pub(crate) fn has_outgoing(&self) -> bool {
        match self {
            Self::Environment => super::outgoing_configured(),
            Self::Saved(p) => {
                p.enabled
                    && p.settings.graph().is_none_or(|g| g.send)
                    && p.settings.ews.as_ref().is_none_or(|e| e.send)
            }
        }
    }
    pub(crate) fn supports_gmail_submission(&self) -> bool {
        use crate::entities::accounts::oauth::Provider;
        let Self::Saved(profile) = self else {
            return false;
        };
        let settings = &profile.settings;
        profile.enabled
            && !profile.credential.is_nil()
            && settings
                .oauth
                .as_ref()
                .is_some_and(|registration| registration.service == Provider::Google)
            && settings.jmap.is_none()
            && settings.ews.is_none()
            && settings.sent_mode.as_deref() == Some("server")
            && settings.imap.host.eq_ignore_ascii_case("imap.gmail.com")
            && settings.smtp.host.eq_ignore_ascii_case("smtp.gmail.com")
            && !settings.smtp.user.is_empty()
            && settings.smtp.user.eq_ignore_ascii_case(&settings.imap.user)
    }

    pub(super) fn check_gmail_submission_account(&self) -> Result<()> {
        ensure!(
            self.supports_gmail_submission(),
            "Select a Google OAuth mailbox with server-managed Sent copies"
        );
        let Self::Saved(profile) = self else {
            unreachable!()
        };
        let live = accounts::registry()?.connection(profile)?;
        ensure!(
            live.credential == profile.credential,
            "Account settings changed. Reopen this account before Gmail submission"
        );
        Ok(())
    }

    /// Saved searches follow an edited profile; environment accounts retain their endpoint identity.
    pub(crate) fn profile_key(&self) -> Result<String> {
        match self {
            Self::Saved(p) => Ok(p.id.to_string()),
            Self::Environment => self.incoming_key(),
        }
    }
    pub(crate) fn incoming_key(&self) -> Result<String> {
        match self {
            Self::Environment => super::configured_account_key(),
            Self::Saved(p) => Ok(p.storage_key(true)),
        }
    }
    pub(crate) fn sender_key(&self) -> Result<String> {
        match self {
            Self::Environment => super::configured_sender_key(),
            Self::Saved(p) => Ok(p.storage_key(false)),
        }
    }
    pub(crate) fn sender_address(&self) -> Option<String> {
        match self {
            Self::Saved(p) => p
                .settings
                .graph()
                .and_then(|g| g.mailbox.clone())
                .or_else(|| p.settings.ews.as_ref().and_then(|e| e.mailbox.clone()))
                .or_else(|| Some(p.settings.from.clone())),
            Self::Environment => [
                "GDS_MAIL_FROM",
                "GDS_MAIL_JMAP_USER",
                "GDS_MAIL_SMTP_USER",
                "GDS_MAIL_USER",
            ]
            .into_iter()
            .find_map(|key| env::var(key).ok().filter(|v| !v.is_empty())),
        }
    }
    pub(crate) fn provider_key(&self, local: bool) -> &'static str {
        if local {
            return "mail-provider-local";
        }
        match self {
            Self::Saved(p) => p.settings.service_kind().label_key(),
            Self::Environment => {
                if !self.has_incoming() && !self.has_outgoing() {
                    return "mail-provider-local";
                }
                if let Some(jmap) = self.jmap() {
                    return if jmap.session_url.to_ascii_lowercase().contains("fastmail.") {
                        "mail-provider-fastmail"
                    } else {
                        "mail-provider-jmap"
                    };
                }
                let host = env::var("GDS_MAIL_IMAP_HOST").unwrap_or_default();
                let addr = self
                    .sender_address()
                    .or_else(|| self.identity())
                    .unwrap_or_default();
                let detected = accounts::ServiceKind::detect(&host, &addr);
                if detected == accounts::ServiceKind::Imap && host.is_empty() {
                    "mail-provider-environment"
                } else {
                    detected.label_key()
                }
            }
        }
    }

    pub(crate) fn identity(&self) -> Option<String> {
        match self {
            Self::Saved(p) => Some(p.settings.name.clone()),
            Self::Environment => [
                "GDS_MAIL_JMAP_USER",
                "GDS_MAIL_IMAP_USER",
                "GDS_MAIL_USER",
                "GDS_MAIL_SMTP_USER",
                "GDS_MAIL_FROM",
            ]
            .into_iter()
            .find_map(|key| env::var(key).ok().filter(|v| !v.is_empty())),
        }
    }
    pub(crate) fn addresses(&self) -> Vec<String> {
        match self {
            Self::Saved(p) => vec![
                p.settings.from.clone(),
                p.settings.imap.user.clone(),
                p.settings.smtp.user.clone(),
            ],
            Self::Environment => [
                "GDS_MAIL_FROM",
                "GDS_MAIL_USER",
                "GDS_MAIL_SMTP_USER",
                "GDS_MAIL_IMAP_USER",
            ]
            .into_iter()
            .filter_map(|k| env::var(k).ok())
            .collect(),
        }
    }

    pub(crate) fn sent_copy_settings(&self) -> (Option<String>, Option<String>) {
        if self.object_mail() {
            return (Some("server".into()), None);
        }
        match self {
            Self::Saved(p) => (p.settings.sent_mode.clone(), p.settings.sent_folder.clone()),
            Self::Environment => (
                env::var("GDS_MAIL_SENT_MODE").ok(),
                env::var("GDS_MAIL_SENT_FOLDER").ok(),
            ),
        }
    }

    pub(crate) fn network_route(&self) -> Result<crate::shared::network::Route> {
        match self {
            Self::Environment => Ok(Default::default()),
            Self::Saved(p) => {
                let live = accounts::registry()?.connection(p)?;
                credentials::route(Some(&live), &live.settings.network, None)
            }
        }
    }
    pub(crate) fn configure_network(&self, command: &mut Command) -> Result<()> {
        self.network_route()?.configure(command)
    }
    pub(crate) fn configure_worker(&self, cmd: &mut Command, protocol: Protocol) -> Result<()> {
        let Self::Saved(profile) = self else {
            cmd.env("GDS_MAIL_BUILD_VERSION", env!("CARGO_PKG_VERSION"));
            if let Some(j) = self.jmap() {
                let secret = env::var("GDS_MAIL_JMAP_PASSWORD")
                    .or_else(|_| env::var("GDS_MAIL_PASSWORD"))
                    .context("Enter a JMAP password")?;
                super::jmap::configure(cmd, &j, &secret, &self.incoming_key()?)?;
            }
            return self.configure_network(cmd);
        };
        let current = accounts::registry()?.connection(profile)?;
        if let Some(g) = current.settings.graph() {
            let (token, scope) = credentials::oauth::access(&current)?;
            super::graph::configure(
                cmd,
                &current.settings,
                &token,
                &scope.unwrap_or_else(|| g.scopes()),
                &current.storage_key(true),
            )?;
            return credentials::route(Some(&current), &current.settings.network, None)?
                .configure(cmd);
        }
        let endpoint = match protocol {
            Protocol::Imap => &current.settings.imap,
            Protocol::Smtp => &current.settings.smtp,
        };
        let oauth = current.settings.oauth.is_some();
        let secret = if oauth {
            credentials::oauth::token(&current)
        } else {
            credentials::passwords(&current).map(|p| match protocol {
                Protocol::Imap => p.imap,
                Protocol::Smtp => p.smtp,
            })
        }
        .map_err(|e| {
            super::monitor::failure(
                Some(76),
                &format!("Cannot use the saved account credentials: {e}"),
            )
        })?;
        if current.settings.ews.is_some() {
            super::ews::configure(cmd, &current.settings, &secret, &current.storage_key(true))?;
        } else if let Some(j) = &current.settings.jmap {
            super::jmap::configure(cmd, j, &secret, &current.storage_key(true))?;
        } else {
            Self::set_worker(cmd, protocol, endpoint, secret, &current.settings.from);
        }
        credentials::route(Some(&current), &current.settings.network, None)?.configure(cmd)?;
        if oauth {
            cmd.env(format!("GDS_MAIL_{}_AUTH", protocol.name()), "xoauth2");
        }
        Ok(())
    }

    pub(crate) fn set_worker(
        cmd: &mut Command,
        protocol: Protocol,
        endpoint: &crate::entities::accounts::Endpoint,
        secret: String,
        from: &str,
    ) {
        for (k, _) in env::vars_os() {
            if k.as_encoded_bytes().starts_with(b"GDS_MAIL_") {
                cmd.env_remove(k);
            }
        }
        cmd.env("GDS_MAIL_BUILD_VERSION", env!("CARGO_PKG_VERSION"));
        let prefix = format!("GDS_MAIL_{}", protocol.name());
        cmd.env(format!("{prefix}_HOST"), &endpoint.host)
            .env(format!("{prefix}_PORT"), endpoint.port.to_string())
            .env(format!("{prefix}_SECURITY"), endpoint.security.wire())
            .env(format!("{prefix}_USER"), &endpoint.user)
            .env(format!("{prefix}_PASSWORD"), secret)
            .env("GDS_MAIL_FROM", from);
    }
}

impl crate::features::protection::AccountScope for Account {
    fn protection_scope(&self) -> Result<String> {
        if !self.has_incoming() && !self.has_outgoing() {
            Ok("standalone-document".to_owned())
        } else {
            self.profile_key().or_else(|_| self.sender_key())
        }
    }
}
