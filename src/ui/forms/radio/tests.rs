use super::RadioOption;

#[test]
fn radio_option_builder_sets_fields() {
    let opt = RadioOption::new("series", "Entire series")
        .description("Applies to every occurrence")
        .disabled(false);
    assert_eq!(opt.value, "series");
    assert_eq!(opt.label, "Entire series");
    assert_eq!(
        opt.description.as_deref(),
        Some("Applies to every occurrence")
    );
    assert!(!opt.disabled);
}
