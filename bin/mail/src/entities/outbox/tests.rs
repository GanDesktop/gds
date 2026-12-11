use super::*;
use tempfile::tempdir;

pub(super) fn frozen() -> Frozen {
    Frozen {
        clouds: vec![],
        subject: "中文".into(),
        sender: "me@example.test".into(),
        recipients: vec!["one@local".into(), "hidden@local".into()],
        message_id: "<stable@local>".into(),
        mime: b"From: me@example.test\r\nMessage-ID: <stable@local>\r\n\r\nimmutable bytes\r\n"
            .to_vec(),
    }
}
fn recipient(address: &str, state: &str, code: i64) -> Recipient {
    Recipient {
        address: address.into(),
        state: state.into(),
        code: Some(code),
    }
}

#[test]
fn immutable_account_scoped_snapshot_and_dispatch_dedup_survive_restart() {
    let dir = tempdir().unwrap();
    let mut a = Store::open(dir.path(), "smtp-a").unwrap();
    let id = a
        .enqueue(
            frozen(),
            Some("draft/version"),
            Some("imap-a"),
            Policy::Server,
            Some("Sent"),
        )
        .unwrap();
    let mut changed = frozen();
    changed.mime = b"different".to_vec();
    assert_eq!(
        id,
        a.enqueue(
            changed,
            Some("draft/version"),
            Some("imap-a"),
            Policy::Server,
            Some("Sent")
        )
        .unwrap()
    );
    drop(a);
    let a = Store::open(dir.path(), "smtp-a").unwrap();
    assert_eq!(a.payload(id).unwrap().mime, frozen().mime);
    assert_eq!(
        a.payload(id).unwrap().recipients,
        ["one@local", "hidden@local"]
    );
    let b = Store::open(dir.path(), "smtp-b").unwrap();
    assert!(b.ids().unwrap().is_empty());
    assert!(b.item(id).is_err());
}
#[test]
fn only_one_process_can_dispatch_and_post_data_crash_is_never_automatically_retried() {
    let dir = tempdir().unwrap();
    let mut a = Store::open(dir.path(), "a").unwrap();
    let mut b = Store::open(dir.path(), "a").unwrap();
    let id = a
        .enqueue(frozen(), None, None, Policy::Unconfigured, None)
        .unwrap();
    let lease = a.acquire(id).unwrap().unwrap();
    a.begin_smtp(&lease).unwrap();
    assert!(b.acquire(id).unwrap().is_none());
    drop(lease);
    let lease = b.acquire(id).unwrap().unwrap();
    assert_eq!(b.item(id).unwrap().delivery, "queued");
    let n = b.begin_smtp(&lease).unwrap();
    b.envelope(
        &lease,
        n,
        true,
        &[
            recipient("one@local", "ready", 250),
            recipient("hidden@local", "rejected", 550),
        ],
    )
    .unwrap();
    // A concurrent fork keeps the same open file description alive until exec.
    let inherited = lease.file.try_clone().unwrap();
    drop(lease);
    drop(b);
    let lease = a.acquire(id).unwrap().unwrap();
    drop(inherited);
    let row = a.item(id).unwrap();
    assert_eq!(row.delivery, "unknown");
    assert_eq!(row.recipients[0].state, "unknown");
    assert_eq!(row.recipients[1].code, Some(550));
    assert!(a.begin_smtp(&lease).is_err());
    assert!(a.retry_recipients(&lease, true).is_err());
    assert_eq!(a.attempts(id).unwrap()[0].result, "unknown");
}
#[test]
fn acknowledged_delivery_and_partial_retries_never_repeat_accepted_addresses_or_archives() {
    let dir = tempdir().unwrap();
    let mut s = Store::open(dir.path(), "a").unwrap();
    let id = s
        .enqueue(frozen(), None, Some("imap"), Policy::Append, Some("Sent"))
        .unwrap();
    let lease = s.acquire(id).unwrap().unwrap();
    let n = s.begin_smtp(&lease).unwrap();
    s.envelope(
        &lease,
        n,
        true,
        &[
            recipient("one@local", "ready", 250),
            recipient("hidden@local", "rejected", 550),
        ],
    )
    .unwrap();
    s.end_submission(&lease, n, Final::Accepted(250), "2.0.0 Accepted")
        .unwrap();
    let item = s.item(id).unwrap();
    assert_eq!((&*item.delivery, &*item.archive), ("partial", "pending"));
    assert!(s.begin_smtp(&lease).is_err());
    let attempt = s.begin_archive(&lease).unwrap();
    s.allow_append(&lease, "Sent").unwrap();
    s.archive_result(
        &lease,
        attempt,
        "complete",
        Some("Sent"),
        "APPEND acknowledged",
    )
    .unwrap();
    s.retry_recipients(&lease, true).unwrap();
    assert_eq!(s.payload(id).unwrap().recipients, ["hidden@local"]);
    let n = s.begin_smtp(&lease).unwrap();
    s.envelope(&lease, n, true, &[recipient("hidden@local", "ready", 250)])
        .unwrap();
    s.end_submission(&lease, n, Final::Accepted(250), "accepted")
        .unwrap();
    let item = s.item(id).unwrap();
    assert_eq!((&*item.delivery, &*item.archive), ("accepted", "complete"));
    assert!(s.allow_append(&lease, "Sent").is_err());
}
#[test]
fn archive_interruption_allows_lookup_only_and_server_copy_never_allows_append() {
    let dir = tempdir().unwrap();
    let mut s = Store::open(dir.path(), "a").unwrap();
    let id = s
        .enqueue(frozen(), None, None, Policy::Append, Some("Sent"))
        .unwrap();
    let lease = s.acquire(id).unwrap().unwrap();
    let n = s.begin_smtp(&lease).unwrap();
    s.envelope(
        &lease,
        n,
        true,
        &[
            recipient("one@local", "ready", 250),
            recipient("hidden@local", "ready", 250),
        ],
    )
    .unwrap();
    s.end_submission(&lease, n, Final::Accepted(250), "accepted")
        .unwrap();
    let _attempt = s.begin_archive(&lease).unwrap();
    s.allow_append(&lease, "Sent").unwrap();
    drop(lease);
    let lease = s.acquire(id).unwrap().unwrap();
    assert_eq!(s.item(id).unwrap().archive, "unknown");
    assert!(s.allow_append(&lease, "Sent").is_err());
    let attempt = s.begin_archive(&lease).unwrap();
    s.archive_result(
        &lease,
        attempt,
        "complete",
        Some("Sent"),
        "Message-ID matched",
    )
    .unwrap();
    let other = s
        .enqueue(frozen(), None, None, Policy::Server, None)
        .unwrap();
    let l = s.acquire(other).unwrap().unwrap();
    assert!(s.allow_append(&l, "Sent").is_err());
}

