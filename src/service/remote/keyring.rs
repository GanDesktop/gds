//! Persistent remote credential storage backed by the FreeDesktop Secret Service
//! API (`org.freedesktop.secrets`, and `org.freedesktop.portal.Secret` when
//! sandboxed) via pure-Rust `oo7`.
//!
//! Call from a Tokio runtime. Credentials are indexed by `(protocol, server,
//! port, user)` to match [`Address::connection_key`].

use std::{borrow::Cow, collections::BTreeMap, path::PathBuf};

use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, percent_encode};
use tokio::sync::Mutex as AsyncMutex;

use super::{Address, Credentials, Protocol};

const APPLICATION_ID: &str = "io.github.GanDesktop.GdsFiles";
const SCHEMA_NAME: &str = "io.github.GanDesktop.GdsFiles.RemoteCredentials";
const VOLUME_SCHEMA_NAME: &str = "io.github.GanDesktop.GdsFiles.EncryptedVolume";

const ATTR_SCHEMA: &str = "xdg:schema";
const ATTR_APPLICATION: &str = "application";
const ATTR_PROTOCOL: &str = "protocol";
const ATTR_SERVER: &str = "server";
const ATTR_PORT: &str = "port";
const ATTR_USER: &str = "user";
const ATTR_VOLUME_UUID: &str = "volume_uuid";

const SECRET_KIND_PASSWORD: &str = "password";
const SECRET_KIND_PRIVATE_KEY: &str = "private_key";

const PAYLOAD_V1_HEADER: &str = "gds-remote-credential:v1";
const PAYLOAD_ENCODE_SET: &AsciiSet = &CONTROLS.add(b'%');

static WRITE_LOCK: AsyncMutex<()> = AsyncMutex::const_new(());

/// Errors produced when communicating with the desktop Secret Service.
///
/// Error messages never include secret values.
#[derive(Debug, thiserror::Error)]
pub enum Error {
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

struct EncodedItem {
    label: String,
    attributes: BTreeMap<String, String>,
    secret: String,
}

fn protocol_str(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::Sftp => "sftp",
        Protocol::Smb => "smb",
    }
}

fn default_port(protocol: Protocol) -> u16 {
    match protocol {
        Protocol::Sftp => 22,
        Protocol::Smb => 445,
    }
}

/// Builds the fixed lookup attributes identifying the credential item belonging to `address`.
#[must_use]
pub(crate) fn lookup_attributes(address: &Address) -> BTreeMap<String, String> {
    BTreeMap::from([
        (ATTR_SCHEMA.to_owned(), SCHEMA_NAME.to_owned()),
        (ATTR_APPLICATION.to_owned(), APPLICATION_ID.to_owned()),
        (
            ATTR_PROTOCOL.to_owned(),
            protocol_str(address.protocol()).to_owned(),
        ),
        (ATTR_SERVER.to_owned(), address.host().to_owned()),
        (ATTR_PORT.to_owned(), address.port().to_string()),
        (ATTR_USER.to_owned(), address.username()),
    ])
}

/// Formats a human-readable Secret Service item label without embedding any secret.
#[must_use]
pub(crate) fn item_label(address: &Address) -> String {
    let protocol = match address.protocol() {
        Protocol::Sftp => "SFTP",
        Protocol::Smb => "SMB",
    };
    let host = if address.host().contains(':') {
        format!("[{}]", address.host())
    } else {
        address.host().to_owned()
    };
    let endpoint = if address.port() == default_port(address.protocol()) {
        host
    } else {
        format!("{host}:{}", address.port())
    };
    let user = address.username();
    if user.is_empty() {
        format!("GDS Files ({protocol}): {endpoint}")
    } else {
        format!("GDS Files ({protocol}): {user}@{endpoint}")
    }
}

fn encode_payload_value(raw: &str) -> String {
    percent_encode(raw.as_bytes(), PAYLOAD_ENCODE_SET).to_string()
}

fn decode_payload_value(raw: &str) -> Option<String> {
    percent_decode_str(raw)
        .decode_utf8()
        .ok()
        .map(Cow::into_owned)
}

