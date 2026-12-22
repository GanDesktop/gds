//! Persistent credential storage for GDS Calendar backed by FreeDesktop Secret Service
//! (`org.freedesktop.secrets`, and `org.freedesktop.portal.Secret` when sandboxed) via `oo7`.
//!
//! Secrets are never serialized into `accounts.toml` or `vdir` directories, and custom `Debug`
//! implementations redact all sensitive fields.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

pub const APPLICATION_ID: &str = "io.github.GanDesktop.GdsCalendar";
pub const SCHEMA_NAME: &str = "io.github.GanDesktop.GdsCalendar.Credentials";

const ATTR_SCHEMA: &str = "xdg:schema";
const ATTR_APPLICATION: &str = "application";
const ATTR_ACCOUNT_ID: &str = "account_id";

const PAYLOAD_V1_PREFIX: &str = "gds-calendar-cred:v1\n";

fn default_token_type() -> String {
    "Bearer".to_owned()
}

/// OAuth2 bearer/refresh grant persisted in the system keyring.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthGrant {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_at_unix: Option<i64>,
    #[serde(default = "default_token_type")]
    pub token_type: String,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub client_secret: Option<String>,
}

impl fmt::Debug for OAuthGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthGrant")
            .field("access_token", &"<redacted>")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "<redacted>"),
            )
            .field("expires_at_unix", &self.expires_at_unix)
            .field("token_type", &self.token_type)
            .field("scope", &self.scope)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

/// Secret payload stored per account in the desktop keyring.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AccountSecret {
    Password { password: String },
    OAuth(OAuthGrant),
}

impl fmt::Debug for AccountSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password { .. } => f
                .debug_struct("AccountSecret::Password")
                .field("password", &"<redacted>")
                .finish(),
            Self::OAuth(grant) => f.debug_tuple("AccountSecret::OAuth").field(grant).finish(),
        }
    }
}

/// Errors produced when communicating with the desktop Secret Service.
///
/// Error messages never include secret values.
#[derive(Debug, thiserror::Error)]
pub enum KeyringError {
    /// No Secret Service daemon (`org.freedesktop.secrets`) or Secret portal is reachable.
    #[error("system keyring service (org.freedesktop.secrets) is unavailable")]
    Unavailable,
    /// The user dismissed a keyring unlock or creation prompt.
    #[error("system keyring prompt was dismissed")]
    Dismissed,
    /// Another backend or validation failure occurred.
    #[error("system keyring error: {0}")]
    Backend(String),
}

/// Builds the fixed Secret Service lookup attributes identifying `account_id`.
#[must_use]
pub fn lookup_attributes(account_id: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        (ATTR_SCHEMA.to_owned(), SCHEMA_NAME.to_owned()),
        (ATTR_APPLICATION.to_owned(), APPLICATION_ID.to_owned()),
        (ATTR_ACCOUNT_ID.to_owned(), account_id.trim().to_owned()),
    ])
}

/// Formats a human-readable Secret Service item label without embedding any secret.
#[must_use]
pub fn item_label(display_name: &str, account_id: &str) -> String {
    let trimmed = display_name.trim();
    if trimmed.is_empty() {
        format!("GDS Calendar: {}", account_id.trim())
    } else {
        format!("GDS Calendar: {trimmed}")
    }
}

/// Encodes an [`AccountSecret`] with the versioned v1 payload header.
///
/// # Errors
///
/// Returns [`KeyringError::Backend`] if JSON serialization fails.
pub fn encode_secret(secret: &AccountSecret) -> Result<String, KeyringError> {
    let json =
        serde_json::to_string(secret).map_err(|err| KeyringError::Backend(err.to_string()))?;
    Ok(format!("{PAYLOAD_V1_PREFIX}{json}"))
}

/// Decodes a versioned v1 secret payload, returning `None` on malformed or foreign payloads.
#[must_use]
pub fn decode_secret(bytes: &[u8]) -> Option<AccountSecret> {
    let text = std::str::from_utf8(bytes).ok()?;
    let json = text.strip_prefix(PAYLOAD_V1_PREFIX)?;
    serde_json::from_str(json).ok()
}

/// Abstraction over the desktop Secret Service or an in-memory map for deterministic tests.
#[derive(Clone)]
pub enum CredentialStore {
    System,
    Memory(Arc<Mutex<BTreeMap<String, AccountSecret>>>),
}

impl CredentialStore {
    #[must_use]
    pub fn system() -> Self {
        Self::System
    }

    #[must_use]
    pub fn in_memory() -> Self {
        Self::Memory(Arc::new(Mutex::new(BTreeMap::new())))
    }

