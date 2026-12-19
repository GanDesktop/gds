use super::*;

#[test]
fn remote_identity_preserves_user_port_and_encoded_names() {
    let root = Address::parse("sftp://alice@example.test:2222/team").expect("address");
    let child = root.child("文件 100%\n.txt").expect("child");
    assert!(child.uri().contains("%25"));
    assert!(!child.uri().contains('\n'));
    assert_eq!(child.name(), "文件 100%\n.txt");
    assert_eq!(child.parent(), Some(root.clone()));
    assert_eq!(child.connection_key(), root.connection_key());
    assert_ne!(
        root.connection_key(),
        root.with_username("bob")
            .expect("username")
            .connection_key()
    );
    let restored: Address =
        serde_json::from_str(&serde_json::to_string(&child).expect("encode")).expect("decode");
    assert_eq!(restored, child);
}

#[test]
fn untrusted_addresses_cannot_smuggle_secrets_or_invalid_names() {
    for input in [
        "file:///tmp/test",
        "https://host/path",
        "sftp://alice:secret@host/path",
        "smb://host/share?password=secret",
        "sftp://host/%FF",
        "sftp://host/%00",
        "sftp://host/%xx",
        "smb://host/share%5Coutside",
    ] {
        assert!(Address::parse(input).is_err(), "{input}");
    }
    let root = Address::parse("smb://host/")
        .expect("SMB root")
        .with_username("DOMAIN\\alice")
        .expect("domain username");
    assert_eq!(root.username(), "DOMAIN\\alice");
    assert_eq!(Address::parse(root.uri()).expect("encoded username"), root);
    assert!(root.parent().is_none());
    for name in ["", ".", "..", "../other", "dir/file", "dir\\file"] {
        assert!(root.child(name).is_err(), "{name}");
    }
}

#[test]
fn rename_scope_and_descendant_checks_handle_sftp_and_smb_shares() {
    let sftp_a = Address::parse("sftp://alice@host/srv/dir").expect("sftp_a");
    let sftp_child = Address::parse("sftp://alice@host/srv/dir/sub/file.txt").expect("sftp_child");
    let sftp_sibling = Address::parse("sftp://alice@host/srv/dir2/file.txt").expect("sftp_sibling");
    let sftp_other_user = Address::parse("sftp://bob@host/srv/dir").expect("sftp_other_user");

    assert_eq!(sftp_a.smb_share(), None);
    assert!(sftp_a.same_rename_scope(&sftp_sibling));
    assert!(!sftp_a.same_rename_scope(&sftp_other_user));
    assert!(sftp_a.is_same_or_descendant_of(&sftp_a));
    assert!(sftp_child.is_same_or_descendant_of(&sftp_a));
    assert!(!sftp_sibling.is_same_or_descendant_of(&sftp_a));
    assert!(!sftp_other_user.is_same_or_descendant_of(&sftp_a));

    let smb_root = Address::parse("smb://nas/").expect("smb_root");
    let smb_share_a1 = Address::parse("smb://nas/docs/a.txt").expect("smb_share_a1");
    let smb_share_a2 = Address::parse("smb://nas/docs/sub/b.txt").expect("smb_share_a2");
    let smb_share_b = Address::parse("smb://nas/media/a.txt").expect("smb_share_b");

    assert_eq!(smb_root.smb_share(), None);
    assert_eq!(smb_share_a1.smb_share().as_deref(), Some("docs"));
    assert_eq!(smb_share_b.smb_share().as_deref(), Some("media"));
    assert!(smb_share_a1.same_rename_scope(&smb_share_a2));
    assert!(!smb_share_a1.same_rename_scope(&smb_share_b));
    assert!(!smb_root.same_rename_scope(&smb_share_a1));
}
