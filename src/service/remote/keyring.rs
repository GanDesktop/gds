//! Persistent remote credential storage backed by the FreeDesktop Secret Service
//! API (`org.freedesktop.secrets`, and `org.freedesktop.portal.Secret` when
//! sandboxed) via pure-Rust `oo7`.
//!
//! Call from a Tokio runtime. Credentials are indexed by `(protocol, server,
//! port, user)` to match [`Address::connection_key`].

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Arc, Mutex as SyncMutex, PoisonError, Weak},
};

use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, percent_encode};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

use super::{Address, Credentials, Protocol};
use crate::service::ParentWindow;

/// Reverse-DNS application identifier attached to every Secret Service item.
pub const APPLICATION_ID: &str = "io.github.GanDesktop.GdsFiles";

/// `xdg:schema` value identifying remote filesystem credentials stored by GDS Files.
pub const SCHEMA_NAME: &str = "io.github.GanDesktop.GdsFiles.RemoteCredentials";

/// `xdg:schema` value identifying LUKS / encrypted volume passphrases stored by GDS Files.
pub const VOLUME_SCHEMA_NAME: &str = "io.github.GanDesktop.GdsFiles.EncryptedVolume";

const ATTR_SCHEMA: &str = "xdg:schema";
const ATTR_APPLICATION: &str = "application";
const ATTR_PROTOCOL: &str = "protocol";
const ATTR_SERVER: &str = "server";
const ATTR_PORT: &str = "port";
const ATTR_USER: &str = "user";
const ATTR_SECRET_KIND: &str = "secret_kind";
const ATTR_PRIVATE_KEY_PATH: &str = "private_key_path";
const ATTR_VOLUME_UUID: &str = "volume_uuid";

const SECRET_KIND_PASSWORD: &str = "password";
const SECRET_KIND_PRIVATE_KEY: &str = "private_key";

const PAYLOAD_V1_HEADER: &str = "gds-remote-credential:v1";
const PAYLOAD_ENCODE_SET: &AsciiSet = &CONTROLS.add(b'%');

/// Shares endpoint write locks between all credential and volume operations in a process.
#[derive(Default)]
pub struct Keyring {
    locks: SyncMutex<HashMap<String, Weak<AsyncMutex<()>>>>,
}

struct EndpointGuard<'a> {
    keyring: &'a Keyring,
    key: String,
    permit: Option<OwnedMutexGuard<()>>,
}

impl Drop for EndpointGuard<'_> {
    fn drop(&mut self) {
        // Release the async mutex permit (and its Arc refcount) before checking whether
        // the map entry is idle so we never leak entries or evict an active lock.
        self.permit.take();
        let mut locks = self
            .keyring
            .locks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if locks
            .get(&self.key)
            .is_some_and(|entry| entry.strong_count() == 0)
        {
            locks.remove(&self.key);
        }
    }
}

impl Keyring {
    async fn lock_endpoint(&self, key: String) -> EndpointGuard<'_> {
        let mutex = {
            let mut locks = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
            locks.retain(|_, entry| entry.strong_count() > 0);
            if let Some(existing) = locks.get(&key).and_then(Weak::upgrade) {
                existing
            } else {
                let created = Arc::new(AsyncMutex::new(()));
                locks.insert(key.clone(), Arc::downgrade(&created));
                created
            }
        };
        let permit = mutex.lock_owned().await;
        EndpointGuard {
            keyring: self,
            key,
            permit: Some(permit),
        }
    }
}

fn remote_lock_key(address: &Address) -> String {
    format!("remote:{}", address.connection_key())
}

