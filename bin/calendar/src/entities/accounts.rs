//! Persisted multi-account and `webcal://`/`webcals://` subscription registry (`accounts.toml`).
//!
//! No passwords, tokens, or client secrets are ever stored in this registry; credentials live
//! exclusively in the system keyring via [`super::keyring::CredentialStore`].

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use super::model::CalendarId;
use super::providers::{GOOGLE_API_BASE, GRAPH_API_BASE};

const fn default_refresh_interval_min() -> u32 {
    15
}

const fn default_enabled() -> bool {
    true
}

/// Errors produced when loading, validating, or saving the accounts registry.
#[derive(Debug, thiserror::Error)]
pub enum AccountsError {
    #[error("accounts I/O error at {path}: {detail}")]
    Io { path: PathBuf, detail: String },
    #[error("accounts parse error at {path}: {detail}")]
    Parse { path: PathBuf, detail: String },
    #[error("invalid account configuration: {0}")]
    Invalid(String),
}

/// Backend protocol for a configured remote account or subscription feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountKind {
    CalDav,
    Google,
    Microsoft,
    Webcal,
}

/// Non-secret metadata for one remote account or read-only calendar feed subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRecord {
    pub id: String,
    pub display_name: String,
    pub kind: AccountKind,
    pub server_url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default = "default_refresh_interval_min")]
    pub refresh_interval_min: u32,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub calendar_slug: Option<String>,
    #[serde(default)]
    pub custom_client_id: Option<String>,
}

impl AccountRecord {
    /// Builds a new CalDAV account record after validating the server URL scheme.
    ///
    /// # Errors
    ///
    /// Returns [`AccountsError::Invalid`] if `server_url` is not a valid `http`/`https` URL.
    pub fn new_caldav(
        display_name: impl Into<String>,
        server_url: impl Into<String>,
        username: impl Into<String>,
        refresh_interval_min: u32,
    ) -> Result<Self, AccountsError> {
        let server_url = server_url.into().trim().to_owned();
        let parsed = Url::parse(&server_url)
            .map_err(|err| AccountsError::Invalid(format!("invalid CalDAV URL: {err}")))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(AccountsError::Invalid(format!(
                "CalDAV URL must use http or https scheme, got {:?}",
                parsed.scheme()
            )));
        }
        let host = parsed
            .host_str()
            .filter(|h| !h.is_empty())
            .ok_or_else(|| AccountsError::Invalid("CalDAV URL is missing host".to_owned()))?;
        let raw_name = display_name.into();
        let name = if raw_name.trim().is_empty() {
            host.to_owned()
        } else {
            raw_name.trim().to_owned()
        };
        let slug = CalendarId::slugify(&name);
        let id = format!("caldav-{}-{}", slug.as_str(), short_uuid());
        Ok(Self {
            id,
            display_name: name,
            kind: AccountKind::CalDav,
            server_url,
            username: username.into().trim().to_owned(),
            refresh_interval_min: if refresh_interval_min == 0 {
                default_refresh_interval_min()
            } else {
                refresh_interval_min
            },
            enabled: true,
            read_only: false,
            calendar_slug: None,
            custom_client_id: None,
        })
    }

    /// Builds a new read-only `webcal://` / `webcals://` / `http(s)://` subscription record.
    ///
    /// # Errors
    ///
    /// Returns [`AccountsError::Invalid`] if `feed_url` is not a valid feed URL.
    pub fn new_webcal(
        display_name: impl Into<String>,
        feed_url: impl Into<String>,
        refresh_interval_min: u32,
    ) -> Result<Self, AccountsError> {
        let feed_url = feed_url.into().trim().to_owned();
        let parsed = Url::parse(&feed_url)
            .map_err(|err| AccountsError::Invalid(format!("invalid webcal URL: {err}")))?;
        if !matches!(parsed.scheme(), "http" | "https" | "webcal" | "webcals") {
            return Err(AccountsError::Invalid(format!(
                "webcal URL must use http, https, webcal, or webcals scheme, got {:?}",
                parsed.scheme()
            )));
        }
        let host = parsed
            .host_str()
            .filter(|h| !h.is_empty())
            .ok_or_else(|| AccountsError::Invalid("webcal URL is missing host".to_owned()))?;
        let raw_name = display_name.into();
        let name = if raw_name.trim().is_empty() {
            host.to_owned()
        } else {
            raw_name.trim().to_owned()
        };
        let slug = CalendarId::slugify(&name);
        let id = format!("webcal-{}-{}", slug.as_str(), short_uuid());
        Ok(Self {
            id,
            display_name: name,
            kind: AccountKind::Webcal,
            server_url: feed_url,
            username: String::new(),
            refresh_interval_min: if refresh_interval_min == 0 {
                default_refresh_interval_min()
            } else {
                refresh_interval_min
            },
            enabled: true,
            read_only: true,
            calendar_slug: Some(slug.as_str().to_owned()),
            custom_client_id: None,
        })
    }

    /// Builds a new Google Calendar API v3 OAuth2 account record.
    ///
    /// # Errors
    ///
    /// Returns [`AccountsError::Invalid`] if `custom_client_id` is empty.
    pub fn new_google(
        display_name: impl Into<String>,
        username: impl Into<String>,
        custom_client_id: impl Into<String>,
        refresh_interval_min: u32,
    ) -> Result<Self, AccountsError> {
        Self::new_oauth(
            AccountKind::Google,
            "google",
            "Google Calendar",
            GOOGLE_API_BASE,
            display_name,
            username,
            custom_client_id,
            refresh_interval_min,
        )
    }

    /// Builds a new Microsoft 365 Graph OAuth2 account record.
    ///
    /// # Errors
    ///
    /// Returns [`AccountsError::Invalid`] if `custom_client_id` is empty.
    pub fn new_microsoft(
        display_name: impl Into<String>,
        username: impl Into<String>,
        custom_client_id: impl Into<String>,
        refresh_interval_min: u32,
    ) -> Result<Self, AccountsError> {
        Self::new_oauth(
            AccountKind::Microsoft,
            "microsoft",
            "Microsoft 365",
            GRAPH_API_BASE,
            display_name,
            username,
            custom_client_id,
            refresh_interval_min,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_oauth(
        kind: AccountKind,
        prefix: &str,
        default_name: &str,
        server_url: &str,
        display_name: impl Into<String>,
        username: impl Into<String>,
        custom_client_id: impl Into<String>,
        refresh_interval_min: u32,
    ) -> Result<Self, AccountsError> {
        let client_id = custom_client_id.into().trim().to_owned();
        if client_id.is_empty() {
            return Err(AccountsError::Invalid(format!(
                "{default_name} OAuth client ID must not be empty"
            )));
        }
        let raw_name = display_name.into();
        let name = if raw_name.trim().is_empty() {
            default_name.to_owned()
        } else {
            raw_name.trim().to_owned()
        };
        let slug = CalendarId::slugify(&name);
        let id = format!("{prefix}-{}-{}", slug.as_str(), short_uuid());
        Ok(Self {
            id,
            display_name: name,
            kind,
            server_url: server_url.to_owned(),
            username: username.into().trim().to_owned(),
            refresh_interval_min: if refresh_interval_min == 0 {
                default_refresh_interval_min()
            } else {
                refresh_interval_min
            },
            enabled: true,
            read_only: false,
            calendar_slug: None,
            custom_client_id: Some(client_id),
        })
    }
}

/// Persisted list of configured remote accounts and calendar subscriptions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountsRegistry {
    pub accounts: Vec<AccountRecord>,
}

