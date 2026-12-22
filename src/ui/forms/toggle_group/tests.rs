use crate::ui::IconName;

use super::ToggleOption;

#[test]
fn toggle_option_builder_sets_fields() {
    let opt = ToggleOption::new("MO", "Mon")
        .icon(IconName::Calendar)
        .disabled(false);
    assert_eq!(opt.value, "MO");
    assert_eq!(opt.label, "Mon");
    assert_eq!(opt.icon, Some(IconName::Calendar));
    assert!(!opt.disabled);
}
