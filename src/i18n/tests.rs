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
fn missing_key_warning_is_reported_once_per_catalog_and_id() {
    let english = Catalog::new(Language::English, &[]).unwrap();
    let chinese = Catalog::new(Language::Chinese, &[]).unwrap();
    let emitted = AtomicUsize::new(0);

    for _ in 0..4 {
        english.report_missing_with("missing-key", |_, _| {
            emitted.fetch_add(1, Ordering::Relaxed);
        });
    }
    assert_eq!(emitted.load(Ordering::Relaxed), 1);

    // A different key or language emits once more and then deduplicates.
    english.report_missing_with("other-missing-key", |_, _| {
        emitted.fetch_add(1, Ordering::Relaxed);
    });
    english.report_missing_with("other-missing-key", |_, _| {
        emitted.fetch_add(1, Ordering::Relaxed);
    });
    chinese.report_missing_with("missing-key", |_, _| {
        emitted.fetch_add(1, Ordering::Relaxed);
    });
    chinese.report_missing_with("missing-key", |_, _| {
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
                .insert("test-cache-only".to_owned(), Box::from("from-cache"));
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
            let catalog = gds.i18n().catalog().get_untracked();
            let reported = catalog.reported_missing
                .lock()
                .expect("reported mutex poisoned");
            assert!(reported.contains("test-missing-key"));
            assert!(reported.contains("test-param-msg"));
        });
    root.unmount();
}

#[test]
fn bundled_settings_and_form_keys_resolve_and_allow_application_overrides() {
    for language in [Language::English, Language::Chinese] {
        let catalog = Catalog::new(language, &[]).expect("bundled suite catalog");
        for key in [
            "form-clear",
            "settings-appearance",
            "settings-reset-default",
            "settings-auto-apply",
            "appearance-rounded-corners",
            "appearance-animations",
            "theme-source",
            "theme-system",
            "theme-builtin",
            "theme-custom",
            "theme-builtin-selection",
            "theme-custom-selection",
            "theme-search",
            "theme-mode",
            "theme-mode-system",
            "theme-light",
            "theme-dark",
            "theme-opacity",
            "sidebar-opacity",
            "theme-bamboo",
            "theme-retro",
            "theme-neon",
            "theme-macaron",
            "theme-high-contrast",
            "theme-aero",
            "font-sample",
        ] {
            assert!(
                catalog.text(key).is_some_and(|v| !v.is_empty()),
                "missing bundled key `{key}` for {language:?}"
            );
        }
        let mut args = FluentArgs::new();
        args.set("error", "disk full");
        for key in [
            "settings-apply-failed",
            "settings-load-failed",
            "settings-save-failed",
        ] {
            assert!(
                catalog
                    .format(key, &args)
                    .is_some_and(|v| v.contains("disk full")),
                "missing parameterized bundled key `{key}` for {language:?}"
            );
        }
    }

    let overridden = Catalog::new(Language::English, &["theme-source = Custom source"])
        .expect("application resources may override suite defaults");
    assert_eq!(overridden.text("theme-source"), Some("Custom source"));

    let duplicate = Catalog::new(Language::English, &["app-dup = First", "app-dup = Second"]);
    assert!(matches!(duplicate, Err(Error::Bundle(_))));
}