fn encode_item(address: &Address, credentials: &Credentials) -> Result<Option<EncodedItem>, Error> {
    // Keep Secret Service lookup attributes fixed to the endpoint identity so `replace = true`
    // atomically updates one canonical item regardless of auth method or key path changes.
    let attributes = lookup_attributes(address);
    if let Some(key_path) = credentials.private_key.as_ref() {
        if !key_path.is_absolute() {
            return Err(Error::Backend(
                "private key path must be absolute".to_owned(),
            ));
        }
        let Some(key_path) = key_path.to_str() else {
            return Err(Error::Backend(
                "private key path must be valid UTF-8".to_owned(),
            ));
        };
        let mut secret = format!(
            "{PAYLOAD_V1_HEADER}\nkind={SECRET_KIND_PRIVATE_KEY}\nprivate_key_path={}",
            encode_payload_value(key_path),
        );
        if let Some(passphrase) = credentials
            .key_passphrase
            .as_deref()
            .filter(|value| !value.is_empty())
        {
            secret.push_str("\nkey_passphrase=");
            secret.push_str(&encode_payload_value(passphrase));
        }
        return Ok(Some(EncodedItem {
            label: item_label(address),
            attributes,
            secret,
        }));
    }
    if !credentials.password.is_empty() {
        let secret = format!(
            "{PAYLOAD_V1_HEADER}\nkind={SECRET_KIND_PASSWORD}\npassword={}",
            encode_payload_value(&credentials.password),
        );
        return Ok(Some(EncodedItem {
            label: item_label(address),
            attributes,
            secret,
        }));
    }
    Ok(None)
}

pub(crate) fn decode_credentials(secret_bytes: &[u8]) -> Option<Credentials> {
    let secret = std::str::from_utf8(secret_bytes).ok()?;
    let mut lines = secret.split('\n');
    if lines.next()? != PAYLOAD_V1_HEADER {
        return None;
    }

    let mut kind: Option<String> = None;
    let mut password: Option<String> = None;
    let mut private_key_path: Option<String> = None;
    let mut key_passphrase: Option<String> = None;

    for line in lines {
        let (key, encoded_value) = line.split_once('=')?;
        let value = decode_payload_value(encoded_value)?;
        match key {
            "kind" if kind.is_none() => kind = Some(value),
            "password" if password.is_none() => password = Some(value),
            "private_key_path" if private_key_path.is_none() => private_key_path = Some(value),
            "key_passphrase" if key_passphrase.is_none() => key_passphrase = Some(value),
            _ => return None,
        }
    }

    match kind.as_deref() {
        Some(SECRET_KIND_PASSWORD) => {
            if private_key_path.is_some() || key_passphrase.is_some() {
                return None;
            }
            let password = password.filter(|value| !value.is_empty())?;
            Some(Credentials {
                password,
                private_key: None,
                key_passphrase: None,
            })
        }
        Some(SECRET_KIND_PRIVATE_KEY) => {
            if password.is_some() {
                return None;
            }
            let key_path = private_key_path
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())?;
            Some(Credentials {
                password: String::new(),
                private_key: Some(key_path),
                key_passphrase: key_passphrase.filter(|value| !value.is_empty()),
            })
        }
        _ => None,
    }
}

/// Checks whether the desktop Secret Service (or sandbox Secret portal) is
/// reachable without triggering any user prompt or collection creation.
pub async fn is_available() -> bool {
    platform::is_available().await
}

/// Looks up stored credentials for `address` in the desktop Secret Service.
///
/// # Errors
/// Returns [`Error::Dismissed`] if the user cancels a keyring unlock prompt,
/// or [`Error::Backend`] on other Secret Service failures.
pub async fn lookup(address: &Address) -> Result<Option<Credentials>, Error> {
    let attrs = lookup_attributes(address);
    platform::lookup_attrs(&attrs, decode_credentials).await
}

/// Stores or replaces credentials for `address` in the desktop Secret Service.
///
/// Empty credentials (SSH agent or SMB guest) are a no-op returning `Ok(())`.
///
/// # Errors
/// Returns [`Error::Unavailable`] when no Secret Service is available,
/// [`Error::Dismissed`] when the user dismisses an unlock or creation prompt,
/// or [`Error::Backend`] on validation or backend failures.
pub async fn store(address: &Address, credentials: &Credentials) -> Result<(), Error> {
    let Some(encoded) = encode_item(address, credentials)? else {
        return Ok(());
    };
    let _guard = WRITE_LOCK.lock().await;
    platform::store_attrs(encoded).await
}

/// Deletes all stored credentials matching `address`.
///
/// # Errors
/// Returns [`Error::Dismissed`] if the user cancels an unlock prompt, or
/// [`Error::Backend`] on other Secret Service failures.
pub async fn delete(address: &Address) -> Result<bool, Error> {
    let _guard = WRITE_LOCK.lock().await;
    let attrs = lookup_attributes(address);
    platform::delete_attrs(&attrs).await
}

