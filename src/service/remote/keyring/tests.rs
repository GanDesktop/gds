use super::*;
use std::path::Path;

#[test]
fn attribute_encoding_and_decoding_cover_password_key_legacy_guest_and_isolation() {
    let sftp_default = Address::parse("sftp://alice@files.example.com/srv/data").expect("sftp");
    let sftp_sub = Address::parse("sftp://alice@files.example.com/home/alice").expect("sftp sub");
    let sftp_port = Address::parse("sftp://alice@files.example.com:2222/srv/data").expect("port");
    let sftp_other_user = Address::parse("sftp://bob@files.example.com/srv/data").expect("bob");
    let smb_domain = Address::parse("smb://CORP%5Calice@nas.local/media/photos").expect("smb");
    let ipv6 = Address::parse("sftp://alice@[2001:db8::1]:2200/").expect("ipv6");

    // Different folders on the same connection share lookup attributes.
    assert_eq!(
        lookup_attributes(&sftp_default),
        lookup_attributes(&sftp_sub)
    );
    // Different ports, users, or protocols are isolated.
    assert_ne!(
        lookup_attributes(&sftp_default),
        lookup_attributes(&sftp_port)
    );
    assert_ne!(
        lookup_attributes(&sftp_default),
        lookup_attributes(&sftp_other_user)
    );
    assert_ne!(
        lookup_attributes(&sftp_default),
        lookup_attributes(&smb_domain)
    );

    assert_eq!(
        item_label(&sftp_default),
        "GDS Files (SFTP): alice@files.example.com"
    );
    assert_eq!(
        item_label(&sftp_port),
        "GDS Files (SFTP): alice@files.example.com:2222"
    );
    assert_eq!(
        item_label(&smb_domain),
        r"GDS Files (SMB): CORP\alice@nas.local"
    );
    assert_eq!(
        item_label(&ipv6),
        "GDS Files (SFTP): alice@[2001:db8::1]:2200"
    );

    let expected_attrs = lookup_attributes(&sftp_default);

    // Password round-trip (including control chars, `%`, `=`, and Unicode) uses fixed endpoint attrs.
    let password_creds = Credentials {
        password: "s3cr3t\nline=2%25-密码\r".to_owned(),
        ..Default::default()
    };
    let encoded = encode_item(&sftp_default, &password_creds)
        .expect("encode password")
        .expect("non-empty item");
    assert_eq!(encoded.attributes, expected_attrs);
    assert!(!encoded.attributes.contains_key(ATTR_SECRET_KIND));
    assert!(!encoded.attributes.contains_key(ATTR_PRIVATE_KEY_PATH));

    let as_hash: HashMap<String, String> = encoded.attributes.into_iter().collect();
    let decoded = decode_credentials(&as_hash, encoded.secret.as_bytes()).expect("decode password");
    assert_eq!(decoded.password, "s3cr3t\nline=2%25-密码\r");
    assert!(decoded.private_key.is_none());
    assert!(decoded.key_passphrase.is_none());

    // Private key with passphrase uses the exact same endpoint attributes so replace=true is atomic.
    let key_creds = Credentials {
        private_key: Some(PathBuf::from("/home/alice/.ssh/id_ed25519")),
        key_passphrase: Some("pass=phrase\n%100".to_owned()),
        ..Default::default()
    };
    let encoded = encode_item(&sftp_default, &key_creds)
        .expect("encode key")
        .expect("non-empty item");
    assert_eq!(encoded.attributes, expected_attrs);
    let as_hash: HashMap<String, String> = encoded.attributes.into_iter().collect();
    let decoded = decode_credentials(&as_hash, encoded.secret.as_bytes()).expect("decode key");
    assert!(decoded.password.is_empty());
    assert_eq!(
        decoded.private_key.as_deref(),
        Some(Path::new("/home/alice/.ssh/id_ed25519"))
    );
    assert_eq!(decoded.key_passphrase.as_deref(), Some("pass=phrase\n%100"));

    // Private key without passphrase round-trip.
    let unencrypted_key = Credentials {
        private_key: Some(PathBuf::from("/home/alice/.ssh/id_rsa")),
        key_passphrase: None,
        ..Default::default()
    };
    let encoded = encode_item(&sftp_default, &unencrypted_key)
        .expect("encode key without passphrase")
        .expect("non-empty item");
    assert_eq!(encoded.attributes, expected_attrs);
    let as_hash: HashMap<String, String> = encoded.attributes.into_iter().collect();
    let decoded =
        decode_credentials(&as_hash, encoded.secret.as_bytes()).expect("decode unencrypted key");
    assert_eq!(
        decoded.private_key.as_deref(),
        Some(Path::new("/home/alice/.ssh/id_rsa"))
    );
    assert!(decoded.key_passphrase.is_none());

    // Legacy attribute-tagged items remain readable for seamless migration.
    let mut legacy_pw_attrs: HashMap<String, String> = expected_attrs.clone().into_iter().collect();
    legacy_pw_attrs.insert(ATTR_SECRET_KIND.to_owned(), SECRET_KIND_PASSWORD.to_owned());
    let legacy_pw =
        decode_credentials(&legacy_pw_attrs, b"old-pw").expect("decode legacy password");
    assert_eq!(legacy_pw.password, "old-pw");
    assert!(legacy_pw.private_key.is_none());

    let mut legacy_key_attrs: HashMap<String, String> =
        expected_attrs.clone().into_iter().collect();
    legacy_key_attrs.insert(
        ATTR_SECRET_KIND.to_owned(),
        SECRET_KIND_PRIVATE_KEY.to_owned(),
    );
    legacy_key_attrs.insert(
        ATTR_PRIVATE_KEY_PATH.to_owned(),
        "/home/alice/.ssh/legacy_key".to_owned(),
    );
    let legacy_key =
        decode_credentials(&legacy_key_attrs, b"old-pass").expect("decode legacy private key");
    assert_eq!(
        legacy_key.private_key.as_deref(),
        Some(Path::new("/home/alice/.ssh/legacy_key"))
    );
    assert_eq!(legacy_key.key_passphrase.as_deref(), Some("old-pass"));

    // Empty credentials (SSH agent / SMB guest) produce no item.
    assert!(
        encode_item(&sftp_default, &Credentials::default())
            .expect("empty credentials")
            .is_none()
    );
    assert!(!Credentials::default().has_secret());
    assert!(password_creds.has_secret());
    assert!(unencrypted_key.has_secret());

    // Relative private key paths are rejected.
    let relative = Credentials {
        private_key: Some(PathBuf::from(".ssh/id_ed25519")),
        ..Default::default()
    };
    assert!(encode_item(&sftp_default, &relative).is_err());
}