#[test]
fn interrupted_after_envelope_but_before_data_is_safe_to_retry() {
    let dir = tempdir().unwrap();
    let mut s = Store::open(dir.path(), "a").unwrap();
    let id = s
        .enqueue(frozen(), None, None, Policy::Unconfigured, None)
        .unwrap();
    let lease = s.acquire(id).unwrap().unwrap();
    let attempt = s.begin_smtp(&lease).unwrap();
    s.envelope(
        &lease,
        attempt,
        false,
        &[
            recipient("one@local", "ready", 251),
            recipient("hidden@local", "rejected", 550),
        ],
    )
    .unwrap();
    drop(lease);
    let _lease = s.acquire(id).unwrap().unwrap();
    assert_eq!(s.item(id).unwrap().delivery, "queued");
    assert_eq!(s.payload(id).unwrap().recipients, ["one@local"]);
    assert_eq!(s.attempts(id).unwrap()[0].envelope[0].code, Some(251));
}

#[test]
fn explicit_gmail_attempts_keep_the_original_recipients_and_cannot_fall_back_to_smtp() {
    let dir = tempdir().unwrap();
    let mut db = Store::open(dir.path(), "google").unwrap();
    let id = db
        .enqueue(frozen(), None, Some("in"), Policy::Server, None)
        .unwrap();
    let lease = db.acquire(id).unwrap().unwrap();
    let smtp = db.begin_smtp(&lease).unwrap();
    db.postpone(&lease, smtp, "SMTP connection failed before DATA")
        .unwrap();
    assert!(db.item(id).unwrap().can_submit_via_gmail());

    let google = db.begin_gmail(&lease).unwrap();
    let recipients = [
        recipient("one@local", "ready", 0),
        recipient("hidden@local", "ready", 0),
    ];
    db.envelope(&lease, google, true, &recipients).unwrap();
    db.end_submission(&lease, google, Final::Deferred(429), "Rate limited")
        .unwrap();
    assert!(db.item(id).unwrap().can_submit_via_gmail());
    assert!(db.begin_smtp(&lease).is_err());

    let again = db.begin_gmail(&lease).unwrap();
    assert_eq!(
        db.payload(id).unwrap().recipients,
        ["one@local", "hidden@local"]
    );
    db.envelope(&lease, again, true, &recipients).unwrap();
    drop(lease);
    let lease = db.acquire(id).unwrap().unwrap();
    let row = db.item(id).unwrap();
    assert_eq!(row.delivery, "unknown");
    assert!(row.gmail_submission);
    assert!(!row.can_submit_via_gmail());
    assert!(db.begin_gmail(&lease).is_err());
    assert!(db.begin_smtp(&lease).is_err());
    let attempts = db.attempts(id).unwrap();
    assert_eq!(attempts[0].operation, "gmail_api");
    assert_eq!(attempts[0].result, "unknown");
    assert_eq!(attempts[1].recipients[0].code, Some(429));
    assert_eq!(attempts[2].operation, "smtp");
}