    /// Checks whether the backing credential store is reachable without triggering a prompt.
    pub async fn is_available(&self) -> bool {
        match self {
            Self::System => platform::is_available().await,
            Self::Memory(_) => true,
        }
    }

    /// Stores or replaces the secret associated with `account_id`.
    ///
    /// # Errors
    ///
    /// Returns [`KeyringError::Unavailable`] when no keyring service is reachable,
    /// [`KeyringError::Dismissed`] when the user cancels a prompt, or
    /// [`KeyringError::Backend`] on validation or backend failures.
    pub async fn store(
        &self,
        account_id: &str,
        label: &str,
        secret: &AccountSecret,
    ) -> Result<(), KeyringError> {
        let id = account_id.trim();
        if id.is_empty() {
            return Err(KeyringError::Backend(
                "account id must not be empty".to_owned(),
            ));
        }
        match self {
            Self::System => {
                let encoded = encode_secret(secret)?;
                let attrs = lookup_attributes(id);
                let resolved_label = if label.trim().is_empty() {
                    item_label("", id)
                } else {
                    label.to_owned()
                };
                platform::store_attrs(&resolved_label, &attrs, &encoded).await
            }
            Self::Memory(map) => {
                let mut guard = map
                    .lock()
                    .map_err(|_| KeyringError::Backend("memory store lock poisoned".to_owned()))?;
                guard.insert(id.to_owned(), secret.clone());
                Ok(())
            }
        }
    }

    /// Loads the stored secret for `account_id`, returning `Ok(None)` when absent.
    ///
    /// # Errors
    ///
    /// Returns [`KeyringError::Dismissed`] when the user cancels an unlock prompt, or
    /// [`KeyringError::Backend`] on other backend failures.
    pub async fn load(&self, account_id: &str) -> Result<Option<AccountSecret>, KeyringError> {
        let id = account_id.trim();
        if id.is_empty() {
            return Ok(None);
        }
        match self {
            Self::System => {
                let attrs = lookup_attributes(id);
                platform::lookup_attrs(&attrs).await
            }
            Self::Memory(map) => {
                let guard = map
                    .lock()
                    .map_err(|_| KeyringError::Backend("memory store lock poisoned".to_owned()))?;
                Ok(guard.get(id).cloned())
            }
        }
    }

