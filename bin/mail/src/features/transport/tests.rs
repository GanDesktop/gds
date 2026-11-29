use super::{Inbox, Protocol};

fn frame(validity: u32, count: u32, skipped: u32, messages: &[(u32, &[u8])]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for word in [validity, count, skipped] {
        bytes.extend_from_slice(&word.to_be_bytes());
    }
    for (uid, raw) in messages {
        bytes.extend_from_slice(&uid.to_be_bytes());
        bytes.extend_from_slice(
            &u32::try_from(raw.len())
                .expect("fixture fits a frame")
                .to_be_bytes(),
        );
        bytes.extend_from_slice(raw);
    }
    bytes
}

fn read(bytes: &[u8]) -> anyhow::Result<Inbox> {
    Inbox::decode("account".into(), "Archive".into(), bytes)
}

#[test]
fn reads_server_generation_count_and_exact_raw_bytes() {
    let bytes = frame(77, 431, 1, &[(94, b"\xff\x00\r\n"), (41, b"older")]);
    let result = read(&bytes).expect("valid worker frame");
    assert_eq!(result.account_key, "account");
    assert_eq!(result.folder, "Archive");
    assert_eq!(result.uid_validity, 77);
    assert_eq!(result.mailbox_count, 431);
    assert_eq!(result.skipped, 1);
    assert_eq!(result.messages.len(), 2);
    assert_eq!(result.messages[0].uid, 94);
    assert_eq!(result.messages[0].raw, b"\xff\x00\r\n");
    assert_eq!(result.messages[1].uid, 41);
}

#[test]
fn preserves_the_difference_between_empty_and_skipped_mail() {
    let empty = read(&frame(10, 0, 0, &[])).expect("empty mailbox");
    let skipped = read(&frame(11, 38, 20, &[])).expect("skipped mailbox");
    assert_eq!(empty.mailbox_count, 0);
    assert_eq!(skipped.mailbox_count, 38);
    assert!(empty.messages.is_empty() && skipped.messages.is_empty());
    assert_eq!(skipped.skipped, 20);
}

#[test]
fn rejects_corrupt_or_ambiguous_worker_frames() {
    let mut truncated = frame(1, 1, 0, &[(4, b"raw")]);
    truncated.pop();
    assert!(read(&truncated).is_err());
    assert!(read(&frame(0, 0, 0, &[])).is_err());
    assert!(read(&frame(1, 1, 0, &[(0, b"raw")])).is_err());
    assert!(read(&frame(1, 1, 0, &[(4, b"")])).is_err());
    assert!(read(&frame(1, 2, 0, &[(4, b"raw"), (4, b"duplicate")])).is_err());
    assert!(read(&frame(1, 2, 0, &[(4, b"raw"), (9, b"unsorted")])).is_err());
    assert!(read(&frame(1, 1, 1, &[(4, b"raw")])).is_err());
}

#[test]
fn identities_use_the_canonical_endpoint_and_exact_login() {
    let key = Protocol::Imap
        .identity(" Mail.Example. ", 993, "A:a@b")
        .expect("valid account identity");
    assert_eq!(key, r#"["IMAP","mail.example",993,"A:a@b"]"#);
    assert_eq!(
        key,
        Protocol::Imap
            .identity("mail.example", 993, "A:a@b")
            .expect("valid account identity")
    );
    assert_ne!(
        key,
        Protocol::Imap
            .identity("mail.example", 993, "a:a@b")
            .expect("valid account identity")
    );
    assert_ne!(
        key,
        Protocol::Imap
            .identity("mail.example", 143, "A:a@b")
            .expect("valid account identity")
    );
    assert_ne!(
        key,
        Protocol::Smtp
            .identity("mail.example", 993, "A:a@b")
            .expect("valid account identity")
    );
}