#[test]
fn explicit_gmail_excludes_partial_or_client_archived_mail_and_restored_holds() {
    let dir = tempdir().unwrap();
    let mut db = Store::open(dir.path(), "google").unwrap();
    for policy in [Policy::Append, Policy::Unconfigured] {
        let id = db
            .enqueue(frozen(), None, Some("in"), policy, None)
            .unwrap();
        let lease = db.acquire(id).unwrap().unwrap();
        assert!(db.begin_gmail(&lease).is_err());
    }
    let id = db
        .enqueue(frozen(), None, Some("in"), Policy::Server, None)
        .unwrap();
    let lease = db.acquire(id).unwrap().unwrap();
    let mut source = db.item(id).unwrap();
    source.restore_review = true;
    assert!(!source.can_submit_via_gmail());
    let smtp = db.begin_smtp(&lease).unwrap();
    db.envelope(
        &lease,
        smtp,
        true,
        &[
            recipient("one@local", "ready", 250),
            recipient("hidden@local", "deferred", 450),
        ],
    )
    .unwrap();
    db.end_submission(&lease, smtp, Final::Accepted(250), "Accepted")
        .unwrap();
    db.retry_recipients(&lease, false).unwrap();
    assert_eq!(db.payload(id).unwrap().recipients, ["hidden@local"]);
    assert!(db.begin_gmail(&lease).is_err());
}

#[test]
fn explicit_gmail_before_post_remains_queued_only_for_another_explicit_gmail_attempt() {
    let dir = tempdir().unwrap();
    let mut db = Store::open(dir.path(), "google").unwrap();
    let id = db
        .enqueue(frozen(), None, Some("in"), Policy::Server, None)
        .unwrap();
    let lease = db.acquire(id).unwrap().unwrap();
    db.begin_gmail(&lease).unwrap();
    drop(lease);
    let lease = db.acquire(id).unwrap().unwrap();
    assert!(db.begin_smtp(&lease).is_err());
    assert_eq!(db.attempts(id).unwrap()[0].result, "queued");
    let attempt = db.begin_gmail(&lease).unwrap();
    let recipients = [
        recipient("one@local", "ready", 0),
        recipient("hidden@local", "ready", 0),
    ];
    db.envelope(&lease, attempt, true, &recipients).unwrap();
    db.end_submission(&lease, attempt, Final::Accepted(200), "Gmail ID 0123")
        .unwrap();
    let accepted = db.item(id).unwrap();
    assert_eq!(
        (accepted.delivery.as_str(), accepted.archive.as_str()),
        ("accepted", "pending")
    );
    assert!(!accepted.can_submit_via_gmail());
    assert!(db.begin_smtp(&lease).is_err());
}

