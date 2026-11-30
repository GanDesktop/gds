use super::*;

fn settings() -> Settings {
    let endpoint = Endpoint {
        host: "127.0.0.1".into(),
        port: 143,
        security: Security::PlainLocal,
        user: "reader@localhost".into(),
    };
    Settings {
        name: "Test".into(),
        from: "Reader <reader@localhost>".into(),
        imap: endpoint.clone(),
        smtp: Endpoint {
            port: 25,
            ..endpoint
        },
        sent_mode: None,
        sent_folder: None,
        ews: None,
        jmap: None,
        oauth: None,
        network: Default::default(),
    }
}

fn netease_settings() -> Settings {
    Settings {
        imap: Endpoint {
            host: "imap.126.com".into(),
            user: "Reader@126.com".into(),
            security: Security::Tls,
            port: 993,
        },
        smtp: Endpoint {
            port: 465,
            ..unused_endpoint()
        },
        ..settings()
    }
}

#[test]
fn netease_submission_uses_the_matching_tls_server_and_mailbox() {
    let mut account = netease_settings();
    assert!(account.complete_netease_smtp());
    assert_eq!(account.smtp.host, "smtp.126.com");
    assert_eq!(account.smtp.user, "Reader@126.com");
    assert!(account.complete_netease_smtp());
}

#[test]
fn netease_code_is_bound_to_both_servers_transport_and_mailbox() {
    let refuses = |edit: fn(&mut Settings)| {
        let mut account = netease_settings();
        edit(&mut account);
        let original = account.smtp.clone();
        assert!(!account.complete_netease_smtp());
        assert_eq!(account.smtp, original);
    };
    refuses(|p| p.smtp.host = "smtp.126.com.example.org".into());
    refuses(|p| p.imap.host = "imap.163.com".into());
    refuses(|p| p.smtp.user = "Other@126.com".into());
    refuses(|p| p.smtp.security = Security::Starttls);
    refuses(|p| p.smtp.port = 2465);
    refuses(|p| p.imap.user = "Reader@example.org".into());
}

#[test]
fn profiles_with_identical_logins_do_not_share_cache_or_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let mut records = Profiles::open(dir.path()).unwrap();
    let first = Profile {
        id: Uuid::new_v4(),
        revision: 0,
        enabled: true,
        settings: settings(),
        credential: Uuid::new_v4(),
    };
    let second = Profile {
        id: Uuid::new_v4(),
        credential: Uuid::new_v4(),
        ..first.clone()
    };
    records.save(&first).unwrap();
    records.save(&second).unwrap();
    assert_ne!(first.storage_key(true), second.storage_key(true));
    assert_eq!(records.active().unwrap(), Some(first.id));
    records.select(second.id).unwrap();
    let saved = records.list().unwrap().pop().unwrap();
    records
        .save(&Profile {
            enabled: false,
            ..saved.clone()
        })
        .unwrap();
    assert_eq!(records.active().unwrap(), None);
    assert!(records.select(second.id).is_err());
    assert!(records.save(&saved).is_err());
    assert!(records.remove(second.id, saved.revision).is_err());
    records.remove(second.id, saved.revision + 1).unwrap();
    let remaining = Profiles::open(dir.path()).unwrap().list().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, first.id);
    let mut invalid = settings();
    invalid.imap.host = "example.org".into();
    assert!(invalid.normalize().is_err());
    let _ = Security::Starttls.wire();
}

#[test]
fn crashed_or_stale_password_replacements_can_be_collected_without_deleting_the_active_item() {
    let dir = tempfile::tempdir().unwrap();
    let registry = Profiles::open(dir.path()).unwrap();
    let profile = Profile {
        id: Uuid::new_v4(),
        revision: 0,
        enabled: true,
        settings: settings(),
        credential: Uuid::new_v4(),
    };
    registry.stage_credential(&profile).unwrap();
    drop(registry);
    let mut registry = Profiles::open(dir.path()).unwrap();
    assert_eq!(
        registry.retired().unwrap(),
        [(profile.id.to_string(), profile.credential.to_string())]
    );
    registry.save(&profile).unwrap();
    assert!(registry.retired().unwrap().is_empty());
    let saved = registry.get(profile.id).unwrap();
    let replacement = Profile {
        credential: Uuid::new_v4(),
        ..saved.clone()
    };
    registry.stage_credential(&replacement).unwrap();
    registry.save(&replacement).unwrap();
    let stale = Profile {
        credential: Uuid::new_v4(),
        ..saved
    };
    registry.stage_credential(&stale).unwrap();
    assert!(registry.save(&stale).is_err());
    let retired: std::collections::HashSet<_> = registry
        .retired()
        .unwrap()
        .into_iter()
        .map(|(_, key)| key)
        .collect();
    assert_eq!(
        retired,
        [profile.credential.to_string(), stale.credential.to_string()].into()
    );
    assert_eq!(
        registry.get(profile.id).unwrap().credential,
        replacement.credential
    );
}

#[test]
fn ews_secret_scope_tracks_exact_service_login_and_mailbox_but_not_operation_switches() {
    let mut cfg = settings();
    let e = ews::Ews {
        url: "https://exchange.example/EWS/Exchange.asmx".into(),
        user: r"DOMAIN\reader".into(),
        mailbox: Some("support@example.org".into()),
        write: false,
        send: false,
    };
    cfg.ews = Some(e.clone());
    cfg.normalize().unwrap();
    let mut edit = cfg.clone();
    edit.ews.as_mut().unwrap().send = true;
    assert!(cfg.same_ews_destination(&edit));
    edit.ews.as_mut().unwrap().url.push_str("/different");
    assert!(!cfg.same_ews_destination(&edit));
    let mut edit = cfg.clone();
    edit.ews.as_mut().unwrap().mailbox = None;
    assert!(!cfg.same_ews_destination(&edit));
    for u in [
        "http://exchange.example/EWS/Exchange.asmx",
        "https://someone:secret@exchange.example/EWS/Exchange.asmx",
        "https://exchange.example/EWS/Exchange.asmx?mailbox=x",
    ] {
        assert!(
            ews::Ews {
                url: u.into(),
                ..e.clone()
            }
            .endpoint()
            .is_err()
        );
    }
}
