use super::tags_input::append_tags_from_text;

#[test]
fn append_tags_splits_deduplicates_and_caps() {
    let mut tags = vec!["Work".to_owned()];
    assert!(append_tags_from_text(
        &mut tags,
        "work, Urgent， Release ; ",
        Some(3),
    ));
    assert_eq!(tags, vec!["Work", "Urgent", "Release"]);

    // Respects max_tags cap.
    assert!(!append_tags_from_text(&mut tags, "Extra", Some(3)));
    assert_eq!(tags.len(), 3);
}
