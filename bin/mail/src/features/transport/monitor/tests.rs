use super::*;
use control::{Control, ReadJob};
use std::sync::mpsc;

#[test]
fn connectivity_retry_doubles_until_the_five_minute_limit() {
    assert_eq!(backoff(1), Duration::from_secs(2));
    assert_eq!(backoff(4), Duration::from_secs(16));
    assert_eq!(backoff(8), Duration::from_secs(256));
    assert_eq!(backoff(9), Duration::from_secs(300));
    assert_eq!(backoff(u32::MAX), Duration::from_secs(300));
}

#[test]
fn cancelling_a_read_leaves_other_jobs_on_the_same_thread_usable() -> Result<()> {
    let (events, received) = mpsc::channel();
    let sibling_events = events.clone();
    let first = Control::new(move |_, count| {
        let _ = events.send(("first", count));
    });
    let sibling = Control::new(move |_, count| {
        let _ = sibling_events.send(("sibling", count));
    });
    let account = Account::Environment;
    let current = ReadJob::monitored(&account, &first);
    let separate = ReadJob::monitored(&account, &sibling);
    let foreground = ReadJob::foreground(&account);
    current.committed_page("INBOX", 3)?;
    first.cancel();
    assert!(current.check().is_err());
    separate.committed_page("INBOX", 4)?;
    foreground.committed_page("INBOX", 100)?;
    assert_eq!(
        received.try_iter().collect::<Vec<_>>(),
        [("first", 3), ("sibling", 4)]
    );
    Ok(())
}

#[test]
fn stopping_one_application_does_not_wake_another_apps_subscribers() -> Result<()> {
    let first = Hub::new(Default::default());
    let second = Hub::new(Default::default());
    let selected = first.subscribe();
    let other = second.subscribe();
    first.stop();
    first.join();
    assert!(selected.has_changed()?);
    assert!(!other.has_changed()?);
    second.reconcile(&HashMap::new(), true)?;
    assert!(other.has_changed()?);
    Ok(())
}