/// Builds the lookup attributes identifying the stored passphrase for an encrypted volume UUID.
#[must_use]
pub(crate) fn volume_lookup_attributes(volume_uuid: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        (ATTR_SCHEMA.to_owned(), VOLUME_SCHEMA_NAME.to_owned()),
        (ATTR_APPLICATION.to_owned(), APPLICATION_ID.to_owned()),
        (ATTR_VOLUME_UUID.to_owned(), volume_uuid.trim().to_owned()),
    ])
}

/// Formats a human-readable Secret Service label for an encrypted volume without embedding any secret.
#[must_use]
pub(crate) fn volume_item_label(volume_uuid: &str, name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        format!("GDS Files (LUKS): {}", volume_uuid.trim())
    } else {
        format!("GDS Files (LUKS): {trimmed}")
    }
}

/// Checks passively whether a saved passphrase exists for encrypted `volume_uuid`
/// without unlocking collections or showing prompts.
///
/// # Errors
/// Returns an error if the Secret Service exists but fails while searching.
pub async fn has_saved_volume_passphrase(volume_uuid: &str) -> Result<bool, Error> {
    let uuid = volume_uuid.trim();
    if uuid.is_empty() {
        return Ok(false);
    }
    let attrs = volume_lookup_attributes(uuid);
    platform::has_saved_attrs(&attrs).await
}

/// Looks up a stored passphrase for encrypted `volume_uuid` in the desktop Secret Service.
///
/// # Errors
/// Returns [`Error::Dismissed`] if the user cancels a keyring unlock prompt,
/// or [`Error::Backend`] on other Secret Service failures.
pub async fn lookup_volume_passphrase(volume_uuid: &str) -> Result<Option<String>, Error> {
    let uuid = volume_uuid.trim();
    if uuid.is_empty() {
        return Ok(None);
    }
    let attrs = volume_lookup_attributes(uuid);
    platform::lookup_attrs(&attrs, |secret_bytes| {
        let secret = std::str::from_utf8(secret_bytes).ok()?;
        (!secret.is_empty()).then(|| secret.to_owned())
    })
    .await
}

/// Stores or replaces a passphrase for encrypted `volume_uuid` in the desktop Secret Service.
///
/// Empty UUIDs or empty passphrases are a no-op returning `Ok(())`.
///
/// # Errors
/// Returns [`Error::Unavailable`] when no Secret Service is available,
/// [`Error::Dismissed`] when the user cancels a keyring prompt,
/// or [`Error::Backend`] on backend failures.
pub async fn store_volume_passphrase(
    volume_uuid: &str,
    name: &str,
    passphrase: &str,
) -> Result<(), Error> {
    let uuid = volume_uuid.trim();
    if uuid.is_empty() || passphrase.is_empty() {
        return Ok(());
    }
    let _guard = WRITE_LOCK.lock().await;
    let encoded = EncodedItem {
        label: volume_item_label(uuid, name),
        attributes: volume_lookup_attributes(uuid),
        secret: passphrase.to_owned(),
    };
    platform::store_attrs(encoded).await
}

