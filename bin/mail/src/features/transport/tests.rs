use super::Protocol;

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
