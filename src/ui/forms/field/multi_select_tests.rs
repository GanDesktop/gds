use super::multi_select::{MultiSelectOption, filter_multi_options, toggle_multi_value};

#[test]
fn multi_select_filter_matches_label_value_and_keywords() {
    let opts = vec![
        MultiSelectOption::new("work", "Work Calendar").keywords(["office", "team"]),
        MultiSelectOption::new("oss", "Wayland OSS").keywords(["freedesktop", "niri"]),
        MultiSelectOption::new("personal", "Personal"),
    ];
    assert_eq!(filter_multi_options(&opts, "").len(), 3);
    assert_eq!(filter_multi_options(&opts, "niri").len(), 1);
    assert_eq!(filter_multi_options(&opts, "niri")[0].value, "oss");
    assert_eq!(filter_multi_options(&opts, "WORK").len(), 1);
    assert!(filter_multi_options(&opts, "missing").is_empty());
}

#[test]
fn multi_select_toggle_adds_removes_and_enforces_cap() {
    let mut selected = vec!["work".to_owned()];
    toggle_multi_value(&mut selected, "oss", Some(2));
    assert_eq!(selected, vec!["work", "oss"]);
    toggle_multi_value(&mut selected, "personal", Some(2));
    assert_eq!(selected, vec!["work", "oss"]);
    toggle_multi_value(&mut selected, "work", Some(2));
    assert_eq!(selected, vec!["oss"]);
}