    /// Deletes any stored secret matching `account_id`, returning whether an item existed.
    ///
    /// # Errors
    ///
    /// Returns [`KeyringError::Dismissed`] when the user cancels an unlock prompt, or
    /// [`KeyringError::Backend`] on other backend failures.
    pub async fn delete(&self, account_id: &str) -> Result<bool, KeyringError> {
        let id = account_id.trim();
        if id.is_empty() {
            return Ok(false);
        }
        match self {
            Self::System => {
                let attrs = lookup_attributes(id);
                platform::delete_attrs(&attrs).await
            }
            Self::Memory(map) => {
                let mut guard = map
                    .lock()
                    .map_err(|_| KeyringError::Backend("memory store lock poisoned".to_owned()))?;
                Ok(guard.remove(id).is_some())
            }
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod platform {
    use std::collections::BTreeMap;

    use oo7::{Keyring, Secret, dbus};
    use zbus::names::BusName;

    use super::{KeyringError, decode_secret};

    const SECRET_SERVICE_BUS_NAME: &str = "org.freedesktop.secrets";
    const PORTAL_BUS_NAME: &str = "org.freedesktop.portal.Desktop";

    async fn bus_name_available(name: &'static str) -> bool {
        let Ok(connection) = zbus::Connection::session().await else {
            return false;
        };
        let Ok(dbus_proxy) = zbus::fdo::DBusProxy::new(&connection).await else {
            return false;
        };
        let Ok(bus_name) = BusName::try_from(name) else {
            return false;
        };
        if dbus_proxy.name_has_owner(bus_name).await.unwrap_or(false) {
            return true;
        }
        dbus_proxy
            .list_activatable_names()
            .await
            .is_ok_and(|names| names.iter().any(|entry| entry.as_str() == name))
    }

    fn is_unavailable_zbus(error: &zbus::Error) -> bool {
        match error {
            zbus::Error::InputOutput(_) | zbus::Error::Address(_) => true,
            zbus::Error::FDO(fdo) => matches!(
                fdo.as_ref(),
                zbus::fdo::Error::ServiceUnknown(_)
                    | zbus::fdo::Error::NameHasNoOwner(_)
                    | zbus::fdo::Error::SpawnChildExited(_)
                    | zbus::fdo::Error::SpawnFailed(_)
                    | zbus::fdo::Error::SpawnExecFailed(_)
            ),
            _ => false,
        }
    }

    fn map_keyring_error(error: oo7::Error) -> KeyringError {
        match error {
            oo7::Error::DBus(dbus::Error::Dismissed) => KeyringError::Dismissed,
            oo7::Error::DBus(dbus::Error::ZBus(err)) if is_unavailable_zbus(&err) => {
                KeyringError::Unavailable
            }
            oo7::Error::DBus(dbus::Error::Service(dbus::ServiceError::ZBus(err)))
                if is_unavailable_zbus(&err) =>
            {
                KeyringError::Unavailable
            }
            oo7::Error::File(oo7::file::Error::Portal(oo7::ashpd::Error::PortalNotFound(_))) => {
                KeyringError::Unavailable
            }
            oo7::Error::File(oo7::file::Error::Portal(oo7::ashpd::Error::Response(
                oo7::ashpd::desktop::ResponseError::Cancelled,
            ))) => KeyringError::Dismissed,
            other => KeyringError::Backend(other.to_string()),
        }
    }

    pub(super) async fn is_available() -> bool {
        if oo7::ashpd::is_sandboxed() && bus_name_available(PORTAL_BUS_NAME).await {
            return true;
        }
        bus_name_available(SECRET_SERVICE_BUS_NAME).await
    }

    async fn open_keyring(require_available: bool) -> Result<Option<Keyring>, KeyringError> {
        if !is_available().await {
            return if require_available {
                Err(KeyringError::Unavailable)
            } else {
                Ok(None)
            };
        }
        match Keyring::new().await {
            Ok(keyring) => Ok(Some(keyring)),
            Err(err) => match map_keyring_error(err) {
                KeyringError::Unavailable if !require_available => Ok(None),
                other => Err(other),
            },
        }
    }

    async fn ensure_unlocked(keyring: &Keyring) -> Result<(), KeyringError> {
        if keyring.is_locked().await.map_err(map_keyring_error)? {
            keyring.unlock().await.map_err(map_keyring_error)?;
            if keyring.is_locked().await.map_err(map_keyring_error)? {
                return Err(KeyringError::Dismissed);
            }
        }
        Ok(())
    }

    pub(super) async fn lookup_attrs(
        attrs: &BTreeMap<String, String>,
    ) -> Result<Option<super::AccountSecret>, KeyringError> {
        let Some(keyring) = open_keyring(false).await? else {
            return Ok(None);
        };
        ensure_unlocked(&keyring).await?;
        let items = keyring
            .search_items(attrs)
            .await
            .map_err(map_keyring_error)?;
        for item in items {
            if item.is_locked().await.map_err(map_keyring_error)? {
                item.unlock().await.map_err(map_keyring_error)?;
                if item.is_locked().await.map_err(map_keyring_error)? {
                    return Err(KeyringError::Dismissed);
                }
            }
            let secret = item.secret().await.map_err(map_keyring_error)?;
            if let Some(decoded) = decode_secret(secret.as_bytes()) {
                return Ok(Some(decoded));
            }
        }
        Ok(None)
    }

    pub(super) async fn store_attrs(
        label: &str,
        attrs: &BTreeMap<String, String>,
        encoded: &str,
    ) -> Result<(), KeyringError> {
        let Some(keyring) = open_keyring(true).await? else {
            return Err(KeyringError::Unavailable);
        };
        ensure_unlocked(&keyring).await?;
        keyring
            .create_item(label, attrs, Secret::text(encoded), true)
            .await
            .map_err(map_keyring_error)
    }

    pub(super) async fn delete_attrs(
        attrs: &BTreeMap<String, String>,
    ) -> Result<bool, KeyringError> {
        let Some(keyring) = open_keyring(false).await? else {
            return Ok(false);
        };
        ensure_unlocked(&keyring).await?;
        let items = keyring
            .search_items(attrs)
            .await
            .map_err(map_keyring_error)?;
        if items.is_empty() {
            return Ok(false);
        }
        for item in items {
            item.delete().await.map_err(map_keyring_error)?;
        }
        Ok(true)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
mod platform {
    use std::collections::BTreeMap;

    use super::{AccountSecret, KeyringError};

    pub(super) async fn is_available() -> bool {
        false
    }

    pub(super) async fn lookup_attrs(
        _attrs: &BTreeMap<String, String>,
    ) -> Result<Option<AccountSecret>, KeyringError> {
        Ok(None)
    }

    pub(super) async fn store_attrs(
        _label: &str,
        _attrs: &BTreeMap<String, String>,
        _encoded: &str,
    ) -> Result<(), KeyringError> {
        Err(KeyringError::Unavailable)
    }

    pub(super) async fn delete_attrs(
        _attrs: &BTreeMap<String, String>,
    ) -> Result<bool, KeyringError> {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_and_oauth_payloads_roundtrip_and_reject_malformed() {
        let pw = AccountSecret::Password {
            password: "super-secret-password!".to_owned(),
        };
        let encoded_pw = encode_secret(&pw).unwrap();
        assert!(encoded_pw.starts_with(PAYLOAD_V1_PREFIX));
        assert_eq!(decode_secret(encoded_pw.as_bytes()), Some(pw));

        let grant = AccountSecret::OAuth(OAuthGrant {
            access_token: "ya29.secret-access-token".to_owned(),
            refresh_token: Some("1//secret-refresh-token".to_owned()),
            expires_at_unix: Some(1_800_000_000),
            token_type: "Bearer".to_owned(),
            scope: Some("https://www.googleapis.com/auth/calendar".to_owned()),
            client_secret: Some("GOCSPX-top-secret".to_owned()),
        });
        let encoded_oauth = encode_secret(&grant).unwrap();
        assert_eq!(decode_secret(encoded_oauth.as_bytes()), Some(grant));

        assert_eq!(decode_secret(b"not-a-valid-prefix\n{}"), None);
        assert_eq!(decode_secret(b"gds-calendar-cred:v1\n{bad json"), None);
        assert_eq!(decode_secret(&[0xff, 0xfe]), None);
    }

    #[test]
    fn debug_formatting_redacts_all_secret_values() {
        let pw = AccountSecret::Password {
            password: "hunter2-password".to_owned(),
        };
        let pw_dbg = format!("{pw:?}");
        assert!(pw_dbg.contains("<redacted>"));
        assert!(!pw_dbg.contains("hunter2-password"));

        let oauth = AccountSecret::OAuth(OAuthGrant {
            access_token: "secret-access-xyz".to_owned(),
            refresh_token: Some("secret-refresh-abc".to_owned()),
            expires_at_unix: Some(42),
            token_type: "Bearer".to_owned(),
            scope: Some("calendar".to_owned()),
            client_secret: Some("secret-client-999".to_owned()),
        });
        let oauth_dbg = format!("{oauth:?}");
        assert!(oauth_dbg.contains("<redacted>"));
        assert!(!oauth_dbg.contains("secret-access-xyz"));
        assert!(!oauth_dbg.contains("secret-refresh-abc"));
        assert!(!oauth_dbg.contains("secret-client-999"));

        let attrs = lookup_attributes(" caldav-work-1234 ");
        assert_eq!(
            attrs.get(ATTR_SCHEMA).map(String::as_str),
            Some(SCHEMA_NAME)
        );
        assert_eq!(
            attrs.get(ATTR_APPLICATION).map(String::as_str),
            Some(APPLICATION_ID)
        );
        assert_eq!(
            attrs.get(ATTR_ACCOUNT_ID).map(String::as_str),
            Some("caldav-work-1234")
        );
        assert_eq!(
            item_label("Nextcloud Work", "caldav-work-1234"),
            "GDS Calendar: Nextcloud Work"
        );
        assert_eq!(
            item_label("   ", "caldav-work-1234"),
            "GDS Calendar: caldav-work-1234"
        );
    }

    #[tokio::test]
    async fn memory_credential_store_supports_store_load_overwrite_and_delete() {
        let store = CredentialStore::in_memory();
        assert!(store.is_available().await);
        assert_eq!(store.load("acc-1").await.unwrap(), None);

        let first = AccountSecret::Password {
            password: "first-secret".to_owned(),
        };
        store
            .store("acc-1", "GDS Calendar: First", &first)
            .await
            .unwrap();
        assert_eq!(store.load("acc-1").await.unwrap(), Some(first));

        let second = AccountSecret::OAuth(OAuthGrant {
            access_token: "tok-2".to_owned(),
            refresh_token: None,
            expires_at_unix: None,
            token_type: "Bearer".to_owned(),
            scope: None,
            client_secret: None,
        });
        store
            .store("acc-1", "GDS Calendar: Second", &second)
            .await
            .unwrap();
        assert_eq!(store.load("acc-1").await.unwrap(), Some(second));

        assert!(store.delete("acc-1").await.unwrap());
        assert!(!store.delete("acc-1").await.unwrap());
        assert_eq!(store.load("acc-1").await.unwrap(), None);
    }
}
