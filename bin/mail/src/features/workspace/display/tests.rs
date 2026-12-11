use super::*;
use gds::{i18n::Language, ui::time::Timestamp};
use std::time::{Duration, UNIX_EPOCH};
use zgui::reactive::{Mounted, install};

fn preferences(zone: chrono_tz::Tz) -> Display {
    Display {
        region: Some(Language::English),
        zone: Some(zone),
        ..Display::default()
    }
}

#[test]
fn independent_native_window_roots_retain_only_their_apps_display() {
    install().ok();
    let app = Mounted::new();
    let other_app = Mounted::new();
    let first = app.with(|| Preferences::new(preferences(chrono_tz::UTC)));
    let second = other_app.with(|| Preferences::new(preferences(chrono_tz::Asia::Shanghai)));
    let inbox = Mounted::new();
    let document = Mounted::new();
    let unrelated = Mounted::new();
    inbox.with(|| first.setup_timestamps());
    document.with(|| first.setup_timestamps());
    unrelated.with(|| second.setup_timestamps());

    let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let label = || {
        Timestamp::new(Some(time))
            .format(time::Format::Absolute)
            .render_text()
    };
    let original = inbox.with(label);
    let external = unrelated.with(label);
    assert_eq!(document.with(label), original);
    assert_ne!(external, original);

    inbox.unmount();
    first.0.set(preferences(chrono_tz::America::New_York));
    assert_ne!(document.with(label), original);
    assert_eq!(unrelated.with(label), external);

    document.unmount();
    app.unmount();
    assert!(first.0.try_get_untracked().is_none());
    assert_eq!(unrelated.with(label), external);
    assert_eq!(
        second.current_untracked().zone,
        Some(chrono_tz::Asia::Shanghai)
    );
}
