use super::{Fields, Store};
use tempfile::tempdir;

fn contents(body: &str) -> Fields {
    Fields {
        to: "reader@example.test".into(),
        cc: "editor@example.test".into(),
        bcc: "archive@example.test".into(),
        subject: "Field notes".into(),
        body: body.into(),
    }
}

#[test]
fn unsent_draft_reopens_with_all_fields_and_is_scoped_to_both_accounts() {
    let dir = tempdir().unwrap();
    let (store, _) = Store::open(dir.path(), Some("inbox"), Some("sender")).unwrap();
    let fields = contents("未发出的正文\n第二行");
    assert!(store.queue(1, fields.clone()));
    store.drain().unwrap();
    assert_eq!(
        Store::open(dir.path(), Some("inbox"), Some("sender"))
            .unwrap()
            .1,
        fields
    );
    assert!(
        Store::open(dir.path(), Some("inbox"), Some("other"))
            .unwrap()
            .1
            .is_empty()
    );
    assert!(
        Store::open(dir.path(), Some("other"), Some("sender"))
            .unwrap()
            .1
            .is_empty()
    );
    assert!(Store::open(dir.path(), None, None).unwrap().1.is_empty());
}

#[test]
fn completing_a_send_keeps_newer_edits_and_old_jobs_cannot_restore_sent_mail() {
    let dir = tempdir().unwrap();
    let (store, _) = Store::open(dir.path(), None, None).unwrap();
    store.save(1, &contents("submitted")).unwrap();
    let edited = contents("typed during submission");
    assert!(store.queue(2, edited.clone()));
    store.drain().unwrap();
    store.sent(1).unwrap();
    assert_eq!(Store::open(dir.path(), None, None).unwrap().1, edited);
    store.sent(2).unwrap();
    store.save(2, &edited).unwrap();
    assert!(Store::open(dir.path(), None, None).unwrap().1.is_empty());
}

#[test]
fn previously_queued_edits_survive_smtp_success_before_the_save_runs() {
    let dir = tempdir().unwrap();
    let (store, _) = Store::open(dir.path(), None, None).unwrap();
    store.save(1, &contents("before")).unwrap();
    assert!(store.queue(2, contents("while sending")));
    assert!(!store.queue(3, contents("last keystroke")));
    store.sent(1).unwrap();
    store.drain().unwrap();
    assert_eq!(
        Store::open(dir.path(), None, None).unwrap().1,
        contents("last keystroke")
    );
}

#[test]
fn two_running_windows_cannot_replace_an_externally_modified_draft() {
    let dir = tempdir().unwrap();
    let (first, _) = Store::open(dir.path(), None, None).unwrap();
    let (second, _) = Store::open(dir.path(), None, None).unwrap();
    first
        .save(1, &contents("persisted by first window"))
        .unwrap();
    assert!(second.save(1, &contents("other window")).is_err());
    assert_eq!(
        Store::open(dir.path(), None, None).unwrap().1,
        contents("persisted by first window")
    );
}
