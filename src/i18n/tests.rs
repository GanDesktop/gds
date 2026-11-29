use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn ast_extraction_handles_comments_multiline_and_varying_whitespace() {
    let catalog = Catalog::new(
        Language::English,
        &[r#"
# Line comment
## Group comment
### Resource comment
-test-brand = GanDesktop

test-tight-equals=Tight
test-wide-equals   =   Wide
test-multiline =
    First line
    Second line
test-interpolated-static = Hello { -test-brand }!
test-parameterized = Value: { $count }
test-attr-only =
    .title = Only attribute
"#],
    )
    .expect("catalog should parse");

    assert_eq!(catalog.text("test-tight-equals"), Some("Tight"));
    assert_eq!(catalog.text("test-wide-equals"), Some("Wide"));
    assert_eq!(
        catalog.text("test-multiline"),
        Some("First line\nSecond line")
    );
    let static_label = catalog
        .text("test-interpolated-static")
        .expect("interpolated static message should be cached");
    assert_eq!(static_label, "Hello GanDesktop!");
    assert!(!static_label.contains(['\u{2068}', '\u{2069}']));
    assert_eq!(catalog.text("-test-brand"), None);
    assert_eq!(catalog.text("test-parameterized"), None);
    assert_eq!(catalog.text("test-attr-only"), None);
}

#[test]
fn missing_key_warning_is_reported_once_per_language_and_id() {
    let reported = Mutex::new(HashSet::new());
    let emitted = AtomicUsize::new(0);

    for _ in 0..4 {
        report_missing_with(&reported, Language::English, "missing-key", |_, _| {
            emitted.fetch_add(1, Ordering::Relaxed);
        });
    }
    assert_eq!(emitted.load(Ordering::Relaxed), 1);

    // A different key or language emits once more and then deduplicates.
    report_missing_with(&reported, Language::English, "other-missing-key", |_, _| {
        emitted.fetch_add(1, Ordering::Relaxed);
    });
    report_missing_with(&reported, Language::English, "other-missing-key", |_, _| {
        emitted.fetch_add(1, Ordering::Relaxed);
    });
    report_missing_with(&reported, Language::Chinese, "missing-key", |_, _| {
        emitted.fetch_add(1, Ordering::Relaxed);
    });
    report_missing_with(&reported, Language::Chinese, "missing-key", |_, _| {
        emitted.fetch_add(1, Ordering::Relaxed);
    });
    assert_eq!(emitted.load(Ordering::Relaxed), 3);
}

#[cfg(feature = "app")]
#[test]
fn text_hits_cached_labels_without_isolating_marks() {
    use zgui::reactive::prelude::*;

    zgui::reactive::install().expect("install reactive runtime");
    let root = zgui::reactive::Mounted::new();
    root.with(|| {
            let gds = crate::app::Gds::install(crate::service::task_manager::Scope::default());
            gds.i18n()
                .install_resources(
                    Language::English,
                    &[
                        "-test-term = GanDesktop\ntest-cached-greeting = Welcome to { -test-term }!\ntest-param-msg = Count: { $count }",
                    ],
                )
                .expect("install test resources");

            let reactive_close = zgui::reactive::Memo::new(|_| t!("close"));
            assert_eq!(reactive_close.get(), "Close");
            gds.i18n().install(Language::Chinese).expect("switch locale");
            assert_eq!(reactive_close.get(), "关闭");
            gds.i18n()
                .install_resources(
                    Language::English,
                    &[
                        "-test-term = GanDesktop\ntest-cached-greeting = Welcome to { -test-term }!\ntest-param-msg = Count: { $count }",
                    ],
                )
                .expect("restore english test resources");
            assert_eq!(reactive_close.get(), "Close");

            let greeting = text("test-cached-greeting");
            assert_eq!(greeting, "Welcome to GanDesktop!");
            assert_eq!(
                gds.i18n().catalog().get_untracked().text("test-cached-greeting"),
                Some("Welcome to GanDesktop!")
            );
            assert!(!greeting.contains(['\u{2068}', '\u{2069}']));

            // Fast-path `message()` serves cached `labels` directly without invoking `FluentBundle`.
            let mut cached = Catalog::new(Language::English, &[]).expect("bundled fluent");
            cached
                .labels
                .insert("test-cache-only".to_owned(), Arc::from("from-cache"));
            gds.i18n().install_catalog(cached);
            assert_eq!(text("test-cache-only"), "from-cache");

            // Restore parameterized test bundle and verify reactive Memo updates + count formatting.
            gds.i18n()
                .install_resources(
                    Language::English,
                    &[
                        "-test-term = GanDesktop\ntest-cached-greeting = Welcome to { -test-term }!\ntest-param-msg = Count: { $count }",
                    ],
                )
                .expect("reinstall test resources");
            let counted = count("test-param-msg", 3);
            assert_eq!(counted, "Count: 3");
            assert!(!counted.contains(['\u{2068}', '\u{2069}']));

            // Missing keys and missing-arg lookups fall back to the key and record once.
            assert_eq!(text("test-missing-key"), "test-missing-key");
            assert_eq!(text("test-missing-key"), "test-missing-key");
            assert_eq!(text("test-param-msg"), "test-param-msg");
            let reported = REPORTED_MISSING_MESSAGES
                .get()
                .expect("missing lookups should record reported keys")
                .lock()
                .expect("reported mutex poisoned");
            assert!(reported.contains(&(Language::English, "test-missing-key".to_owned())));
            assert!(reported.contains(&(Language::English, "test-param-msg".to_owned())));
        });
    root.unmount();
}
