use super::*;
use crate::entities::{
    message::Message,
    receipts::{Kind, Receipt},
};
use mailparse::MailHeaderMap;
fn prompt() -> Prompt {
    Prompt {
        request: Request {
            destinations: vec!["a@example.test".into(), "b@example.test".into()],
            original_recipient: Some("rfc822; alias@example.test".into()),
            message_id: Some("<original@example.test>".into()),
            key: "source".into(),
        },
        key: "mdn:request".into(),
        sender: "local@example.test".into(),
        incoming: "imap".into(),
    }
}
#[test]
fn manual_receipt_has_null_envelope_and_contains_no_original_message_content() {
    let p = prompt();
    let f = p.freeze();
    assert!(f.sender.is_empty());
    assert_eq!(f.recipients, p.request.destinations);
    let m = Message::parse(&f.mime).unwrap();
    let Some(Receipt::Report(r)) = m.receipt else {
        panic!()
    };
    assert_eq!(r.kind, Kind::Read);
    assert!(!r.incomplete);
    assert!(
        r.recipients[0]
            .raw
            .contains("Original-Message-ID: <original@example.test>")
    );
    assert_eq!(
        r.recipients[0].action,
        "manual-action/MDN-sent-manually; displayed"
    );
    assert_eq!(r.recipients[0].recipient, "rfc822; local@example.test");
    let parsed = mailparse::parse_mail(&f.mime).unwrap();
    assert_eq!(parsed.subparts.len(), 2);
    assert!(
        parsed
            .headers
            .get_first_header("Disposition-Notification-To")
            .is_none()
    );
    assert_ne!(f.message_id, "<original@example.test>");
}
#[test]
fn rejection_and_queue_are_exclusive_durable_and_scoped_even_with_two_windows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let mut a = Store::open(path, "acct-a").unwrap();
    let mut b = Store::open(path, "acct-a").unwrap();
    let p = prompt();
    let decide = |db: &mut Store, key, raw| {
        db.decide_receipt(key, raw, "incoming", Policy::Server, None)
            .unwrap()
    };
    decide(&mut a, "declined", None);
    assert!(decide(&mut b, "declined", Some(p.freeze())).is_none());
    assert!(a.ids().unwrap().is_empty());
    let id = decide(&mut b, "approved", Some(p.freeze())).unwrap();
    assert!(decide(&mut a, "approved", None).is_none());
    assert!(decide(&mut a, "approved", Some(p.freeze())).is_none());
    assert_eq!(a.ids().unwrap(), [id]);
    assert_eq!(
        a.receipt("approved").unwrap(),
        Decision::Outbox("queued".into())
    );
    let mut other = Store::open(path, "acct-b").unwrap();
    assert!(decide(&mut other, "second-identity", Some(p.freeze())).is_some());
    assert_eq!(other.ids().unwrap().len(), 1);
    assert_eq!(a.ids().unwrap().len(), 1);
}

/// Run through bin/mail/tests/receipts.py, which creates and observes a private GreenMail.
#[test]
#[ignore = "requires the private loopback fixture in bin/mail/tests/receipts.py"]
fn greenmail_receipt_driver() {
    let path = std::env::var("GDS_MAIL_QA_RECEIPT").unwrap();
    assert_eq!(std::env::var("GDS_MAIL_SMTP_HOST").unwrap(), "127.0.0.1");
    assert_eq!(std::env::var("GDS_MAIL_IMAP_HOST").unwrap(), "127.0.0.1");
    let message = Message::load(std::path::Path::new(&path)).unwrap();
    let Some(Receipt::Request(req)) = message.receipt.as_ref() else {
        panic!("expected read receipt request")
    };
    let account = Account::Environment;
    let (prompt, decision) = Prompt::load(&account, req.clone(), message.headers()).unwrap();
    match std::env::var("GDS_MAIL_QA_CHOICE").unwrap().as_str() {
        "open" => {}
        "expect-pending" => assert_eq!(decision, Decision::Pending),
        "prepare-alias" => {
            let mut book = identities::book(&account).unwrap();
            let alias = identity::Identity {
                id: Uuid::new_v4(),
                ..identity::Identity::primary("Alias <alias@localhost>".into())
            };
            book.save(alias).unwrap();
        }
        "accept" => {
            prompt.decide(&account, true, false).unwrap();
        }
        "decline" => {
            prompt.decide(&account, false, false).unwrap();
        }
        _ => panic!("unknown fixture action"),
    }
}

#[test]
fn international_original_recipient_is_a_decodable_seven_bit_global_part() {
    let mut prompt = prompt();
    prompt.request.original_recipient = Some("utf-8; 读者@example.test".into());
    let frozen = prompt.freeze();
    assert!(frozen.mime.is_ascii());
    let mime = mailparse::parse_mail(&frozen.mime).unwrap();
    assert_eq!(
        mime.subparts[1].ctype.mimetype,
        "message/global-disposition-notification"
    );
    let raw = mime.subparts[1].get_body_raw().unwrap();
    assert!(
        std::str::from_utf8(&raw)
            .unwrap()
            .contains("Original-Recipient: utf-8; 读者@example.test")
    );
    let m = Message::parse(&frozen.mime).unwrap();
    assert!(matches!(m.receipt,Some(Receipt::Report(r)) if !r.incomplete && r.kind==Kind::Read));
}