#[tokio::test]
async fn endpoint_lock_serializes_same_key_allows_distinct_keys_and_cleans_up() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::sync::Notify;

    let keyring = Arc::new(Keyring::default());
    let first_key = "test-lock:endpoint-a".to_owned();
    let other_key = "test-lock:endpoint-b".to_owned();

    let first_guard = keyring.lock_endpoint(first_key.clone()).await;

    // A distinct endpoint acquires immediately without blocking.
    let other_guard = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        keyring.lock_endpoint(other_key.clone()),
    )
    .await
    .expect("distinct endpoint must not block");
    drop(other_guard);

    let second_entered = Arc::new(AtomicBool::new(false));
    let second_acquired = Arc::new(Notify::new());
    let entered_flag = Arc::clone(&second_entered);
    let acquired_notify = Arc::clone(&second_acquired);
    let second_key = first_key.clone();
    let second_keyring = keyring.clone();
    let second_task = tokio::spawn(async move {
        let _guard = second_keyring.lock_endpoint(second_key).await;
        entered_flag.store(true, Ordering::SeqCst);
        acquired_notify.notify_one();
    });

    tokio::task::yield_now().await;
    assert!(
        !second_entered.load(Ordering::SeqCst),
        "second writer for the same endpoint must wait while first holds guard"
    );

    drop(first_guard);
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        second_acquired.notified(),
    )
    .await
    .expect("second writer must proceed once first releases");
    second_task.await.expect("join second writer");

    let locks = keyring.locks.lock().expect("endpoint locks");
    assert!(!locks.contains_key(&first_key));
    assert!(!locks.contains_key(&other_key));
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod dbus_integration {
    use std::{
        collections::HashMap,
        io::{BufRead as _, BufReader},
        path::{Path, PathBuf},
        process::{Command as Process, Stdio},
        sync::{
            Arc, Mutex,
            atomic::{AtomicU64, Ordering},
        },
    };

    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Str, Value};

    use super::super::*;

    const SERVICE_BUS_NAME: &str = "org.freedesktop.secrets";
    const SERVICE_PATH: &str = "/org/freedesktop/secrets";
    const COLLECTION_PATH: &str = "/org/freedesktop/secrets/collection/default";

    #[derive(Clone)]
    struct StoredItem {
        path: OwnedObjectPath,
        attributes: HashMap<String, String>,
        secret: Vec<u8>,
        content_type: String,
        modified: u64,
        locked: bool,
    }

    #[derive(Default)]
    struct MockStore {
        has_default: bool,
        collection_locked: bool,
        hide_items_when_collection_locked: bool,
        reject_unlock: bool,
        next_session: AtomicU64,
        next_item: AtomicU64,
        clock: AtomicU64,
        items: HashMap<String, StoredItem>,
    }

    struct MockService {
        connection: zbus::Connection,
        store: Arc<Mutex<MockStore>>,
    }

    #[zbus::interface(name = "org.freedesktop.Secret.Service")]
    impl MockService {
        async fn open_session(
            &self,
            algorithm: &str,
            _input: Value<'_>,
        ) -> zbus::fdo::Result<(OwnedValue, OwnedObjectPath)> {
            if algorithm != "plain" {
                return Err(zbus::fdo::Error::NotSupported(
                    "mock secret service supports plain sessions only".to_owned(),
                ));
            }
            let id = self
                .store
                .lock()
                .expect("store")
                .next_session
                .fetch_add(1, Ordering::Relaxed)
                + 1;
            let path = OwnedObjectPath::try_from(format!("/org/freedesktop/secrets/session/s{id}"))
                .expect("session path");
            self.connection
                .object_server()
                .at(path.clone(), MockSession)
                .await
                .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
            let output = OwnedValue::try_from(Value::from(Str::from(""))).expect("empty output");
            Ok((output, path))
        }

        async fn read_alias(&self, name: &str) -> OwnedObjectPath {
            let has_default = self.store.lock().expect("store").has_default;
            if name == "default" && has_default {
                OwnedObjectPath::try_from(COLLECTION_PATH).expect("collection path")
            } else {
                OwnedObjectPath::try_from("/").expect("root path")
            }
        }

        async fn create_collection(
            &self,
            _properties: HashMap<String, OwnedValue>,
            alias: &str,
        ) -> zbus::fdo::Result<(OwnedObjectPath, OwnedObjectPath)> {
            if alias == "default" {
                let first = {
                    let mut guard = self.store.lock().expect("store");
                    let first = !guard.has_default;
                    guard.has_default = true;
                    first
                };
                if first {
                    self.connection
                        .object_server()
                        .at(
                            COLLECTION_PATH,
                            MockCollection {
                                connection: self.connection.clone(),
                                store: Arc::clone(&self.store),
                            },
                        )
                        .await
                        .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
                }
            }
            Ok((
                OwnedObjectPath::try_from(COLLECTION_PATH).expect("collection path"),
                OwnedObjectPath::try_from("/").expect("no prompt"),
            ))
        }

        async fn unlock(
            &self,
            objects: Vec<OwnedObjectPath>,
        ) -> (Vec<OwnedObjectPath>, OwnedObjectPath) {
            let mut guard = self.store.lock().expect("store");
            if guard.reject_unlock {
                return (
                    Vec::new(),
                    OwnedObjectPath::try_from("/").expect("no prompt"),
                );
            }
            for path in &objects {
                if path.as_str() == COLLECTION_PATH {
                    guard.collection_locked = false;
                    for item in guard.items.values_mut() {
                        item.locked = false;
                    }
                } else if let Some(item) = guard.items.get_mut(path.as_str()) {
                    item.locked = false;
                }
            }
            (objects, OwnedObjectPath::try_from("/").expect("no prompt"))
        }
    }

    struct MockSession;

    #[zbus::interface(name = "org.freedesktop.Secret.Session")]
    impl MockSession {
        async fn close(&self) {}
    }

    struct MockCollection {
        connection: zbus::Connection,
        store: Arc<Mutex<MockStore>>,
    }

    #[zbus::interface(name = "org.freedesktop.Secret.Collection")]
    impl MockCollection {
        #[zbus(property)]
        async fn locked(&self) -> bool {
            self.store.lock().expect("store").collection_locked
        }

        async fn search_items(&self, attributes: HashMap<String, String>) -> Vec<OwnedObjectPath> {
            let guard = self.store.lock().expect("store");
            if guard.collection_locked && guard.hide_items_when_collection_locked {
                return Vec::new();
            }
            guard
                .items
                .values()
                .filter(|item| {
                    attributes
                        .iter()
                        .all(|(k, v)| item.attributes.get(k) == Some(v))
                })
                .map(|item| item.path.clone())
                .collect()
        }

        async fn create_item(
            &self,
            properties: HashMap<String, OwnedValue>,
            secret: (OwnedObjectPath, Vec<u8>, Vec<u8>, String),
            replace: bool,
        ) -> zbus::fdo::Result<(OwnedObjectPath, OwnedObjectPath)> {
            let attributes = properties
                .get("org.freedesktop.Secret.Item.Attributes")
                .and_then(|value| HashMap::<String, String>::try_from(value.try_clone().ok()?).ok())
                .unwrap_or_default();

            let (item_path, newly_created) = {
                let mut guard = self.store.lock().expect("store");
                let now = guard.clock.fetch_add(1, Ordering::Relaxed) + 1;
                let existing_key = replace.then(|| {
                    guard
                        .items
                        .iter()
                        .find(|(_, item)| item.attributes == attributes)
                        .map(|(k, _)| k.clone())
                });
                if let Some(Some(existing_key)) = existing_key {
                    let entry = guard.items.get_mut(&existing_key).expect("existing item");
                    entry.secret = secret.2;
                    entry.content_type = secret.3;
                    entry.modified = now;
                    entry.locked = false;
                    (entry.path.clone(), false)
                } else {
                    let id = guard.next_item.fetch_add(1, Ordering::Relaxed) + 1;
                    let path = OwnedObjectPath::try_from(format!("{COLLECTION_PATH}/item_{id}"))
                        .expect("item path");
                    let key = path.as_str().to_owned();
                    guard.items.insert(
                        key.clone(),
                        StoredItem {
                            path: path.clone(),
                            attributes,
                            secret: secret.2,
                            content_type: secret.3,
                            modified: now,
                            locked: false,
                        },
                    );
                    (path, true)
                }
            };

            if newly_created {
                self.connection
                    .object_server()
                    .at(
                        item_path.clone(),
                        MockItem {
                            path: item_path.as_str().to_owned(),
                            store: Arc::clone(&self.store),
                        },
                    )
                    .await
                    .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
            }

            Ok((
                item_path,
                OwnedObjectPath::try_from("/").expect("no prompt"),
            ))
        }
    }

    struct MockItem {
        path: String,
        store: Arc<Mutex<MockStore>>,
    }

    #[zbus::interface(name = "org.freedesktop.Secret.Item")]
    impl MockItem {
        #[zbus(property)]
        async fn locked(&self) -> bool {
            self.store
                .lock()
                .expect("store")
                .items
                .get(&self.path)
                .is_some_and(|item| item.locked)
        }

        #[zbus(property)]
        async fn modified(&self) -> u64 {
            self.store
                .lock()
                .expect("store")
                .items
                .get(&self.path)
                .map_or(0, |item| item.modified)
        }

        #[zbus(property)]
        async fn attributes(&self) -> HashMap<String, String> {
            self.store
                .lock()
                .expect("store")
                .items
                .get(&self.path)
                .map(|item| item.attributes.clone())
                .unwrap_or_default()
        }

        async fn get_secret(
            &self,
            session: OwnedObjectPath,
        ) -> zbus::fdo::Result<(OwnedObjectPath, Vec<u8>, Vec<u8>, String)> {
            let guard = self.store.lock().expect("store");
            let Some(item) = guard.items.get(&self.path) else {
                return Err(zbus::fdo::Error::Failed("item deleted".to_owned()));
            };
            Ok((
                session,
                Vec::new(),
                item.secret.clone(),
                item.content_type.clone(),
            ))
        }

        async fn delete(&self) -> OwnedObjectPath {
            self.store.lock().expect("store").items.remove(&self.path);
            OwnedObjectPath::try_from("/").expect("no prompt")
        }
    }

    #[test]
    fn private_bus_handles_unavailable_store_lookup_unlock_replace_and_delete() {
        if std::env::var_os("GDS_REMOTE_KEYRING_TEST").is_none() {
            let root = tempfile::tempdir().expect("bus directory");
            let config = root.path().join("bus.conf");
            let listen = format!("unix:tmpdir={}", root.path().display());
            std::fs::write(
                &config,
                format!(
                    "<busconfig><type>session</type><listen>{listen}</listen><auth>EXTERNAL</auth><policy context=\"default\"><allow send_destination=\"*\"/><allow receive_sender=\"*\"/><allow own=\"*\"/></policy></busconfig>"
                ),
            )
            .expect("private bus config");
            let mut bus = Process::new("dbus-daemon")
                .args(["--nofork", "--print-address=1", "--config-file"])
                .arg(&config)
                .stdout(Stdio::piped())
                .spawn()
                .expect("private dbus-daemon");
            let mut address = String::new();
            BufReader::new(bus.stdout.take().expect("bus stdout"))
                .read_line(&mut address)
                .expect("bus address");

            let result = Process::new(std::env::current_exe().expect("test executable"))
                .args([
                    "--exact",
                    "service::remote::keyring::tests::dbus_integration::private_bus_handles_unavailable_store_lookup_unlock_replace_and_delete",
                    "--nocapture",
                ])
                .env("GDS_REMOTE_KEYRING_TEST", "1")
                .env("DBUS_SESSION_BUS_ADDRESS", address.trim())
                .output()
                .expect("isolated keyring test");

            let _ = bus.kill();
            let _ = bus.wait();
            assert!(
                result.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
            return;
        }

        tokio::runtime::Runtime::new()
            .expect("Tokio")
            .block_on(async {
                let keyring = Keyring::default();
                let sftp_srv = Address::parse("sftp://alice@example.com/srv").expect("sftp");
                let sftp_home = Address::parse("sftp://alice@example.com/home").expect("sftp home");
                let sftp_other = Address::parse("sftp://bob@example.com/srv").expect("bob");
                let smb_share = Address::parse("smb://CORP%5Calice@nas/media").expect("smb");

                // 1. Without any Secret Service daemon on the bus, degrade gracefully.
                assert!(!is_available().await);
                assert!(!has_saved(&sftp_srv).await.expect("has_saved unavailable"));
                assert!(
                    lookup(&sftp_srv)
                        .await
                        .expect("lookup unavailable")
                        .is_none()
                );
                assert!(!keyring.delete(&sftp_srv).await.expect("delete unavailable"));
                assert!(matches!(
                    keyring
                        .store(
                            &sftp_srv,
                            &Credentials {
                                password: "pw".to_owned(),
                                ..Default::default()
                            }
                        )
                        .await,
                    Err(Error::Unavailable)
                ));

                // 2. Start in-process mock org.freedesktop.secrets on the private bus.
                let store_state = Arc::new(Mutex::new(MockStore::default()));
                let server = zbus::Connection::session().await.expect("server bus");
                server
                    .object_server()
                    .at(
                        SERVICE_PATH,
                        MockService {
                            connection: server.clone(),
                            store: Arc::clone(&store_state),
                        },
                    )
                    .await
                    .expect("register service");
                server
                    .request_name(SERVICE_BUS_NAME)
                    .await
                    .expect("own org.freedesktop.secrets");

                assert!(is_available().await);
                // Lookup before any default collection exists must not create one.
                assert!(lookup(&sftp_srv).await.expect("lookup empty").is_none());
                assert!(!store_state.lock().expect("store").has_default);

                // 3. Store SFTP password, verify lookup across folders & isolation.
                keyring
                    .store(
                        &sftp_srv,
                        &Credentials {
                            password: "initial-password".to_owned(),
                            ..Default::default()
                        },
                    )
                    .await
                    .expect("store password");
                assert!(has_saved(&sftp_home).await.expect("has_saved"));
                let fetched = lookup(&sftp_home)
                    .await
                    .expect("lookup password")
                    .expect("saved password");
                assert_eq!(fetched.password, "initial-password");
                assert!(lookup(&sftp_other).await.expect("isolated user").is_none());
                assert!(
                    lookup(&smb_share)
                        .await
                        .expect("isolated protocol")
                        .is_none()
                );

                // 4. Locking the item causes lookup() to unlock it transparently.
                {
                    let mut guard = store_state.lock().expect("store");
                    for item in guard.items.values_mut() {
                        item.locked = true;
                    }
                }
                let unlocked = lookup(&sftp_srv)
                    .await
                    .expect("lookup locked")
                    .expect("unlocked password");
                assert_eq!(unlocked.password, "initial-password");

                // 4b. When the whole collection is locked and SearchItems hides locked collections
                // (KWallet / KeePassXC behavior), has_saved stays passive while lookup unlocks first.
                {
                    let mut guard = store_state.lock().expect("store");
                    guard.collection_locked = true;
                    guard.hide_items_when_collection_locked = true;
                }
                assert!(
                    !has_saved(&sftp_srv)
                        .await
                        .expect("has_saved stays passive when collection locked")
                );
                assert!(
                    store_state.lock().expect("store").collection_locked,
                    "has_saved must not unlock the collection"
                );
                let unlocked_collection = lookup(&sftp_srv)
                    .await
                    .expect("lookup unlocks locked collection")
                    .expect("saved password after collection unlock");
                assert_eq!(unlocked_collection.password, "initial-password");
                assert!(!store_state.lock().expect("store").collection_locked);

                // 4c. Dismissing collection unlock surfaces Error::Dismissed.
                {
                    let mut guard = store_state.lock().expect("store");
                    guard.collection_locked = true;
                    guard.reject_unlock = true;
                }
                assert!(matches!(lookup(&sftp_srv).await, Err(Error::Dismissed)));
                {
                    let mut guard = store_state.lock().expect("store");
                    guard.collection_locked = false;
                    guard.hide_items_when_collection_locked = false;
                    guard.reject_unlock = false;
                }

                // 5. Switching from password to private key replaces the same item in place.
                let canonical_path_before = store_state
                    .lock()
                    .expect("store")
                    .items
                    .keys()
                    .next()
                    .cloned()
                    .expect("initial canonical item");
                keyring
                    .store(
                        &sftp_srv,
                        &Credentials {
                            private_key: Some(PathBuf::from("/home/alice/.ssh/id_ed25519")),
                            key_passphrase: Some("key-secret".to_owned()),
                            ..Default::default()
                        },
                    )
                    .await
                    .expect("store private key");
                {
                    let guard = store_state.lock().expect("store");
                    assert_eq!(guard.items.len(), 1);
                    assert!(
                        guard.items.contains_key(&canonical_path_before),
                        "auth-mode switch must replace the canonical item atomically in place"
                    );
                }
                let key_creds = lookup(&sftp_srv)
                    .await
                    .expect("lookup key")
                    .expect("saved key");
                assert!(key_creds.password.is_empty());
                assert_eq!(
                    key_creds.private_key,
                    Some(PathBuf::from("/home/alice/.ssh/id_ed25519"))
                );
                assert_eq!(key_creds.key_passphrase.as_deref(), Some("key-secret"));

                // 5b. Unencrypted private key (empty passphrase) round-trips with key_passphrase = None.
                keyring
                    .store(
                        &sftp_srv,
                        &Credentials {
                            private_key: Some(PathBuf::from("/home/alice/.ssh/id_ed25519")),
                            key_passphrase: None,
                            ..Default::default()
                        },
                    )
                    .await
                    .expect("store unencrypted key");
                assert_eq!(store_state.lock().expect("store").items.len(), 1);
                let unencrypted_creds = lookup(&sftp_srv)
                    .await
                    .expect("lookup unencrypted key")
                    .expect("saved unencrypted key");
                assert_eq!(
                    unencrypted_creds.private_key,
                    Some(PathBuf::from("/home/alice/.ssh/id_ed25519"))
                );
                assert!(unencrypted_creds.key_passphrase.is_none());

                // 5c. Legacy attribute-tagged items are read and cleaned up upon canonical save,
                // while concurrent cross-mode saves (both serialized via `store` and unserialized
                // cross-process via `platform::store_attrs`) never delete each other's item.
                let legacy_path = OwnedObjectPath::try_from(format!("{COLLECTION_PATH}/legacy_1"))
                    .expect("legacy path");
                {
                    let mut legacy_attrs: HashMap<String, String> =
                        lookup_attributes(&sftp_srv).into_iter().collect();
                    legacy_attrs
                        .insert(ATTR_SECRET_KIND.to_owned(), SECRET_KIND_PASSWORD.to_owned());
                    let mut guard = store_state.lock().expect("store");
                    guard.items.insert(
                        legacy_path.as_str().to_owned(),
                        StoredItem {
                            path: legacy_path.clone(),
                            attributes: legacy_attrs,
                            secret: b"legacy-secret".to_vec(),
                            content_type: "text/plain".to_owned(),
                            modified: 999_999,
                            locked: false,
                        },
                    );
                }
                server
                    .object_server()
                    .at(
                        legacy_path.clone(),
                        MockItem {
                            path: legacy_path.as_str().to_owned(),
                            store: Arc::clone(&store_state),
                        },
                    )
                    .await
                    .expect("register legacy item");

                // Lookup prefers canonical over legacy even if legacy has a newer timestamp.
                let preferred = lookup(&sftp_srv)
                    .await
                    .expect("lookup with legacy present")
                    .expect("canonical item wins");
                assert_eq!(
                    preferred.private_key.as_deref(),
                    Some(Path::new("/home/alice/.ssh/id_ed25519"))
                );

                // Concurrent saves switching across password, key A, and key B via public `store`.
                let pw_update = Credentials {
                    password: "concurrent-pw".to_owned(),
                    ..Default::default()
                };
                let key_a_update = Credentials {
                    private_key: Some(PathBuf::from("/home/alice/.ssh/key_a")),
                    key_passphrase: Some("pass-a".to_owned()),
                    ..Default::default()
                };
                let key_b_update = Credentials {
                    private_key: Some(PathBuf::from("/home/alice/.ssh/key_b")),
                    key_passphrase: None,
                    ..Default::default()
                };
                let (r1, r2, r3) = tokio::join!(
                    keyring.store(&sftp_srv, &pw_update),
                    keyring.store(&sftp_srv, &key_a_update),
                    keyring.store(&sftp_srv, &key_b_update),
                );
                r1.expect("concurrent pw store");
                r2.expect("concurrent key_a store");
                r3.expect("concurrent key_b store");

                {
                    let guard = store_state.lock().expect("store");
                    assert_eq!(
                        guard.items.len(),
                        1,
                        "legacy item must be cleaned up and exactly one canonical item must remain"
                    );
                    assert!(!guard.items.contains_key(legacy_path.as_str()));
                }
                let survived = lookup(&sftp_srv)
                    .await
                    .expect("lookup after concurrent stores")
                    .expect("concurrent updates must never wipe saved credentials");
                assert!(survived.has_secret());

                // Also verify unserialized cross-process concurrent `platform::store_attrs` across
                // distinct auth modes cannot mutually delete the canonical item.
                let base_attrs = lookup_attributes(&sftp_srv);
                let enc_pw = encode_item(&sftp_srv, &pw_update)
                    .expect("encode pw")
                    .expect("pw item");
                let enc_key = encode_item(&sftp_srv, &key_a_update)
                    .expect("encode key")
                    .expect("key item");
                let (p1, p2) = tokio::join!(
                    platform::store_attrs(
                        &base_attrs,
                        enc_pw,
                        LegacyCleanup::RemoveLegacyRemoteItems,
                        None,
                    ),
                    platform::store_attrs(
                        &base_attrs,
                        enc_key,
                        LegacyCleanup::RemoveLegacyRemoteItems,
                        None,
                    ),
                );
                p1.expect("cross-process pw store");
                p2.expect("cross-process key store");
                assert_eq!(store_state.lock().expect("store").items.len(), 1);
                let cross_proc_survived = lookup(&sftp_srv)
                    .await
                    .expect("lookup after cross-process stores")
                    .expect("cross-process concurrent updates must retain credential");
                assert!(cross_proc_survived.has_secret());

                // 6. Store SMB password separately without touching SFTP item.
                keyring
                    .store(
                        &smb_share,
                        &Credentials {
                            password: "smb-password".to_owned(),
                            ..Default::default()
                        },
                    )
                    .await
                    .expect("store smb");
                assert_eq!(store_state.lock().expect("store").items.len(), 2);
                assert_eq!(
                    lookup(&smb_share)
                        .await
                        .expect("lookup smb")
                        .expect("smb creds")
                        .password,
                    "smb-password"
                );

                // 7. Delete SFTP credentials; SMB remains intact; second delete returns false.
                assert!(keyring.delete(&sftp_srv).await.expect("delete sftp"));
                assert!(!keyring.delete(&sftp_srv).await.expect("delete sftp again"));
                assert!(
                    lookup(&sftp_srv)
                        .await
                        .expect("lookup after delete")
                        .is_none()
                );
                assert!(has_saved(&smb_share).await.expect("smb still saved"));

                // 8. Encrypted volume passphrases use an isolated schema and round-trip cleanly.
                let luks_uuid = "1234-5678-luks-uuid";
                assert!(
                    !has_saved_volume_passphrase(luks_uuid)
                        .await
                        .expect("has_saved volume empty")
                );
                keyring
                    .store_volume_passphrase(luks_uuid, "Backup Vault", "vault-passphrase")
                    .await
                    .expect("store volume passphrase");
                assert!(
                    has_saved_volume_passphrase(luks_uuid)
                        .await
                        .expect("has_saved volume")
                );
                assert_eq!(
                    lookup_volume_passphrase(luks_uuid)
                        .await
                        .expect("lookup volume")
                        .as_deref(),
                    Some("vault-passphrase")
                );
                assert!(
                    lookup_volume_passphrase("other-uuid")
                        .await
                        .expect("isolated uuid")
                        .is_none()
                );
                // Replacing updates in place without touching remote credentials.
                keyring
                    .store_volume_passphrase(luks_uuid, "Backup Vault", "rotated-passphrase")
                    .await
                    .expect("replace volume passphrase");
                assert_eq!(
                    lookup_volume_passphrase(luks_uuid)
                        .await
                        .expect("lookup rotated volume")
                        .as_deref(),
                    Some("rotated-passphrase")
                );
                assert!(has_saved(&smb_share).await.expect("smb still intact"));
                assert!(
                    keyring
                        .delete_volume_passphrase(luks_uuid)
                        .await
                        .expect("delete volume passphrase")
                );
                assert!(
                    !keyring
                        .delete_volume_passphrase(luks_uuid)
                        .await
                        .expect("delete volume passphrase again")
                );
                assert!(
                    lookup_volume_passphrase(luks_uuid)
                        .await
                        .expect("lookup deleted volume")
                        .is_none()
                );

                drop(server);
            });
    }
}
