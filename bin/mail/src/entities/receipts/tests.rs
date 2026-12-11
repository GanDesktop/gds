use super::*;
use crate::entities::message::Message;
fn receipt(raw: &str) -> Option<Receipt> {
    Message::parse(raw.as_bytes()).unwrap().receipt
}
#[test]
fn multiple_recipient_dsn_preserves_smtp_diagnostics_and_human_explanation() {
    let raw = concat!(
        "Content-Type: multipart/report; report-type=delivery-status; boundary=x\r\nDisposition-Notification-To: trap@example.test\r\n\r\n",
        "--x\r\nContent-Type: text/plain\r\n\r\nServer report for two recipients.\r\n--x\r\nContent-Type: message/delivery-status\r\n\r\n",
        "Reporting-MTA: dns; mx.example.test\r\n\r\nFinal-Recipient: rfc822; bad@example.test\r\nAction: failed\r\nStatus: 5.1.1\r\nDiagnostic-Code: smtp; 550\r\n no such mailbox\r\n\r\n",
        "Final-Recipient: rfc822; ok@example.test\r\nAction: delivered\r\nStatus: 2.0.0\r\n\r\n--x--\r\n"
    );
    let m = Message::parse(raw.as_bytes()).unwrap();
    assert!(m.text.contains("two recipients"));
    assert!(m.attachments.is_empty());
    let Some(Receipt::Report(r)) = m.receipt else {
        panic!()
    };
    assert_eq!(r.kind, Kind::Delivery);
    assert!(!r.incomplete);
    assert_eq!(r.recipients.len(), 2);
    assert!(r.recipients[0].diagnostic.contains("no such mailbox"));
    assert!(r.recipients[0].raw.contains("\n no such mailbox"));
    assert_eq!(r.recipients[1].status, "2.0.0");
}
#[test]
fn requests_are_outer_only_and_never_reciprocate_reports_or_auto_messages() {
    let request = "Disposition-Notification-To: One <One@EXAMPLE.test>, two@example.test, One@example.test\r\n";
    let Some(Receipt::Request(r)) =
        receipt(&format!("{request}Message-ID: <abc@example.test>\r\n\r\na"))
    else {
        panic!()
    };
    assert_eq!(r.destinations, ["One@example.test", "two@example.test"]);
    assert_eq!(r.key, "<abc@example.test>");
    for hdr in [
        "Disposition-Notification-To: different@example.test",
        "Auto-Submitted: auto-generated",
        "Return-Path: <>",
        "List-Id: local.example.test",
        "Disposition-Notification-Options: option=required,test",
        "Content-Type: message/disposition-notification",
    ] {
        assert!(
            matches!(
                receipt(&format!("{request}{hdr}\r\n\r\n")),
                Some(Receipt::Unavailable)
            ),
            "{hdr}"
        );
    }
    assert!(receipt("Content-Type: message/rfc822\r\n\r\nDisposition-Notification-To: x@example.test\r\n\r\nmsg").is_none());
    let broken = receipt(
        "Content-Type: multipart/report; report-type=disposition-notification; boundary=x\r\nDisposition-Notification-To: x@example.test\r\n\r\n--x--",
    );
    assert!(matches!(broken,Some(Receipt::Report(r)) if r.incomplete && r.kind==Kind::Read));
}
#[test]
fn missing_message_id_is_stable_across_moved_copies_with_trace_headers() {
    let request =
        "From: a@example.test\r\nDisposition-Notification-To: b@example.test\r\n\r\nactual message";
    let Some(Receipt::Request(a)) = receipt(request) else {
        panic!()
    };
    let Some(Receipt::Request(b)) = receipt(&format!("Received: elsewhere\r\n{request}")) else {
        panic!()
    };
    let Some(Receipt::Request(c)) = receipt(&format!("{request}!")) else {
        panic!()
    };
    assert_eq!(a.key, b.key);
    assert_ne!(a.key, c.key);
}
