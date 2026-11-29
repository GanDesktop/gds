use super::*;
#[test]
fn spring_gap_and_two_fall_instants_are_distinct() {
    let tz = chrono_tz::America::New_York;
    assert!(candidates(date("2026-03-08 02:15").unwrap(), &tz, tz.name()).is_empty());
    let times = candidates(date("2026-11-01 01:30").unwrap(), &tz, tz.name());
    assert_eq!(times.len(), 2);
    assert_eq!(times[1].due - times[0].due, 3600);
    assert!(times[0].wall.ends_with("-04:00"));
    assert!(times[1].wall.ends_with("-05:00"));
}

#[test]
fn holds_survive_restart_cancel_and_release_atomically_without_smtp() {
    use super::super::tests::frozen;
    let dir = tempfile::tempdir().unwrap();
    let account = "outgoing";
    let mut db = Store::open(dir.path(), account).unwrap();
    let id = db
        .enqueue_choice(
            frozen(),
            Some("original-draft"),
            None,
            Policy::Server,
            None,
            Choice::Undo,
        )
        .unwrap();
    let row = db.item(id).unwrap();
    assert_eq!(row.delivery, "grace");
    assert!(row.schedule.unwrap().due > Utc::now().timestamp());
    drop(db);
    let mut db = Store::open(dir.path(), account).unwrap();
    let mut other = Store::open(dir.path(), account).unwrap();
    let locked = db.acquire(id).unwrap().unwrap();
    assert!(other.acquire(id).unwrap().is_none());
    db.release(&locked, false).unwrap();
    assert!(db.begin_smtp(&locked).is_err());
    let cancelled = db.cancel_hold(&locked).unwrap();
    assert_eq!(cancelled.delivery, "cancelled");
    assert!(db.attempts(id).unwrap().is_empty());
    drop(locked);
    let new = db
        .enqueue_choice(
            frozen(),
            Some("original-draft"),
            None,
            Policy::Server,
            None,
            Choice::Undo,
        )
        .unwrap();
    assert_ne!(id, new);
    let dup = db
        .enqueue(frozen(), Some("original-draft"), None, Policy::Server, None)
        .unwrap();
    assert_eq!(dup, new);
    let lease = db.acquire(new).unwrap().unwrap();
    db.release(&lease, true).unwrap();
    assert_eq!(
        db.item(new)
            .unwrap()
            .schedule
            .unwrap()
            .release_reason
            .as_deref(),
        Some("manual")
    );
    db.begin_smtp(&lease).unwrap();
    assert!(db.cancel_hold(&lease).is_err());
    assert!(db.begin_smtp(&lease).is_err());
}

#[test]
fn a_due_automatic_attempt_is_claimed_once_until_its_retry_time() {
    use super::super::tests::frozen;
    let root = tempfile::tempdir().unwrap();
    let mut db = Store::open(root.path(), "sender").unwrap();
    let id = db
        .enqueue_choice(frozen(), None, None, Policy::Server, None, Choice::Undo)
        .unwrap();
    assert!(!db.claim_due(id).unwrap());
    db.db
        .execute(
            "UPDATE send_plans SET due=unixepoch()-5 WHERE item=?",
            [id.to_string()],
        )
        .unwrap();
    let other = Store::open(root.path(), "sender").unwrap();
    assert!(db.claim_due(id).unwrap());
    assert!(!other.claim_due(id).unwrap());
    let lease = db.acquire(id).unwrap().unwrap();
    db.release(&lease, false).unwrap();
    let item = db.item(id).unwrap();
    assert_eq!(
        item.schedule.unwrap().release_reason.as_deref(),
        Some("due")
    );
    let next = Store::upcoming(root.path()).unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].1, id);
    assert!(next[0].2 > Utc::now().timestamp());
    assert!(!other.claim_due(id).unwrap());
    db.db
        .execute(
            "UPDATE send_plans SET next_try=unixepoch()-1 WHERE item=?",
            [id.to_string()],
        )
        .unwrap();
    assert!(other.claim_due(id).unwrap());
}
