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
    s.end_smtp(&lease, n, Final::Accepted(250), "2.0.0 Accepted")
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
    s.end_smtp(&lease, n, Final::Accepted(250), "accepted")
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
    s.end_smtp(&lease, n, Final::Accepted(250), "accepted")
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
