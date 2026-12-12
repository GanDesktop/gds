//! Named IMAP/SMTP profiles. This database contains connection metadata and keyring
//! references. Mail received with different profiles keeps distinct storage identities.
pub(crate) mod credentials;
pub(crate) mod ews;
pub(crate) mod graph;
pub(crate) mod jmap;
pub(crate) mod oauth;
use std::{net::IpAddr, path::Path, time::Duration};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Security {
    Tls,
    Starttls,
    PlainLocal,
}

impl Security {
    pub fn wire(self) -> &'static str {
        match self {
            Self::Tls => "tls",
            Self::Starttls => "starttls",
            Self::PlainLocal => "plain-local",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Endpoint {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub user: String,
}

impl Endpoint {
    pub(crate) fn has_valid_server(&self) -> bool {
        let host = self.host.trim().trim_end_matches('.');
        self.port > 0
            && !host.is_empty()
            && !host
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || "/@?#".contains(c))
    }

    pub(crate) fn normalize(&mut self) -> Result<()> {
        self.host = self.host.trim().trim_end_matches('.').to_ascii_lowercase();
        self.user = self.user.trim().to_owned();
        ensure!(
            self.has_valid_server(),
            "Enter a server hostname and a port between 1 and 65535"
        );
        ensure!(
            !self.user.is_empty() && !self.user.chars().any(char::is_control),
            "Enter a mailbox username"
        );
        if let Ok(ip) = self.host.parse::<IpAddr>() {
            self.host = ip.to_string();
        }
        if self.security == Security::PlainLocal {
            ensure!(
                self.host == "localhost"
                    || self.host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()),
                "Plaintext connections are available only for a local test server"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub name: String,
    pub from: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jmap: Option<jmap::Jmap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ews: Option<ews::Ews>,
    #[serde(default = "unused_endpoint")]
    pub imap: Endpoint,
    #[serde(default = "unused_endpoint")]
    pub smtp: Endpoint,
    #[serde(default)]
    pub sent_mode: Option<String>,
    #[serde(default)]
    pub sent_folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth: Option<oauth::Registration>,
    #[serde(
        default,
        skip_serializing_if = "crate::shared::network::Network::is_default"
    )]
    pub network: crate::shared::network::Network,
}

fn unused_endpoint() -> Endpoint {
    Endpoint {
        host: String::new(),
        port: 0,
        security: Security::Tls,
        user: String::new(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServiceKind {
    Google,
    Microsoft365,
    Outlook,
    Exchange,
    Icloud,
    Qq,
    NetEase163,
    NetEase126,
    Fastmail,
    Yahoo,
    Jmap,
    Imap,
}

impl ServiceKind {
    pub(crate) fn detect(host: &str, address: &str) -> Self {
        let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
        let domain = address
            .trim()
            .rsplit_once('@')
            .map(|(_, d)| d.trim_end_matches('>').trim().to_ascii_lowercase())
            .unwrap_or_default();
        if host.ends_with(".gmail.com")
            || host == "imap.gmail.com"
            || host.ends_with(".googlemail.com")
            || matches!(domain.as_str(), "gmail.com" | "googlemail.com")
        {
            return Self::Google;
        }
        if host.ends_with(".office365.com")
            || host.ends_with(".outlook.com")
            || host == "outlook.office365.com"
            || matches!(
                domain.as_str(),
                "outlook.com" | "hotmail.com" | "live.com" | "msn.com"
            )
        {
            return Self::Outlook;
        }
        if host.ends_with(".me.com")
            || host.ends_with(".icloud.com")
            || matches!(domain.as_str(), "icloud.com" | "me.com" | "mac.com")
        {
            return Self::Icloud;
        }
        if host.ends_with(".qq.com")
            || host == "imap.qq.com"
            || matches!(domain.as_str(), "qq.com" | "foxmail.com")
        {
            return Self::Qq;
        }
        if host.ends_with(".163.com") || domain == "163.com" {
            return Self::NetEase163;
        }
        if host.ends_with(".126.com") || domain == "126.com" {
            return Self::NetEase126;
        }
        if host.ends_with(".fastmail.com")
            || host.ends_with(".fastmail.fm")
            || matches!(domain.as_str(), "fastmail.com" | "fastmail.fm")
        {
            return Self::Fastmail;
        }
        if host.ends_with(".yahoo.com") || domain == "yahoo.com" {
            return Self::Yahoo;
        }
        Self::Imap
    }

    pub(crate) const fn label_key(self) -> &'static str {
        match self {
            Self::Google => "mail-provider-google",
            Self::Microsoft365 => "mail-provider-microsoft-365",
            Self::Outlook => "mail-provider-outlook",
            Self::Exchange => "mail-provider-exchange",
            Self::Icloud => "mail-provider-icloud",
            Self::Qq => "mail-provider-qq",
            Self::NetEase163 => "mail-provider-163",
            Self::NetEase126 => "mail-provider-126",
            Self::Fastmail => "mail-provider-fastmail",
            Self::Yahoo => "mail-provider-yahoo",
            Self::Jmap => "mail-provider-jmap",
            Self::Imap => "mail-provider-imap",
        }
    }
}

impl Settings {
    pub(crate) fn service_kind(&self) -> ServiceKind {
        if self.ews.is_some() {
            return ServiceKind::Exchange;
        }
        if let Some(reg) = &self.oauth {
            match &reg.service {
                oauth::Provider::Google => return ServiceKind::Google,
                oauth::Provider::MicrosoftGraph(_) => return ServiceKind::Microsoft365,
                oauth::Provider::Microsoft { .. } => return ServiceKind::Outlook,
                oauth::Provider::Custom { .. } => {}
            }
        }
        if let Some(jmap) = &self.jmap {
            let url = jmap.session_url.to_ascii_lowercase();
            if url.contains("fastmail.") {
                return ServiceKind::Fastmail;
            }
            return ServiceKind::Jmap;
        }
        ServiceKind::detect(&self.imap.host, &self.from)
    }

    /// Fill missing submission fields for a new NetEase password account. The
    /// same client code can be offered only for this exact pair of TLS endpoints and login.
    pub(crate) fn complete_netease_smtp(&mut self) -> bool {
        if self.oauth.is_some()
            || self.jmap.is_some()
            || self.ews.is_some()
            || self.imap.security != Security::Tls
            || self.imap.port != 993
            || self.smtp.security != Security::Tls
            || self.smtp.port != 465
        {
            return false;
        }
        let login = self.imap.user.trim();
        let Some((local, domain)) = login.split_once('@') else {
            return false;
        };
        let Some(domain) = ["163.com", "126.com"]
            .into_iter()
            .find(|d| domain.eq_ignore_ascii_case(d))
        else {
            return false;
        };
        let outgoing = format!("smtp.{domain}");
        let host = self.smtp.host.trim().trim_end_matches('.');
        if local.is_empty()
            || !self
                .imap
                .host
                .trim()
                .trim_end_matches('.')
                .eq_ignore_ascii_case(&format!("imap.{domain}"))
            || (!self.smtp.host.trim().is_empty() && !host.eq_ignore_ascii_case(&outgoing))
            || (!self.smtp.user.trim().is_empty() && self.smtp.user.trim() != login)
        {
            return false;
        }
        self.smtp.host = outgoing;
        self.smtp.user = login.to_owned();
        true
    }

    pub fn graph(&self) -> Option<&graph::Graph> {
        match &self.oauth.as_ref()?.service {
            oauth::Provider::MicrosoftGraph(g) => Some(g),
            _ => None,
        }
    }
    pub fn same_ews_destination(&self, other: &Self) -> bool {
        match (&self.ews, &other.ews) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.url == b.url
                    && a.user == b.user
                    && a.mailbox == b.mailbox
                    && self.from == other.from
            }
            _ => false,
        }
    }
    pub fn normalize(&mut self) -> Result<()> {
        self.network.validate()?;
        self.name = self.name.trim().to_string();
        self.from = self.from.trim().to_string();
        ensure!(
            !self.name.is_empty() && !self.name.chars().any(char::is_control),
            "Enter an account name"
        );
        ensure!(
            !self.from.chars().any(char::is_control),
            "Enter one email address for the sender"
        );
        let addresses = mailparse::addrparse(&self.from).context("Invalid sender address")?;
        ensure!(
            matches!(&addresses[..], [mailparse::MailAddr::Single(address)] if address.addr.contains('@')),
            "Enter one email address for the sender"
        );
        if let Some(e) = &mut self.ews {
            ensure!(
                self.oauth.is_none() && self.jmap.is_none(),
                "Choose one Exchange EWS, OAuth or JMAP service per account"
            );
            let endpoint = e.endpoint()?;
            e.url = url::Url::parse(e.url.trim())?.to_string();
            e.user.clone_from(&endpoint.user);
            self.imap = endpoint.clone();
            self.smtp = endpoint;
            self.sent_mode = Some("server".into());
            self.sent_folder = None;
        }
        if let Some(jmap) = &mut self.jmap {
            ensure!(
                self.oauth.is_none(),
                "For JMAP, enter a password or a JMAP access token instead of an IMAP OAuth registration"
            );
            let endpoint = jmap.endpoint()?;
            jmap.session_url = url::Url::parse(jmap.session_url.trim())?.to_string();
            jmap.user.clone_from(&endpoint.user);
            self.imap = endpoint.clone();
            self.smtp = endpoint;
            self.sent_mode = Some("server".into());
            self.sent_folder = None;
        }
        self.imap.normalize()?;
        ensure!(
            matches!(self.sent_mode.as_deref(), None | Some("server" | "append")),
            "Invalid sent-copy mode"
        );
        if let Some(folder) = &self.sent_folder {
            ensure!(
                !folder.trim().is_empty() && !folder.chars().any(char::is_control),
                "Invalid Sent folder name"
            );
        }
        if self.graph().is_some() {
            self.sent_mode = Some("server".into());
            self.sent_folder = None;
        }
        self.smtp.normalize()
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Profile {
    pub id: Uuid,
    pub revision: i64,
    pub enabled: bool,
    pub settings: Settings,
    #[serde(skip)]
    pub credential: Uuid,
}

impl Profile {
    pub fn storage_key(&self, incoming: bool) -> String {
        if let Some(e) = &self.settings.ews {
            return serde_json::to_string(&(
                "gds-profile",
                self.id,
                if incoming { "EWS Mail" } else { "EWS Send" },
                &e.url,
                &e.user,
                &self.settings.from,
                &e.mailbox,
            ))
            .expect("EWS profile identity");
        }
        if let Some(g) = self.settings.graph() {
            return serde_json::to_string(&(
                "gds-profile",
                self.id,
                if incoming { "Graph Mail" } else { "Graph Send" },
                &g.tenant,
                g.api(),
                &self.settings.imap.user,
                &g.mailbox,
            ))
            .expect("Graph account identity");
        }
        if let Some(j) = &self.settings.jmap {
            return serde_json::to_string(&(
                "gds-profile",
                self.id,
                if incoming {
                    "JMAP Mail"
                } else {
                    "JMAP Submission"
                },
                &j.session_url,
                &j.user,
                &j.account_id,
            ))
            .expect("account identity");
        }
        let (protocol, e) = if incoming {
            ("IMAP", &self.settings.imap)
        } else {
            ("SMTP", &self.settings.smtp)
        };
        serde_json::to_string(&("gds-profile", self.id, protocol, &e.host, e.port, &e.user))
            .expect("account storage identity is serializable")
    }
}

pub(crate) struct Profiles(Connection);

pub(crate) fn registry() -> Result<Profiles> {
    Profiles::open(&crate::shared::data::data_dir()?)
}

impl Profiles {
    pub fn open(dir: &Path) -> Result<Self> {
        let mut db = Connection::open(dir.join("accounts.sqlite3"))?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "foreign_keys", true)?;
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        ensure!(
            version <= 1,
            "This account profile database requires a newer GDS Mail"
        );
        if version == 0 {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let current: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
            ensure!(
                (0..=1).contains(&current),
                "This account profile database requires a newer GDS Mail"
            );
            if current == 0 {
                tx.execute_batch(include_str!("accounts/schema.sql"))?;
            }
            tx.commit()?;
        }
        Ok(Self(db))
    }

    pub fn list(&self) -> Result<Vec<Profile>> {
        let mut stmt = self.0.prepare(
            "SELECT id,revision,enabled,settings,credential FROM profiles ORDER BY rowid",
        )?;
        let mut rows = stmt.query([])?;
        let mut profiles = Vec::new();
        while let Some(row) = rows.next()? {
            profiles.push(Profile {
                id: Uuid::parse_str(&row.get::<_, String>(0)?)?,
                revision: row.get(1)?,
                enabled: row.get(2)?,
                settings: serde_json::from_str(&row.get::<_, String>(3)?)?,
                credential: Uuid::parse_str(&row.get::<_, String>(4)?)?,
            });
        }
        Ok(profiles)
    }

    pub fn get(&self, id: Uuid) -> Result<Profile> {
        self.list()?
            .into_iter()
            .find(|profile| profile.id == id)
            .context("Account was not found")
    }

    /// Resolve the current connection settings of a previously opened, enabled profile.
    pub(crate) fn connection(&self, opened: &Profile) -> Result<Profile> {
        let current = self.get(opened.id)?;
        ensure!(
            current.enabled && current.revision == opened.revision,
            "Account settings changed. Reopen this account before connecting"
        );
        Ok(current)
    }

    pub fn active(&self) -> Result<Option<Uuid>> {
        let id: Option<String> = self
            .0
            .query_row("SELECT profile FROM selected WHERE slot=1", [], |r| {
                r.get(0)
            })
            .optional()?;
        id.map(|id| Uuid::parse_str(&id))
            .transpose()
            .map_err(Into::into)
    }

    pub fn select(&self, id: Uuid) -> Result<()> {
        ensure!(self.0.execute("INSERT INTO selected(slot,profile) SELECT 1,id FROM profiles WHERE id=?1 AND enabled=1
            ON CONFLICT(slot) DO UPDATE SET profile=excluded.profile", [id.to_string()])? == 1,
            "This account is missing or disabled");
        Ok(())
    }

    /// Optimistic updates ensure a stale preferences window cannot overwrite a password
    /// replacement made by another window or process.
    pub fn save(&mut self, profile: &Profile) -> Result<()> {
        ensure!(
            !profile.enabled || !profile.credential.is_nil(),
            "Sign in to this account before enabling it"
        );
        let mut settings = profile.settings.clone();
        settings.normalize()?;
        let encoded = serde_json::to_string(&settings)?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("INSERT OR IGNORE INTO retired_credentials(id,profile) SELECT credential,id FROM profiles
            WHERE id=?1 AND credential<>?2 AND credential<>?3", params![profile.id.to_string(),profile.credential.to_string(),Uuid::nil().to_string()])?;
        let args = params![
            profile.id.to_string(),
            profile.enabled,
            encoded,
            profile.credential.to_string(),
            profile.revision
        ];
        let count = tx.execute("INSERT INTO profiles(id,revision,enabled,settings,credential)
            SELECT ?1,1,?2,?3,?4 WHERE ?5=0 OR EXISTS(SELECT 1 FROM profiles WHERE id=?1 AND revision=?5)
            ON CONFLICT(id) DO UPDATE SET revision=profiles.revision+1,enabled=excluded.enabled,
            settings=excluded.settings,credential=excluded.credential WHERE profiles.revision=?5", args)?;
        ensure!(
            count == 1,
            "The account was edited elsewhere. Reload before saving"
        );
        tx.execute(
            "DELETE FROM retired_credentials WHERE id=?1",
            [profile.credential.to_string()],
        )?;
        let normalized = Profile {
            settings,
            ..profile.clone()
        };
        tx.execute(
            "INSERT OR IGNORE INTO account_storage VALUES (?1,?2,?3)",
            params![
                profile.id.to_string(),
                normalized.storage_key(true),
                normalized.storage_key(false)
            ],
        )?;
        if !profile.enabled {
            tx.execute(
                "DELETE FROM selected WHERE profile=?1",
                [profile.id.to_string()],
            )?;
        } else {
            tx.execute(
                "INSERT OR IGNORE INTO selected(slot,profile) VALUES (1,?1)",
                [profile.id.to_string()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remove(&mut self, id: Uuid, revision: i64) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("INSERT OR IGNORE INTO retired_credentials(id,profile) SELECT credential,id FROM profiles WHERE id=?1 AND credential<>?2", params![id.to_string(),Uuid::nil().to_string()])?;
        ensure!(
            tx.execute(
                "DELETE FROM profiles WHERE id=? AND revision=?",
                params![id.to_string(), revision]
            )? == 1,
            "The account changed before removal"
        );
        tx.commit()?;
        Ok(())
    }

    /// A crash before committing new settings leaves this reference available for cleanup.
    pub fn stage_credential(&self, profile: &Profile) -> Result<()> {
        self.0.execute(
            "INSERT INTO retired_credentials(id,profile) VALUES (?,?)",
            params![profile.credential.to_string(), profile.id.to_string()],
        )?;
        Ok(())
    }

    pub fn forget_storage(&self, profile: Uuid) -> Result<()> {
        self.0.execute(
            "DELETE FROM account_storage WHERE profile=?1",
            [profile.to_string()],
        )?;
        Ok(())
    }

    pub fn retired(&self) -> Result<Vec<(String, String)>> {
        Ok(self
            .0
            .prepare("SELECT profile,id FROM retired_credentials")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn clear_retired(&self, credential: &str) -> Result<()> {
        self.0
            .execute("DELETE FROM retired_credentials WHERE id=?1", [credential])?;
        Ok(())
    }

    pub fn storage(&self, profile: Uuid) -> Result<Vec<(String, String)>> {
        Ok(self
            .0
            .prepare("SELECT incoming,sender FROM account_storage WHERE profile=?1")?
            .query_map([profile.to_string()], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }
}

impl Profiles {
    pub(crate) fn inspect(dir: &Path) -> Result<Vec<Profile>> {
        let path = dir.join("accounts.sqlite3");
        if !path.try_exists()? {
            return Ok(Vec::new());
        }
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(Duration::from_secs(5))?;
        ensure!(
            db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? == 1,
            "Unsupported account database"
        );
        Self(db).list()
    }

    /// A restored profile is disabled until the user supplies both passwords and enables it.
    /// Recheck the ID and display name inside the transaction without touching keyring or selection.
    pub(crate) fn import_disabled(&mut self, profile: &Profile) -> Result<bool> {
        let mut settings = profile.settings.clone();
        settings.normalize()?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut q = tx.prepare("SELECT id,settings FROM profiles")?;
            let mut rows = q.query([])?;
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                let stored: Settings = serde_json::from_str(&row.get::<_, String>(1)?)?;
                if id == profile.id.to_string() || stored.name == settings.name {
                    ensure!(
                        stored == settings,
                        "Existing account ID or display name has different settings"
                    );
                    return Ok(false);
                }
            }
        }
        tx.execute(
            "INSERT INTO profiles(id,revision,enabled,settings,credential) VALUES(?,1,0,?,?)",
            params![
                profile.id.to_string(),
                serde_json::to_string(&settings)?,
                Uuid::nil().to_string()
            ],
        )?;
        let normalized = Profile {
            settings,
            ..profile.clone()
        };
        tx.execute(
            "INSERT INTO account_storage(profile,incoming,sender) VALUES(?,?,?)",
            params![
                profile.id.to_string(),
                normalized.storage_key(true),
                normalized.storage_key(false)
            ],
        )?;
        tx.commit()?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