impl AccountsRegistry {
    /// Returns the XDG configuration path (`$XDG_CONFIG_HOME/gds/app/calendar/accounts.toml`).
    #[must_use]
    pub fn default_accounts_path() -> Option<PathBuf> {
        ProjectDirs::from("io.github", "GanDesktop", "gds")
            .map(|dirs| dirs.config_dir().join("app/calendar/accounts.toml"))
    }

    /// Returns the per-account CalDAV sync state file path inside `vdir_root`.
    #[must_use]
    pub fn account_sync_state_path(vdir_root: &Path, account_id: &str) -> PathBuf {
        let mut safe: String = account_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        if safe.is_empty() {
            safe = "account".to_owned();
        }
        vdir_root.join(format!(".sync-state-{safe}.json"))
    }

    /// Loads `accounts.toml` from `path`; a missing file yields an empty registry.
    ///
    /// # Errors
    ///
    /// Returns [`AccountsError::Io`] on read failure or [`AccountsError::Parse`] on invalid TOML.
    pub fn load(path: &Path) -> Result<Self, AccountsError> {
        let raw = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(err) => {
                return Err(AccountsError::Io {
                    path: path.to_path_buf(),
                    detail: err.to_string(),
                });
            }
        };
        toml::from_str(&raw).map_err(|err| AccountsError::Parse {
            path: path.to_path_buf(),
            detail: err.to_string(),
        })
    }

    /// Atomically writes the registry TOML to `path` with `0o600` permissions on Unix.
    ///
    /// # Errors
    ///
    /// Returns [`AccountsError::Io`] or [`AccountsError::Parse`] if serialization or persistence fails.
    pub fn save(&self, path: &Path) -> Result<(), AccountsError> {
        let serialized = toml::to_string_pretty(self).map_err(|err| AccountsError::Parse {
            path: path.to_path_buf(),
            detail: err.to_string(),
        })?;
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| AccountsError::Io {
                path: parent.to_path_buf(),
                detail: err.to_string(),
            })?;
        }
        let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|err| AccountsError::Io {
            path: parent.to_path_buf(),
            detail: err.to_string(),
        })?;
        tmp.write_all(serialized.as_bytes())
            .map_err(|err| AccountsError::Io {
                path: path.to_path_buf(),
                detail: err.to_string(),
            })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let perms = fs::Permissions::from_mode(0o600);
            tmp.as_file()
                .set_permissions(perms)
                .map_err(|err| AccountsError::Io {
                    path: path.to_path_buf(),
                    detail: err.to_string(),
                })?;
        }
        tmp.as_file().sync_all().map_err(|err| AccountsError::Io {
            path: path.to_path_buf(),
            detail: err.to_string(),
        })?;
        tmp.persist(path).map_err(|err| AccountsError::Io {
            path: path.to_path_buf(),
            detail: err.error.to_string(),
        })?;
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    }

    /// Inserts or replaces an account matched by `record.id`.
    pub fn upsert(&mut self, record: AccountRecord) {
        if let Some(existing) = self.accounts.iter_mut().find(|a| a.id == record.id) {
            *existing = record;
        } else {
            self.accounts.push(record);
        }
    }

    /// Removes and returns the account with `id`, if present.
    pub fn remove(&mut self, id: &str) -> Option<AccountRecord> {
        let pos = self.accounts.iter().position(|a| a.id == id)?;
        Some(self.accounts.remove(pos))
    }

    #[must_use]
    pub fn find(&self, id: &str) -> Option<&AccountRecord> {
        self.accounts.iter().find(|a| a.id == id)
    }

    #[must_use]
    pub fn find_by_url(&self, kind: AccountKind, url: &str) -> Option<&AccountRecord> {
        let target = url.trim().trim_end_matches('/');
        self.accounts
            .iter()
            .find(|a| a.kind == kind && a.server_url.trim().trim_end_matches('/') == target)
    }
}

