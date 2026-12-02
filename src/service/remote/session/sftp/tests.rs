use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

const SAMPLE_ED25519_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";
const ALT_ED25519_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILagOJFgwaMNhBWQINinKOXmqS4Gh5NgxgriXwdOoINJ";
const SAMPLE_ECDSA_KEY: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBMxBTpMIGvo7CnordO7wP0QQRqpBwUjOLl4eMhfucfE1sjTYyK5wmTl1UqoSDS1PtRVTBdl+0+9pquFb46U7fwg=";
const SAMPLE_RSA_KEY: &str = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAACAQC0Xtz3tSNgbUQAXem4d+d6hMx7S8Nwm/DOO2AWyWCru+n/+jQ7wz2b5+3oG2+7GbWZNGj8HCc6wJSA3jUsgv1N6PImIWclD14qvoqY3Dea1J0CJgXnnM1xKzBz9C6pDHGvdtySg+yzEO41Xt4u7HFn4Zx5SGuI2NBsF5mtMLZXSi33jCIWVIkrJVd7sZaY8jiqeVZBB/UvkLPWewGVuSXZHT84pNw4+S0Rh6P6zdNutK+JbeuO+5Bav4h9iw4t2sdRkEiWg/AdMoSKmo97Gigq2mKdW12ivnXxz3VfxrCgYJj9WwaUUWSfnAju5SiNly0cTEAN4dJ7yB0mfLKope1kRhPsNaOuUmMUqlu/hBDM/luOCzNjyVJ+0LLB7SV5vOiV7xkVd4KbEGKou8eeCR3yjFazUe/D1pjYPssPL8cJhTSuMc+/UC9zD8yeEZhB9V+vW4NMUR+lh5+XeOzenl65lWYd/nBZXLBbpUMf1AOfbz65xluwCxr2D2lj46iApSIpvE63i3LzFkbGl9GdUiuZJLMFJzOWdhGGc97cB5OVyf8umZLqMHjaImxHEHrnPh1MOVpv87HYJtSBEsN4/omINCMZrk++CRYAIRKRpPKFWV7NQHcvw3m7XLR3KaTYe+0/MINIZwGdou9fLUU3zSd521vDjA/weasH0CyDHq7sZw==";
// OpenSSH HMAC-SHA1 hashed entry for `example.com` on port 22.
const EXAMPLE_COM_HASH: &str = "|1|O33ESRMWPVkMYIwJ1Uw+n877jTo=|nuuC5vEqXlEZ/8BXQR7m619W6Ak=";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn known_hosts_lookup_and_record_run_through_scope() {
    let scope = Scope::with_handle(tokio::runtime::Handle::current(), false);
    let dir = tempfile::tempdir().expect("tempdir");
    let known_hosts = dir.path().join("known_hosts");
    std::fs::write(
        &known_hosts,
        format!("other.example {SAMPLE_ED25519_KEY}\nexample.test ssh-ed25519 old\n"),
    )
    .expect("seed known_hosts");

    let key = keys::PublicKey::from_openssh(SAMPLE_ED25519_KEY).expect("parse sample key");
    let (tx, _rx) = mpsc::channel(1);
    let verifier = Verifier {
        scope: scope.clone(),
        cancel: scope.token().child_token(),
        host: "example.test".into(),
        port: 22,
        known_hosts: known_hosts.clone(),
        challenges: tx.clone(),
    };
    verifier
        .record_known_host(&key)
        .await
        .expect("record default port key");

    let custom_port = Verifier {
        scope: scope.clone(),
        cancel: scope.token().child_token(),
        host: "example.test".into(),
        port: 2222,
        known_hosts: known_hosts.clone(),
        challenges: tx,
    };
    custom_port
        .record_known_host(&key)
        .await
        .expect("record custom port key");

    let content = std::fs::read_to_string(&known_hosts).expect("read known_hosts");
    assert!(content.contains("other.example"));
    assert!(!content.contains("old"));
    assert!(content.contains(&format!("example.test {SAMPLE_ED25519_KEY}")));
    assert!(content.contains(&format!("[example.test]:2222 {SAMPLE_ED25519_KEY}")));
    assert!(!content.starts_with('\n'));
    assert!(content.ends_with('\n'));
    assert!(!content.ends_with("\n\n"));

    let lookup_path = known_hosts.clone();
    let known = scope
        .spawn_blocking_named("Test read known_hosts", move || {
            keys::known_hosts::known_host_keys_path("example.test", 22, &lookup_path)
        })
        .await
        .expect("scope join lookup")
        .expect("parse known_hosts");
    assert_eq!(known.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_scope_refuses_to_write_known_hosts() {
    let scope = Scope::with_handle(tokio::runtime::Handle::current(), false);
    let dir = tempfile::tempdir().expect("tempdir");
    let known_hosts = dir.path().join("known_hosts");
    let key = keys::PublicKey::from_openssh(SAMPLE_ED25519_KEY).expect("parse sample key");
    let (tx, _rx) = mpsc::channel(1);
    let verifier = Verifier {
        scope: scope.clone(),
        cancel: scope.token().child_token(),
        host: "cancelled.example".into(),
        port: 22,
        known_hosts: known_hosts.clone(),
        challenges: tx,
    };

    scope.cancel();
    let err = verifier
        .record_known_host(&key)
        .await
        .expect_err("cancelled scope must refuse known_hosts write");
    assert!(matches!(
        err.downcast_ref::<Error>(),
        Some(Error::Cancelled)
    ));
    assert!(
        !known_hosts.exists(),
        "known_hosts must not be created after cancellation"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropped_handshake_guard_prevents_detached_known_hosts_write() {
    let scope = Scope::with_handle(tokio::runtime::Handle::current(), false);
    let dir = tempfile::tempdir().expect("tempdir");
    let known_hosts = dir.path().join("known_hosts");
    let key = keys::PublicKey::from_openssh(SAMPLE_ED25519_KEY).expect("parse sample key");
    let (tx, _rx) = mpsc::channel(1);
    let handshake_cancel = scope.token().child_token();
    let guard = HandshakeGuard::new(handshake_cancel.clone());
    let verifier = Verifier {
        scope: scope.clone(),
        cancel: handshake_cancel,
        host: "aborted.example".into(),
        port: 22,
        known_hosts: known_hosts.clone(),
        challenges: tx,
    };

    // Dropping the guard cancels the child handshake token even while the parent scope stays open.
    drop(guard);
    assert!(!scope.token().is_cancelled());
    let err = verifier
        .record_known_host(&key)
        .await
        .expect_err("aborted handshake must refuse known_hosts write");
    assert!(matches!(
        err.downcast_ref::<Error>(),
        Some(Error::Cancelled)
    ));
    assert!(
        !known_hosts.exists(),
        "known_hosts must not be written after handshake abort"
    );
}

#[tokio::test]
async fn close_releases_ssh_lock_before_disconnect_and_preserves_both_errors() {
    // 1. Even when SFTP close fails, SSH disconnect still executes and both errors are preserved.
    let slot = Mutex::new(Some("ssh-handle"));
    let ssh_disconnected = AtomicBool::new(false);
    let err = close_sftp_and_ssh(
        &slot,
        || async {
            Err(Error::protocol(
                "SFTP disconnect",
                anyhow::anyhow!("sftp boom"),
            ))
        },
        |handle| {
            let slot_ref = &slot;
            let flag = &ssh_disconnected;
            async move {
                assert_eq!(handle, "ssh-handle");
                // The synchronous mutex must NOT be held across `.await`.
                assert!(
                    slot_ref.try_lock().is_ok(),
                    "SSH handle mutex must be released before async disconnect"
                );
                flag.store(true, Ordering::SeqCst);
                Err(Error::protocol(
                    "SSH disconnect",
                    anyhow::anyhow!("ssh boom"),
                ))
            }
        },
    )
    .await
    .expect_err("both close failures must surface");
    assert!(ssh_disconnected.load(Ordering::SeqCst));
    let message = err.to_string();
    assert!(
        message.contains("sftp boom"),
        "missing sftp error: {message}"
    );
    assert!(message.contains("ssh boom"), "missing ssh error: {message}");

    // 2. Second close is idempotent for the already-taken SSH handle.
    let second_called = AtomicBool::new(false);
    close_sftp_and_ssh(
        &slot,
        || async { Ok(()) },
        |_handle| {
            let flag = &second_called;
            async move {
                flag.store(true, Ordering::SeqCst);
                Ok(())
            }
        },
    )
    .await
    .expect("idempotent second close succeeds");
    assert!(!second_called.load(Ordering::SeqCst));
}

#[test]
fn known_hosts_empty_file_has_no_leading_blank_line() {
    let dir = tempfile::tempdir().expect("tempdir");
    let missing = dir.path().join("missing_known_hosts");
    Verifier::write_known_host(
        &missing,
        "example.test",
        22,
        "ssh-ed25519",
        SAMPLE_ED25519_KEY,
    )
    .expect("create known_hosts");
    let created = std::fs::read_to_string(&missing).expect("read created");
    assert_eq!(created, format!("example.test {SAMPLE_ED25519_KEY}\n"));

    let blank = dir.path().join("blank_known_hosts");
    std::fs::write(&blank, "\n\n").expect("seed blank known_hosts");
    Verifier::write_known_host(
        &blank,
        "example.test",
        22,
        "ssh-ed25519",
        SAMPLE_ED25519_KEY,
    )
    .expect("replace blank known_hosts");
    let replaced = std::fs::read_to_string(&blank).expect("read replaced");
    assert_eq!(replaced, format!("example.test {SAMPLE_ED25519_KEY}\n"));
}

#[test]
fn known_hosts_rotates_hashed_entry_only_for_matching_algorithm() {
    let dir = tempfile::tempdir().expect("tempdir");
    let known_hosts = dir.path().join("known_hosts");
    std::fs::write(
        &known_hosts,
        format!("{EXAMPLE_COM_HASH} {ALT_ED25519_KEY}\n{EXAMPLE_COM_HASH} {SAMPLE_ECDSA_KEY}\n"),
    )
    .expect("seed hashed known_hosts");

    Verifier::write_known_host(
        &known_hosts,
        "example.com",
        22,
        "ssh-ed25519",
        SAMPLE_ED25519_KEY,
    )
    .expect("rotate hashed ed25519 key");

    let content = std::fs::read_to_string(&known_hosts).expect("read known_hosts");
    assert!(!content.contains(ALT_ED25519_KEY));
    assert!(content.contains(&format!("{EXAMPLE_COM_HASH} {SAMPLE_ECDSA_KEY}")));
    assert!(content.contains(&format!("example.com {SAMPLE_ED25519_KEY}")));
    assert!(!content.starts_with('\n'));
    assert!(content.ends_with('\n'));
    assert!(!content.ends_with("\n\n"));

    let known = keys::known_hosts::known_host_keys_path("example.com", 22, &known_hosts)
        .expect("parse rotated known_hosts");
    assert_eq!(known.len(), 2);
    assert!(known.iter().any(|(_, key)| {
        key == &keys::PublicKey::from_openssh(SAMPLE_ECDSA_KEY).expect("ecdsa")
    }));
    assert!(known.iter().any(|(_, key)| {
        key == &keys::PublicKey::from_openssh(SAMPLE_ED25519_KEY).expect("ed25519")
    }));
}

#[test]
fn known_hosts_rotates_comma_separated_hosts_preserving_other_hosts_and_algorithms() {
    let dir = tempfile::tempdir().expect("tempdir");
    let known_hosts = dir.path().join("known_hosts");
    std::fs::write(
        &known_hosts,
        format!(
            "# comment\n\
             example.com,alias.example {ALT_ED25519_KEY} host-comment\n\
             [example.com]:2222,other.example {ALT_ED25519_KEY}\n\
             example.com {SAMPLE_RSA_KEY}\n\
             @revoked example.com {ALT_ED25519_KEY}\n"
        ),
    )
    .expect("seed comma-separated known_hosts");

    Verifier::write_known_host(
        &known_hosts,
        "example.com",
        22,
        "ssh-ed25519",
        SAMPLE_ED25519_KEY,
    )
    .expect("rotate default port ed25519");

    let content = std::fs::read_to_string(&known_hosts).expect("read known_hosts");
    assert!(content.contains("# comment\n"));
    assert!(content.contains(&format!("alias.example {ALT_ED25519_KEY} host-comment\n")));
    assert!(content.contains(&format!(
        "[example.com]:2222,other.example {ALT_ED25519_KEY}\n"
    )));
    assert!(content.contains(&format!("example.com {SAMPLE_RSA_KEY}\n")));
    assert!(content.contains(&format!("@revoked example.com {ALT_ED25519_KEY}\n")));
    assert!(content.ends_with(&format!("example.com {SAMPLE_ED25519_KEY}\n")));
    assert!(!content.contains("example.com,alias.example"));

    Verifier::write_known_host(
        &known_hosts,
        "example.com",
        2222,
        "ssh-ed25519",
        SAMPLE_ED25519_KEY,
    )
    .expect("rotate custom port ed25519");
    let updated = std::fs::read_to_string(&known_hosts).expect("read updated known_hosts");
    assert!(updated.contains(&format!("other.example {ALT_ED25519_KEY}\n")));
    assert!(!updated.contains("[example.com]:2222,other.example"));
    assert!(updated.ends_with(&format!("[example.com]:2222 {SAMPLE_ED25519_KEY}\n")));
}

#[tokio::test]
async fn ssh_config_sets_keepalive_and_connect_timeout_maps_errors() {
    let config = client_config();
    assert!(config.nodelay);
    assert_eq!(config.inactivity_timeout, Some(Duration::from_secs(60)));
    assert_eq!(config.keepalive_interval, Some(Duration::from_secs(15)));
    assert_eq!(config.keepalive_max, 3);

    let timed_out = connect_with_timeout(
        Duration::from_millis(10),
        &CancellationToken::new(),
        std::future::pending::<Result<(), anyhow::Error>>(),
    )
    .await;
    assert!(matches!(
        timed_out,
        Err(Error::Protocol {
            operation: "SSH connection timeout",
            ..
        })
    ));

    let failed = connect_with_timeout(Duration::from_secs(1), &CancellationToken::new(), async {
        Err::<(), _>(anyhow::anyhow!("refused"))
    })
    .await;
    assert!(matches!(
        failed,
        Err(Error::Protocol {
            operation: "SSH connection",
            ..
        })
    ));

    let cancel = CancellationToken::new();
    cancel.cancel();
    let cancelled = connect_with_timeout(
        Duration::from_secs(5),
        &cancel,
        std::future::pending::<Result<(), anyhow::Error>>(),
    )
    .await;
    assert!(matches!(cancelled, Err(Error::Cancelled)));
}

#[cfg(unix)]
#[test]
fn agent_error_falls_back_only_when_password_is_present() {
    let err = || Error::protocol("SSH agent", anyhow::anyhow!("stale socket"));
    assert!(matches!(resolve_agent_outcome(Err(err()), true), Ok(false)));
    assert!(matches!(
        resolve_agent_outcome(Err(err()), false),
        Err(Error::Protocol {
            operation: "SSH agent",
            ..
        })
    ));
    assert!(matches!(resolve_agent_outcome(Ok(false), false), Ok(false)));
    assert!(matches!(resolve_agent_outcome(Ok(true), false), Ok(true)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn load_secret_key_missing_file_reports_protocol_error_through_scope() {
    let scope = Scope::with_handle(tokio::runtime::Handle::current(), false);
    let dir = tempfile::tempdir().expect("tempdir");
    let missing = dir.path().join("id_missing");
    let result = scope
        .spawn_blocking_named("Test load secret key", move || {
            keys::load_secret_key(missing, None)
        })
        .await
        .map_err(|e| map_task_error("SSH key", e))
        .and_then(|res| res.map_err(|e| Error::protocol("SSH key", e)));
    assert!(matches!(
        result,
        Err(Error::Protocol {
            operation: "SSH key",
            ..
        })
    ));
}
