use super::*;

#[test]
fn application_and_shared_catalogs_have_no_conflicting_keys() {
    let english =
        prepare(Language::English).expect("English Files and shared messages must compose");
    assert_ne!(
        english
            .text("logs-tab-tasks")
            .expect("shared log tab label"),
        "logs-tab-tasks"
    );
    assert_ne!(
        english.text("new-folder").expect("Files new-folder label"),
        "new-folder"
    );
    assert_ne!(
        english
            .text("settings-appearance")
            .expect("shared settings-appearance label"),
        "settings-appearance"
    );
    assert_ne!(
        english
            .text("font-sample")
            .expect("shared font-sample label"),
        "font-sample"
    );

    let chinese =
        prepare(Language::Chinese).expect("Chinese Files and shared messages must compose");
    assert_ne!(
        chinese
            .text("logs-tab-tasks")
            .expect("shared log tab label"),
        "logs-tab-tasks"
    );
    assert_ne!(
        chinese.text("new-folder").expect("Files new-folder label"),
        "new-folder"
    );
    assert_ne!(
        chinese
            .text("settings-appearance")
            .expect("shared settings-appearance label"),
        "settings-appearance"
    );
    assert_ne!(
        chinese
            .text("font-sample")
            .expect("shared font-sample label"),
        "font-sample"
    );
}

#[test]
fn english_catalog_formats_singular_and_plural_counts_cleanly() {
    let english = prepare(Language::English).expect("English catalog");

    let mut one_count = gds::i18n::FluentArgs::new();
    one_count.set("count", 1_i64);
    let mut two_count = gds::i18n::FluentArgs::new();
    two_count.set("count", 2_i64);

    assert_eq!(
        english
            .format("delete-selected", &one_count)
            .expect("singular delete-selected"),
        "Delete permanently (1 item)"
    );
    assert_eq!(
        english
            .format("delete-selected", &two_count)
            .expect("plural delete-selected"),
        "Delete permanently (2 items)"
    );
    assert_eq!(
        english
            .format("copy-done", &one_count)
            .expect("singular copy-done"),
        "Copied 1 item"
    );
    assert_eq!(
        english
            .format("tasks-count", &one_count)
            .expect("singular tasks-count"),
        "1 task"
    );
    assert_eq!(
        english
            .format("recycle-restore-selected", &one_count)
            .expect("singular recycle-restore-selected"),
        "Restore selected (1 item)"
    );

    let mut one_match = gds::i18n::FluentArgs::new();
    one_match.set("scanned", 12_i64);
    one_match.set("matched", 1_i64);
    assert_eq!(
        english
            .format("search-summary", &one_match)
            .expect("singular search-summary"),
        "1 match in subfolders (scanned 12)"
    );

    let mut three_matches = gds::i18n::FluentArgs::new();
    three_matches.set("scanned", 12_i64);
    three_matches.set("matched", 3_i64);
    assert_eq!(
        english
            .format("search-summary", &three_matches)
            .expect("plural search-summary"),
        "3 matches in subfolders (scanned 12)"
    );
}