#[test]
fn gmail_resource_receipt_is_atomic_account_scoped_and_never_replaced_by_history_text() {
    let dir = tempdir().unwrap();
    let mut db = Store::open(dir.path(), "sender-a").unwrap();
    let id = db
        .enqueue(frozen(), None, Some("in-a"), Policy::Server, None)
        .unwrap();
    let other = db
        .enqueue(frozen(), None, Some("in-a"), Policy::Server, None)
        .unwrap();
    let lease = db.acquire(id).unwrap().unwrap();
    let other_lease = db.acquire(other).unwrap().unwrap();
    let attempt = db.begin_gmail(&lease).unwrap();
    let recipients = [
        recipient("one@local", "ready", 0),
        recipient("hidden@local", "ready", 0),
    ];
    db.envelope(&lease, attempt, true, &recipients).unwrap();
    assert!(
        db.end_submission(
            &other_lease,
            attempt,
            Final::GmailAccepted(200, "abc123"),
            "Accepted"
        )
        .is_err()
    );
    assert!(db.accepted_gmail_id("in-a", id).unwrap().is_none());
    let spoof = "Gmail accepted the submission (Gmail ID ffffffff)";
    db.end_submission(
        &lease,
        attempt,
        Final::GmailAccepted(200, "18a92dab"),
        spoof,
    )
    .unwrap();
    assert!(
        db.end_submission(
            &lease,
            attempt,
            Final::GmailAccepted(200, "deadbeef"),
            spoof
        )
        .is_err()
    );
    assert_eq!(
        db.attempts(id).unwrap()[0].gmail_id.as_deref(),
        Some("18a92dab")
    );
    assert_eq!(
        Store::observation_target(dir.path(), "sender-a", "in-a", id)
            .unwrap()
            .gmail_id
            .as_deref(),
        Some("18a92dab")
    );
    assert!(Store::observation_target(dir.path(), "sender-b", "in-a", id).is_err());
    assert!(Store::observation_target(dir.path(), "sender-a", "in-b", id).is_err());
    assert!(db.accepted_gmail_id("in-b", id).unwrap().is_none());
    assert!(db.accepted_gmail_id("in-a", other).unwrap().is_none());
    assert_eq!(db.attempts(id).unwrap().len(), 1);
}

#[test]
fn legacy_gmail_observation_is_read_only_and_accepts_only_the_exact_accepted_attempt() {
    let dir = tempdir().unwrap();
    let mut db = Store::open(dir.path(), "sender").unwrap();
    let id = db
        .enqueue(frozen(), None, Some("in"), Policy::Server, None)
        .unwrap();
    let lease = db.acquire(id).unwrap().unwrap();
    let attempt = db.begin_gmail(&lease).unwrap();
    let recipients = [
        recipient("one@local", "ready", 0),
        recipient("hidden@local", "ready", 0),
    ];
    db.envelope(&lease, attempt, true, &recipients).unwrap();
    db.end_submission(
        &lease,
        attempt,
        Final::Accepted(200),
        "Gmail accepted the submission (Gmail ID a123)",
    )
    .unwrap();
    db.db.execute("DROP TABLE gmail_receipts", []).unwrap();
    let target = || {
        Store::observation_target(dir.path(), "sender", "in", id)
            .unwrap()
            .gmail_id
    };
    assert_eq!(target().as_deref(), Some("a123"));
    let tables: i64 = db
        .db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name='gmail_receipts'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 0);
    for (operation, result, detail) in [
        (
            "smtp",
            "accepted",
            "Gmail accepted the submission (Gmail ID a123)",
        ),
        (
            "gmail_api",
            "unknown",
            "Gmail accepted the submission (Gmail ID a123)",
        ),
        (
            "gmail_api",
            "accepted",
            "unexpected prefix Gmail accepted the submission (Gmail ID a123)",
        ),
        (
            "gmail_api",
            "accepted",
            "Gmail accepted the submission (Gmail ID a123) trailing",
        ),
        (
            "gmail_api",
            "accepted",
            "Gmail accepted the submission (Gmail ID 000)",
        ),
        (
            "gmail_api",
            "accepted",
            "Gmail accepted the submission (Gmail ID 10000000000000000)",
        ),
        (
            "gmail_api",
            "accepted",
            "Gmail accepted the submission (Gmail ID nothex)",
        ),
    ] {
        db.db
            .execute(
                "UPDATE attempts SET operation=?, result=?, detail=? WHERE id=?",
                params![operation, result, detail, attempt],
            )
            .unwrap();
        assert!(target().is_none());
    }
}