fn short_uuid() -> String {
    Uuid::new_v4().simple().to_string()[..8].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_toml_roundtrip_contains_no_secret_fields() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("app/calendar/accounts.toml");
        assert!(AccountsRegistry::load(&path).unwrap().accounts.is_empty());

        let caldav = AccountRecord::new_caldav(
            "Nextcloud Work",
            "https://cloud.example.org/dav",
            "atlas",
            30,
        )
        .unwrap();
        let webcal = AccountRecord::new_webcal(
            "Public Holidays",
            "webcals://example.org/holidays.ics",
            1440,
        )
        .unwrap();
        assert!(webcal.read_only);
        assert!(webcal.calendar_slug.is_some());

        let google = AccountRecord {
            id: "google-personal-12345678".to_owned(),
            display_name: "Personal Google".to_owned(),
            kind: AccountKind::Google,
            server_url: "https://apidata.googleusercontent.com/caldav/v2/".to_owned(),
            username: "atlas@gmail.com".to_owned(),
            refresh_interval_min: 15,
            enabled: true,
            read_only: false,
            calendar_slug: None,
            custom_client_id: Some("client-id.apps.googleusercontent.com".to_owned()),
        };
        let microsoft = AccountRecord {
            id: "ms-work-87654321".to_owned(),
            display_name: "Work Outlook".to_owned(),
            kind: AccountKind::Microsoft,
            server_url: "https://graph.microsoft.com/v1.0/".to_owned(),
            username: "atlas@corp.example".to_owned(),
            refresh_interval_min: 15,
            enabled: true,
            read_only: false,
            calendar_slug: None,
            custom_client_id: None,
        };

        let mut registry = AccountsRegistry::default();
        registry.upsert(caldav.clone());
        registry.upsert(webcal.clone());
        registry.upsert(google);
        registry.upsert(microsoft);
        registry.save(&path).unwrap();

        let raw_toml = fs::read_to_string(&path).unwrap();
        let lower = raw_toml.to_ascii_lowercase();
        assert!(!lower.contains("password"));
        assert!(!lower.contains("access_token"));
        assert!(!lower.contains("refresh_token"));
        assert!(!lower.contains("client_secret"));

        let loaded = AccountsRegistry::load(&path).unwrap();
        assert_eq!(loaded, registry);
        assert_eq!(
            loaded.find_by_url(AccountKind::CalDav, "https://cloud.example.org/dav/"),
            Some(&caldav)
        );
        assert_eq!(loaded.find(&webcal.id), Some(&webcal));

        let mut updated = caldav.clone();
        updated.refresh_interval_min = 60;
        let mut reg2 = loaded;
        reg2.upsert(updated);
        assert_eq!(reg2.accounts.len(), 4);
        assert_eq!(reg2.find(&caldav.id).unwrap().refresh_interval_min, 60);
        assert!(reg2.remove(&webcal.id).is_some());
        assert_eq!(reg2.accounts.len(), 3);
    }

    #[test]
    fn validates_url_schemes_and_sanitizes_sync_state_path() {
        assert!(AccountRecord::new_caldav("Bad", "ftp://example.org", "u", 15).is_err());
        assert!(AccountRecord::new_caldav("Bad", "webcal://example.org/a.ics", "u", 15).is_err());
        assert!(AccountRecord::new_webcal("Bad", "ftp://example.org/a.ics", 60).is_err());
        assert!(AccountRecord::new_webcal("Good", "webcal://example.org/a.ics", 60).is_ok());
        assert!(AccountRecord::new_webcal("GoodS", "webcals://example.org/a.ics", 60).is_ok());

        let path = AccountsRegistry::account_sync_state_path(
            Path::new("/tmp/vdir"),
            "../weird:id/with spaces@1",
        );
        assert_eq!(
            path,
            PathBuf::from("/tmp/vdir/.sync-state-___weird_id_with_spaces_1.json")
        );
    }
}
