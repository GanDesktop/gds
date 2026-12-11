use super::*;
use crate::entities::{
    calendar::Invitation,
    outbox::{Final, Recipient},
};
use std::sync::Arc;

#[test]
fn uncertain_smtp_must_be_reconciled_before_changing_participation() -> Result<()> {
    let raw=b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:review\r\nDTSTAMP:20260301T000000Z\r\nDTSTART:20260310T090000Z\r\nSUMMARY:Review\r\nORGANIZER:mailto:lead@example.test\r\nATTENDEE:mailto:reader@example.test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let calendar = Invitation::new(Arc::from(&raw[..]), false, None);
    let items = calendar.events().as_ref().expect("valid iTIP request");
    let meeting = items[0].meeting.as_ref().expect("scheduling fields");
    let tmp = tempfile::tempdir()?;
    let mut db = Store::open(tmp.path(), "sender")?;
    let change = |answer: &'static str| Change {
        owner: "reader",
        event: meeting,
        target: "Office",
        attendee: "reader@example.test",
        response: answer,
        reply: Some(Frozen {
            clouds: vec![],
            subject: answer.into(),
            sender: "reader@example.test".into(),
            recipients: vec![meeting.organizer.clone()],
            message_id: "<test@example.test>".into(),
            mime: b"test".to_vec(),
        }),
        incoming: "reader",
        policy: Policy::Server,
        folder: None,
    };
    let (r, created) = db.apply_meeting(change("accepted"))?;
    assert!(created);
    let id = r.outbox.context("queued reply")?;
    let lease = db.acquire(id)?.context("dispatch lease")?;
    let attempt = db.begin_smtp(&lease)?;
    db.envelope(
        &lease,
        attempt,
        true,
        &[Recipient {
            address: meeting.organizer.clone(),
            state: "ready".into(),
            code: Some(250),
        }],
    )?;
    assert!(db.apply_meeting(change("declined")).is_err());
    db.end_submission(&lease, attempt, Final::Unknown, "socket closed after DATA")?;
    assert!(db.apply_meeting(change("tentative")).is_err());
    assert_eq!(db.ids()?, vec![id]);
    assert_eq!(
        db.meeting("reader", meeting)?
            .context("saved event")?
            .response,
        "accepted"
    );
    Ok(())
}