fn volume_lock_key(uuid: &str) -> String {
    format!("volume:{uuid}")
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LegacyCleanup {
    None,
    /// Delete only legacy attribute-tagged remote credential items (`secret_kind` attribute set),
    /// never another writer's canonical item.
    RemoveLegacyRemoteItems,
}

fn is_legacy_remote_item(attributes: &HashMap<String, String>) -> bool {
    attributes.contains_key(ATTR_SECRET_KIND)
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

fn decode_v1_credentials(secret: &str) -> Option<Credentials> {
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

fn decode_legacy_credentials(
    attributes: &HashMap<String, String>,
    secret: &str,
) -> Option<Credentials> {
    match attributes.get(ATTR_SECRET_KIND).map(String::as_str) {
        Some(SECRET_KIND_PASSWORD) => (!secret.is_empty()).then(|| Credentials {
            password: secret.to_owned(),
            private_key: None,
            key_passphrase: None,
        }),
        Some(SECRET_KIND_PRIVATE_KEY) => {
            let key_path = attributes
                .get(ATTR_PRIVATE_KEY_PATH)
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())?;
            Some(Credentials {
                password: String::new(),
                private_key: Some(key_path),
                key_passphrase: (!secret.is_empty()).then(|| secret.to_owned()),
            })
        }
        _ => None,
    }
}

pub(crate) fn decode_credentials(
    attributes: &HashMap<String, String>,
    secret_bytes: &[u8],
) -> Option<Credentials> {
    let secret = std::str::from_utf8(secret_bytes).ok()?;
    if is_legacy_remote_item(attributes) {
        decode_legacy_credentials(attributes, secret)
    } else {
        decode_v1_credentials(secret)
    }
}

/// Checks whether the desktop Secret Service (or sandbox Secret portal) is
/// reachable without triggering any user prompt or collection creation.
pub async fn is_available() -> bool {
    platform::is_available().await
}

/// Checks passively whether at least one saved credential entry exists for
/// `address` without creating a collection or prompting to unlock.
///
/// # Errors
/// Returns an error if the Secret Service exists but fails while searching.
pub async fn has_saved(address: &Address) -> Result<bool, Error> {
    let attrs = lookup_attributes(address);
    platform::has_saved_attrs(&attrs).await
}

/// Looks up stored credentials for `address` in the desktop Secret Service.
///
/// Unlocks a locked default collection or matched item via the desktop keyring prompt if
/// necessary. Returns `Ok(None)` when the Secret Service is unavailable, no default
/// collection exists yet, or no matching item is stored.
///
/// # Errors
/// Returns [`Error::Dismissed`] if the user cancels a keyring unlock prompt,
/// or [`Error::Backend`] on other Secret Service failures.
pub async fn lookup(address: &Address) -> Result<Option<Credentials>, Error> {
    lookup_with_window(address, None).await
}

/// Looks up stored credentials for `address`, parenting any Secret Service unlock prompt to
/// `parent_window` when supplied.
///
/// # Errors
/// Returns [`Error::Dismissed`] if the user cancels a keyring unlock prompt,
/// or [`Error::Backend`] on other Secret Service failures.
pub async fn lookup_with_window(
    address: &Address,
    parent_window: Option<&ParentWindow>,
) -> Result<Option<Credentials>, Error> {
    let attrs = lookup_attributes(address);
    platform::lookup_attrs(&attrs, parent_window, decode_credentials).await
}

impl Keyring {
    /// Stores or replaces credentials for `address` in the desktop Secret Service.
    ///
    /// Empty credentials (SSH agent or SMB guest) are a no-op returning `Ok(())`.
    /// All authentication methods share the same endpoint lookup attributes so replacement is
    /// atomic in the keyring daemon; any legacy attribute-tagged items for the same endpoint are
    /// cleaned up after the canonical item is stored.
    ///
    /// # Errors
    /// Returns [`Error::Unavailable`] when no Secret Service is available,
    /// [`Error::Dismissed`] when the user dismisses an unlock or creation prompt,
    /// or [`Error::Backend`] on validation or backend failures.
    pub async fn store(&self, address: &Address, credentials: &Credentials) -> Result<(), Error> {
        self.store_with_window(address, credentials, None).await
    }

    /// Stores or replaces credentials for `address`, parenting any Secret Service prompt to
    /// `parent_window` when supplied.
    ///
    /// # Errors
    /// Returns [`Error::Unavailable`] when no Secret Service is available,
    /// [`Error::Dismissed`] when the user dismisses an unlock or creation prompt,
    /// or [`Error::Backend`] on validation or backend failures.
    pub async fn store_with_window(
        &self,
        address: &Address,
        credentials: &Credentials,
        parent_window: Option<&ParentWindow>,
    ) -> Result<(), Error> {
        let Some(encoded) = encode_item(address, credentials)? else {
            return Ok(());
        };
        let _guard = self.lock_endpoint(remote_lock_key(address)).await;
        let base_attrs = lookup_attributes(address);
        platform::store_attrs(
            &base_attrs,
            encoded,
            LegacyCleanup::RemoveLegacyRemoteItems,
            parent_window,
        )
        .await
    }

    /// Deletes all stored credentials matching `address`.
    ///
    /// Returns `Ok(true)` if at least one matching item was removed, or `Ok(false)`
    /// if the Secret Service is unavailable, no default collection exists, or no
    /// matching item was found.
    ///
    /// # Errors
    /// Returns [`Error::Dismissed`] if the user cancels an unlock prompt, or
    /// [`Error::Backend`] on other Secret Service failures.
    pub async fn delete(&self, address: &Address) -> Result<bool, Error> {
        self.delete_with_window(address, None).await
    }

    /// Deletes all stored credentials matching `address`, parenting any Secret Service prompt to
    /// `parent_window` when supplied.
    ///
    /// # Errors
    /// Returns [`Error::Dismissed`] if the user cancels an unlock prompt, or
    /// [`Error::Backend`] on other Secret Service failures.
    pub async fn delete_with_window(
        &self,
        address: &Address,
        parent_window: Option<&ParentWindow>,
    ) -> Result<bool, Error> {
        let _guard = self.lock_endpoint(remote_lock_key(address)).await;
        let attrs = lookup_attributes(address);
        platform::delete_attrs(&attrs, parent_window).await
    }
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
    lookup_volume_passphrase_with_window(volume_uuid, None).await
}

/// Looks up a stored passphrase for encrypted `volume_uuid`, parenting any keyring
/// unlock prompt to `parent_window` when supplied.
///
/// # Errors
/// Returns [`Error::Dismissed`] if the user cancels a keyring unlock prompt,
/// or [`Error::Backend`] on other Secret Service failures.
pub async fn lookup_volume_passphrase_with_window(
    volume_uuid: &str,
    parent_window: Option<&ParentWindow>,
) -> Result<Option<String>, Error> {
    let uuid = volume_uuid.trim();
    if uuid.is_empty() {
        return Ok(None);
    }
    let attrs = volume_lookup_attributes(uuid);
    platform::lookup_attrs(&attrs, parent_window, |_attrs, secret_bytes| {
        let secret = std::str::from_utf8(secret_bytes).ok()?;
        (!secret.is_empty()).then(|| secret.to_owned())
    })
    .await
}

impl Keyring {
    /// Stores or replaces a passphrase for encrypted `volume_uuid` in the desktop Secret Service.
    ///
    /// Empty UUIDs or empty passphrases are a no-op returning `Ok(())`.
    ///
    /// # Errors
    /// Returns [`Error::Unavailable`] when no Secret Service is available,
    /// [`Error::Dismissed`] when the user cancels a keyring prompt,
    /// or [`Error::Backend`] on backend failures.
    pub async fn store_volume_passphrase(
        &self,
        volume_uuid: &str,
        name: &str,
        passphrase: &str,
    ) -> Result<(), Error> {
        self.store_volume_passphrase_with_window(volume_uuid, name, passphrase, None)
            .await
    }

    /// Stores or replaces a passphrase for encrypted `volume_uuid`, parenting any keyring
    /// prompt to `parent_window` when supplied.
    ///
    /// # Errors
    /// Returns [`Error::Unavailable`] when no Secret Service is available,
    /// [`Error::Dismissed`] when the user cancels a keyring prompt,
    /// or [`Error::Backend`] on backend failures.
    pub async fn store_volume_passphrase_with_window(
        &self,
        volume_uuid: &str,
        name: &str,
        passphrase: &str,
        parent_window: Option<&ParentWindow>,
    ) -> Result<(), Error> {
        let uuid = volume_uuid.trim();
        if uuid.is_empty() || passphrase.is_empty() {
            return Ok(());
        }
        let _guard = self.lock_endpoint(volume_lock_key(uuid)).await;
        let attrs = volume_lookup_attributes(uuid);
        let encoded = EncodedItem {
            label: volume_item_label(uuid, name),
            attributes: attrs.clone(),
            secret: passphrase.to_owned(),
        };
        platform::store_attrs(&attrs, encoded, LegacyCleanup::None, parent_window).await
    }

    /// Deletes any stored passphrase matching encrypted `volume_uuid`.
    ///
    /// # Errors
    /// Returns [`Error::Dismissed`] if the user cancels a keyring prompt, or
    /// [`Error::Backend`] on other Secret Service failures.
    pub async fn delete_volume_passphrase(&self, volume_uuid: &str) -> Result<bool, Error> {
        self.delete_volume_passphrase_with_window(volume_uuid, None)
            .await
    }

    /// Deletes any stored passphrase matching encrypted `volume_uuid`, parenting any keyring
    /// prompt to `parent_window` when supplied.
    ///
    /// # Errors
    /// Returns [`Error::Dismissed`] if the user cancels a keyring prompt, or
    /// [`Error::Backend`] on other Secret Service failures.
    pub async fn delete_volume_passphrase_with_window(
        &self,
        volume_uuid: &str,
        parent_window: Option<&ParentWindow>,
    ) -> Result<bool, Error> {
        let uuid = volume_uuid.trim();
        if uuid.is_empty() {
            return Ok(false);
        }
        let _guard = self.lock_endpoint(volume_lock_key(uuid)).await;
        let attrs = volume_lookup_attributes(uuid);
        platform::delete_attrs(&attrs, parent_window).await
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod platform {
    use std::{
        collections::{BTreeMap, HashMap},
        time::Duration,
    };

    use oo7::{Keyring, Secret, dbus};
    use zbus::names::BusName;

    use super::{EncodedItem, Error, LegacyCleanup, ParentWindow, is_legacy_remote_item};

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

    fn map_dbus_error(error: dbus::Error) -> Error {
        match error {
            dbus::Error::Dismissed => Error::Dismissed,
            dbus::Error::ZBus(err) if is_unavailable_zbus(&err) => Error::Unavailable,
            dbus::Error::Service(dbus::ServiceError::ZBus(err)) if is_unavailable_zbus(&err) => {
                Error::Unavailable
            }
            other => Error::Backend(other.to_string()),
        }
    }

    fn map_keyring_error(error: oo7::Error) -> Error {
        match error {
            oo7::Error::DBus(err) => map_dbus_error(err),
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

    #[derive(Clone, Copy)]
    enum OpenMode {
        Existing,
        CreateDefault,
    }

    enum Backend {
        Sandboxed(Keyring),
        DBus(dbus::Collection),
    }

    enum BackendItem {
        Sandboxed(oo7::Item),
        DBus(dbus::Item),
    }

    impl Backend {
        async fn open(mode: OpenMode) -> Result<Option<Self>, Error> {
            if oo7::ashpd::is_sandboxed() {
                if !is_available().await {
                    return match mode {
                        OpenMode::Existing => Ok(None),
                        OpenMode::CreateDefault => Err(Error::Unavailable),
                    };
                }
                return match Keyring::new().await {
                    Ok(keyring) => Ok(Some(Self::Sandboxed(keyring))),
                    Err(err) => match map_keyring_error(err) {
                        Error::Unavailable if matches!(mode, OpenMode::Existing) => Ok(None),
                        other => Err(other),
                    },
                };
            }

            if !bus_name_available(SECRET_SERVICE_BUS_NAME).await {
                return match mode {
                    OpenMode::Existing => Ok(None),
                    OpenMode::CreateDefault => Err(Error::Unavailable),
                };
            }
            let service = match dbus::Service::new().await {
                Ok(service) => service,
                Err(err) => match map_dbus_error(err) {
                    Error::Unavailable if matches!(mode, OpenMode::Existing) => return Ok(None),
                    other => return Err(other),
                },
            };
            match mode {
                OpenMode::Existing => Ok(service
                    .with_alias(dbus::Service::DEFAULT_COLLECTION)
                    .await
                    .map_err(map_dbus_error)?
                    .map(Self::DBus)),
                OpenMode::CreateDefault => {
                    let collection = service.default_collection().await.map_err(map_dbus_error)?;
                    Ok(Some(Self::DBus(collection)))
                }
            }
        }

        async fn is_locked(&self) -> Result<bool, Error> {
            match self {
                Self::Sandboxed(keyring) => keyring.is_locked().await.map_err(map_keyring_error),
                Self::DBus(collection) => collection.is_locked().await.map_err(map_dbus_error),
            }
        }

        async fn ensure_unlocked(&self, parent_window: Option<&ParentWindow>) -> Result<(), Error> {
            // Secret Service API 0.2 allows daemons (such as KWallet and KeePassXC) to return no
            // items from `SearchItems` while the collection is locked; unlock before searching.
            if self.is_locked().await? {
                match self {
                    Self::Sandboxed(keyring) => {
                        keyring.unlock().await.map_err(map_keyring_error)?;
                    }
                    Self::DBus(collection) => {
                        collection
                            .unlock(parent_window.map(ParentWindow::to_oo7))
                            .await
                            .map_err(map_dbus_error)?;
                    }
                }
                if self.is_locked().await? {
                    return Err(Error::Dismissed);
                }
            }
            Ok(())
        }

        async fn search_items(
            &self,
            attrs: &BTreeMap<String, String>,
        ) -> Result<Vec<BackendItem>, Error> {
            match self {
                Self::Sandboxed(keyring) => Ok(keyring
                    .search_items(attrs)
                    .await
                    .map_err(map_keyring_error)?
                    .into_iter()
                    .map(BackendItem::Sandboxed)
                    .collect()),
                Self::DBus(collection) => Ok(collection
                    .search_items(attrs)
                    .await
                    .map_err(map_dbus_error)?
                    .into_iter()
                    .map(BackendItem::DBus)
                    .collect()),
            }
        }

        async fn create_item(
            &self,
            encoded: &EncodedItem,
            parent_window: Option<&ParentWindow>,
        ) -> Result<Option<String>, Error> {
            match self {
                Self::Sandboxed(keyring) => {
                    keyring
                        .create_item(
                            &encoded.label,
                            &encoded.attributes,
                            Secret::text(&encoded.secret),
                            true,
                        )
                        .await
                        .map_err(map_keyring_error)?;
                    Ok(None)
                }
                Self::DBus(collection) => {
                    let created = collection
                        .create_item(
                            &encoded.label,
                            &encoded.attributes,
                            Secret::text(&encoded.secret),
                            true,
                            parent_window.map(ParentWindow::to_oo7),
                        )
                        .await
                        .map_err(map_dbus_error)?;
                    Ok(Some(created.path().as_str().to_owned()))
                }
            }
        }
    }

    impl BackendItem {
        fn dbus_path(&self) -> Option<&str> {
            match self {
                Self::Sandboxed(_) => None,
                Self::DBus(item) => Some(item.path().as_str()),
            }
        }

        fn debug_label(&self) -> &str {
            self.dbus_path().unwrap_or("<sandboxed>")
        }

        async fn is_locked(&self) -> Result<bool, Error> {
            match self {
                Self::Sandboxed(item) => item.is_locked().await.map_err(map_keyring_error),
                Self::DBus(item) => item.is_locked().await.map_err(map_dbus_error),
            }
        }

        async fn ensure_unlocked(&self, parent_window: Option<&ParentWindow>) -> Result<(), Error> {
            if self.is_locked().await? {
                match self {
                    Self::Sandboxed(item) => {
                        item.unlock().await.map_err(map_keyring_error)?;
                    }
                    Self::DBus(item) => {
                        item.unlock(parent_window.map(ParentWindow::to_oo7))
                            .await
                            .map_err(map_dbus_error)?;
                    }
                }
                if self.is_locked().await? {
                    return Err(Error::Dismissed);
                }
            }
            Ok(())
        }

        async fn attributes(&self) -> Result<HashMap<String, String>, Error> {
            match self {
                Self::Sandboxed(item) => item.attributes().await.map_err(map_keyring_error),
                Self::DBus(item) => item.attributes().await.map_err(map_dbus_error),
            }
        }

        async fn modified(&self) -> Result<Duration, Error> {
            match self {
                Self::Sandboxed(item) => item.modified().await.map_err(map_keyring_error),
                Self::DBus(item) => item.modified().await.map_err(map_dbus_error),
            }
        }

        async fn secret(&self) -> Result<Secret, Error> {
            match self {
                Self::Sandboxed(item) => item.secret().await.map_err(map_keyring_error),
                Self::DBus(item) => item.secret().await.map_err(map_dbus_error),
            }
        }

        async fn delete(&self, parent_window: Option<&ParentWindow>) -> Result<(), Error> {
            match self {
                Self::Sandboxed(item) => item.delete().await.map_err(map_keyring_error),
                Self::DBus(item) => item
                    .delete(parent_window.map(ParentWindow::to_oo7))
                    .await
                    .map_err(map_dbus_error),
            }
        }
    }

    pub(super) async fn has_saved_attrs(attrs: &BTreeMap<String, String>) -> Result<bool, Error> {
        let backend = match Backend::open(OpenMode::Existing).await {
            Ok(Some(backend)) => backend,
            Ok(None) | Err(Error::Dismissed) => return Ok(false),
            Err(err) => return Err(err),
        };
        if matches!(backend, Backend::Sandboxed(_)) && backend.is_locked().await? {
            return Ok(false);
        }
        Ok(!backend.search_items(attrs).await?.is_empty())
    }

    pub(super) async fn lookup_attrs<T>(
        attrs: &BTreeMap<String, String>,
        parent_window: Option<&ParentWindow>,
        decode: impl Fn(&HashMap<String, String>, &[u8]) -> Option<T>,
    ) -> Result<Option<T>, Error> {
        let Some(backend) = Backend::open(OpenMode::Existing).await? else {
            return Ok(None);
        };
        backend.ensure_unlocked(parent_window).await?;
        let items = backend.search_items(attrs).await?;
        if items.is_empty() {
            return Ok(None);
        }

        struct RankedItem {
            is_legacy: bool,
            modified: Duration,
            item: BackendItem,
            attributes: HashMap<String, String>,
        }

        let mut ranked = Vec::with_capacity(items.len());
        let mut first_attr_error = None;
        for item in items {
            let item_attrs = match item.attributes().await {
                Ok(item_attrs) => item_attrs,
                Err(err) => {
                    tracing::debug!(
                        path = %item.debug_label(),
                        error = %err,
                        "failed to read keyring item attributes during candidate ranking"
                    );
                    if first_attr_error.is_none() {
                        first_attr_error = Some(err);
                    }
                    continue;
                }
            };
            let is_legacy = is_legacy_remote_item(&item_attrs);
            let modified = match item.modified().await {
                Ok(modified) => modified,
                Err(err) => {
                    tracing::debug!(
                        path = %item.debug_label(),
                        error = %err,
                        "failed to read keyring item modification time during candidate ranking"
                    );
                    Duration::ZERO
                }
            };
            ranked.push(RankedItem {
                is_legacy,
                modified,
                item,
                attributes: item_attrs,
            });
        }
        // Prefer canonical (non-legacy) items over legacy attribute-tagged items, breaking ties
        // by most recent modification timestamp.
        ranked.sort_by_key(|entry| (entry.is_legacy, std::cmp::Reverse(entry.modified)));

        for candidate in ranked {
            candidate.item.ensure_unlocked(parent_window).await?;
            let secret = candidate.item.secret().await?;
            if let Some(decoded) = decode(&candidate.attributes, secret.as_bytes()) {
                return Ok(Some(decoded));
            }
        }
        if let Some(err) = first_attr_error {
            return Err(err);
        }
        Ok(None)
    }

    pub(super) async fn store_attrs(
        base_attrs: &BTreeMap<String, String>,
        encoded: EncodedItem,
        cleanup: LegacyCleanup,
        parent_window: Option<&ParentWindow>,
    ) -> Result<(), Error> {
        let Some(backend) = Backend::open(OpenMode::CreateDefault).await? else {
            return Err(Error::Unavailable);
        };
        backend.ensure_unlocked(parent_window).await?;
        let created_path = backend.create_item(&encoded, parent_window).await?;

        if cleanup == LegacyCleanup::RemoveLegacyRemoteItems {
            match backend.search_items(base_attrs).await {
                Ok(existing) => {
                    for item in existing {
                        if let Some(created) = created_path.as_deref()
                            && item.dbus_path() == Some(created)
                        {
                            continue;
                        }
                        match item.attributes().await {
                            Ok(item_attrs) if is_legacy_remote_item(&item_attrs) => {
                                if let Err(err) = item.delete(parent_window).await {
                                    tracing::debug!(
                                        path = %item.debug_label(),
                                        error = %err,
                                        "failed to clean up legacy keyring item"
                                    );
                                }
                            }
                            Ok(_) => {}
                            Err(err) => {
                                tracing::debug!(
                                    path = %item.debug_label(),
                                    error = %err,
                                    "failed to read attributes during legacy keyring cleanup"
                                );
                            }
                        }
                    }
                }
                Err(err) => {
                    tracing::debug!(
                        error = %err,
                        "failed to search legacy keyring items for cleanup"
                    );
                }
            }
        }
        Ok(())
    }

    pub(super) async fn delete_attrs(
        base_attrs: &BTreeMap<String, String>,
        parent_window: Option<&ParentWindow>,
    ) -> Result<bool, Error> {
        let Some(backend) = Backend::open(OpenMode::Existing).await? else {
            return Ok(false);
        };
        backend.ensure_unlocked(parent_window).await?;
        let items = backend.search_items(base_attrs).await?;
        if items.is_empty() {
            return Ok(false);
        }
        for item in items {
            item.delete(parent_window).await?;
        }
        Ok(true)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
mod platform {
    use std::collections::{BTreeMap, HashMap};

    use super::{EncodedItem, Error, LegacyCleanup, ParentWindow};

    pub(super) async fn is_available() -> bool {
        false
    }

    pub(super) async fn has_saved_attrs(_attrs: &BTreeMap<String, String>) -> Result<bool, Error> {
        Ok(false)
    }

    pub(super) async fn lookup_attrs<T>(
        _attrs: &BTreeMap<String, String>,
        _parent_window: Option<&ParentWindow>,
        _decode: impl Fn(&HashMap<String, String>, &[u8]) -> Option<T>,
    ) -> Result<Option<T>, Error> {
        Ok(None)
    }

    pub(super) async fn store_attrs(
        _base_attrs: &BTreeMap<String, String>,
        _encoded: EncodedItem,
        _cleanup: LegacyCleanup,
        _parent_window: Option<&ParentWindow>,
    ) -> Result<(), Error> {
        Err(Error::Unavailable)
    }

    pub(super) async fn delete_attrs(
        _base_attrs: &BTreeMap<String, String>,
        _parent_window: Option<&ParentWindow>,
    ) -> Result<bool, Error> {
        Ok(false)
    }
}

#[cfg(test)]
mod tests;
