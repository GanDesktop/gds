use super::*;
use crate::{
    entities::{
        message::Message,
        privacy::{Concern, Scope},
    },
    features::render,
};

fn identity(headers: &str) -> Message {
    Message::parse(format!("{headers}\r\n\r\nbody").as_bytes()).unwrap()
}

#[test]
fn sender_checks_identify_ambiguous_addresses_and_mismatched_replies() {
    for (from, issue) in [
        (
            "From: A <a@sender.test>\r\nFrom: B <b@sender.test>",
            Concern::From,
        ),
        ("From: Group: a@sender.test, b@sender.test;", Concern::From),
        (
            "From: a@sender.test\r\nReply-To: other@sender.test",
            Concern::Reply,
        ),
        (
            "From: a@sender.test\r\nSender: other@sender.test",
            Concern::Sender,
        ),
        (
            "From: \"somebody@other.test\" <a@sender.test>",
            Concern::Display,
        ),
    ] {
        let m = identity(from);
        assert!(m.identity.concerns.contains(&issue), "{from}");
    }
    let message =
        identity("From: \"Library\" <Person@SENDER.test>\r\nReply-To: Person@sender.test");
    assert_eq!(
        message.identity.address.as_deref(),
        Some("Person@sender.test")
    );
}

#[test]
fn old_exceptions_can_be_listed_and_removed_per_account() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("privacy.sqlite3");
    let store = Store::open(&path).unwrap();
    let rule = (Scope::Address, "contact@sender.test".to_owned());
    let db = rusqlite::Connection::open(&path).unwrap();
    for account in ["a", "b"] {
        db.execute(
            "INSERT INTO image_rule(account,scope,value) VALUES (?,0,?)",
            [account, &rule.1],
        )
        .unwrap();
    }
    assert!(store.load("a").unwrap().rules.contains(&rule));
    store.remove_rule("a", rule.0, &rule.1).unwrap();
    drop(store);
    let reopened = Store::open(&path).unwrap();
    assert!(reopened.load("a").unwrap().rules.is_empty());
    assert!(reopened.load("b").unwrap().rules.contains(&rule));
}

#[test]
fn privacy_panel_lists_image_origins_without_loading_their_urls() {
    let body=b"Content-Type: text/html\r\n\r\n<img src='https://www.example.test/a'><img src='https://WWW.EXAMPLE.TEST/b'><img src='http://example.test:8000/a'><img src='https://user:secret@other.test/a'><img src='cid:part'><a href='https://link.test/'>Link</a><iframe><img src='https://frame.test/b'></iframe><div style='background-image:url(https://css.test/a)'>Title</div>";
    assert_eq!(
        render::external_origins(body).unwrap(),
        ["http://example.test:8000", "https://www.example.test"]
    );
    let offline = render::document(body).unwrap();
    assert!(!offline.contains("src=\"https://") && !offline.contains("src=\"http://"));
    assert!(!offline.contains("user:secret"));
}