/// Deletes any stored passphrase matching encrypted `volume_uuid`.
///
/// # Errors
/// Returns [`Error::Dismissed`] if the user cancels a keyring prompt, or
/// [`Error::Backend`] on other Secret Service failures.
pub async fn delete_volume_passphrase(volume_uuid: &str) -> Result<bool, Error> {
    let uuid = volume_uuid.trim();
    if uuid.is_empty() {
        return Ok(false);
    }
    let _guard = WRITE_LOCK.lock().await;
    let attrs = volume_lookup_attributes(uuid);
    platform::delete_attrs(&attrs).await
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod platform {
    use std::collections::BTreeMap;

    use oo7::{Keyring, Secret, dbus};
    use zbus::names::BusName;

    use super::{EncodedItem, Error};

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

    fn map_keyring_error(error: oo7::Error) -> Error {
        match error {
            oo7::Error::DBus(dbus::Error::Dismissed) => Error::Dismissed,
            oo7::Error::DBus(dbus::Error::ZBus(err)) if is_unavailable_zbus(&err) => {
                Error::Unavailable
            }
            oo7::Error::DBus(dbus::Error::Service(dbus::ServiceError::ZBus(err)))
                if is_unavailable_zbus(&err) =>
            {
                Error::Unavailable
            }
            oo7::Error::File(oo7::file::Error::Portal(oo7::ashpd::Error::PortalNotFound(_))) => {
                Error::Unavailable
            }
            oo7::Error::File(oo7::file::Error::Portal(oo7::ashpd::Error::Response(
                oo7::ashpd::desktop::ResponseError::Cancelled,
            ))) => Error::Dismissed,
            other => Error::Backend(other.to_string()),
        }
    }

    pub(super) async fn is_available() -> bool {
        if oo7::ashpd::is_sandboxed() && bus_name_available(PORTAL_BUS_NAME).await {
            return true;
        }
        bus_name_available(SECRET_SERVICE_BUS_NAME).await
    }

    async fn open_keyring(require_available: bool) -> Result<Option<Keyring>, Error> {
        if !is_available().await {
            return if require_available {
                Err(Error::Unavailable)
            } else {
                Ok(None)
            };
        }
        match Keyring::new().await {
            Ok(keyring) => Ok(Some(keyring)),
            Err(err) => match map_keyring_error(err) {
                Error::Unavailable if !require_available => Ok(None),
                other => Err(other),
            },
        }
    }

    async fn ensure_unlocked(keyring: &Keyring) -> Result<(), Error> {
        // Secret Service API 0.2 allows daemons (such as KWallet and KeePassXC) to return no
        // items from `SearchItems` while the collection is locked; unlock before searching.
        if keyring.is_locked().await.map_err(map_keyring_error)? {
            keyring.unlock().await.map_err(map_keyring_error)?;
            if keyring.is_locked().await.map_err(map_keyring_error)? {
                return Err(Error::Dismissed);
            }
        }
        Ok(())
    }

    pub(super) async fn has_saved_attrs(attrs: &BTreeMap<String, String>) -> Result<bool, Error> {
        let keyring = match open_keyring(false).await {
            Ok(Some(keyring)) => keyring,
            Ok(None) | Err(Error::Dismissed) => return Ok(false),
            Err(err) => return Err(err),
        };
        if oo7::ashpd::is_sandboxed() && keyring.is_locked().await.map_err(map_keyring_error)? {
            return Ok(false);
        }
        Ok(!keyring
            .search_items(attrs)
            .await
            .map_err(map_keyring_error)?
            .is_empty())
    }

    pub(super) async fn lookup_attrs<T>(
        attrs: &BTreeMap<String, String>,
        decode: impl Fn(&[u8]) -> Option<T>,
    ) -> Result<Option<T>, Error> {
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
                    return Err(Error::Dismissed);
                }
            }
            let secret = item.secret().await.map_err(map_keyring_error)?;
            if let Some(decoded) = decode(secret.as_bytes()) {
                return Ok(Some(decoded));
            }
        }
        Ok(None)
    }

    pub(super) async fn store_attrs(encoded: EncodedItem) -> Result<(), Error> {
        let Some(keyring) = open_keyring(true).await? else {
            return Err(Error::Unavailable);
        };
        ensure_unlocked(&keyring).await?;
        keyring
            .create_item(
                &encoded.label,
                &encoded.attributes,
                Secret::text(&encoded.secret),
                true,
            )
            .await
            .map_err(map_keyring_error)
    }

    pub(super) async fn delete_attrs(base_attrs: &BTreeMap<String, String>) -> Result<bool, Error> {
        let Some(keyring) = open_keyring(false).await? else {
            return Ok(false);
        };
        ensure_unlocked(&keyring).await?;
        let items = keyring
            .search_items(base_attrs)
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

    use super::{EncodedItem, Error};

    pub(super) async fn is_available() -> bool {
        false
    }

    pub(super) async fn has_saved_attrs(_attrs: &BTreeMap<String, String>) -> Result<bool, Error> {
        Ok(false)
    }

    pub(super) async fn lookup_attrs<T>(
        _attrs: &BTreeMap<String, String>,
        _decode: impl Fn(&[u8]) -> Option<T>,
    ) -> Result<Option<T>, Error> {
        Ok(None)
    }

    pub(super) async fn store_attrs(_encoded: EncodedItem) -> Result<(), Error> {
        Err(Error::Unavailable)
    }

    pub(super) async fn delete_attrs(
        _base_attrs: &BTreeMap<String, String>,
    ) -> Result<bool, Error> {
        Ok(false)
    }
}

#[cfg(test)]
mod tests;
