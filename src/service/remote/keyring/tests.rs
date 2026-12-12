use super::*;
use std::path::Path;

#[test]
fn attribute_encoding_and_decoding_cover_password_key_guest_and_isolation() {
    let sftp_default = Address::parse("sftp://alice@files.example.com/srv/data").expect("sftp");
    let sftp_sub = Address::parse("sftp://alice@files.example.com/home/alice").expect("sftp sub");
    let sftp_port = Address::parse("sftp://alice@files.example.com:2222/srv/data").expect("port");
    let sftp_other_user = Address::parse("sftp://bob@files.example.com/srv/data").expect("bob");
    let smb_domain = Address::parse("smb://CORP%5Calice@nas.local/media/photos").expect("smb");
    let ipv6 = Address::parse("sftp://alice@[2001:db8::1]:2200/").expect("ipv6");

    assert_eq!(
        lookup_attributes(&sftp_default),
        lookup_attributes(&sftp_sub)
    );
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

    let password_creds = Credentials {
        password: "s3cr3t\nline=2%25-密码\r".to_owned(),
        ..Default::default()
    };
    let encoded = encode_item(&sftp_default, &password_creds)
        .expect("encode password")
        .expect("non-empty item");
    assert_eq!(encoded.attributes, expected_attrs);

    let decoded = decode_credentials(encoded.secret.as_bytes()).expect("decode password");
    assert_eq!(decoded.password, "s3cr3t\nline=2%25-密码\r");
    assert!(decoded.private_key.is_none());
    assert!(decoded.key_passphrase.is_none());

    let key_creds = Credentials {
        private_key: Some(PathBuf::from("/home/alice/.ssh/id_ed25519")),
        key_passphrase: Some("pass=phrase\n%100".to_owned()),
        ..Default::default()
    };
    let encoded = encode_item(&sftp_default, &key_creds)
        .expect("encode key")
        .expect("non-empty item");
    assert_eq!(encoded.attributes, expected_attrs);
    let decoded = decode_credentials(encoded.secret.as_bytes()).expect("decode key");
    assert!(decoded.password.is_empty());
    assert_eq!(
        decoded.private_key.as_deref(),
        Some(Path::new("/home/alice/.ssh/id_ed25519"))
    );
    assert_eq!(decoded.key_passphrase.as_deref(), Some("pass=phrase\n%100"));

    let unencrypted_key = Credentials {
        private_key: Some(PathBuf::from("/home/alice/.ssh/id_rsa")),
        key_passphrase: None,
        ..Default::default()
    };
    let encoded = encode_item(&sftp_default, &unencrypted_key)
        .expect("encode key without passphrase")
        .expect("non-empty item");
    assert_eq!(encoded.attributes, expected_attrs);
    let decoded = decode_credentials(encoded.secret.as_bytes()).expect("decode unencrypted key");
    assert_eq!(
        decoded.private_key.as_deref(),
        Some(Path::new("/home/alice/.ssh/id_rsa"))
    );
    assert!(decoded.key_passphrase.is_none());

    assert!(
        encode_item(&sftp_default, &Credentials::default())
            .expect("empty credentials")
            .is_none()
    );
    assert!(!Credentials::default().has_secret());
    assert!(password_creds.has_secret());
    assert!(unencrypted_key.has_secret());

    let relative = Credentials {
        private_key: Some(PathBuf::from(".ssh/id_ed25519")),
        ..Default::default()
    };
    assert!(encode_item(&sftp_default, &relative).is_err());

    assert_eq!(
        volume_lookup_attributes("  1234-5678  ").get(ATTR_VOLUME_UUID),
        Some(&"1234-5678".to_owned())
    );
    assert_eq!(
        volume_item_label("1234-5678", "  Backup  "),
        "GDS Files (LUKS): Backup"
    );
    assert_eq!(
        volume_item_label("1234-5678", "   "),
        "GDS Files (LUKS): 1234-5678"
    );
}
