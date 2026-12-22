use crate::ui::IconName;

use super::SelectOption;

#[test]
fn select_option_builder_preserves_metadata() {
    let opt = SelectOption::new("work", "Work")
        .icon(IconName::Calendar)
        .swatch("var(--gds-primary)")
        .disabled(true);
    assert_eq!(opt.value, "work");
    assert_eq!(opt.label, "Work");
    assert_eq!(opt.icon, Some(IconName::Calendar));
    assert_eq!(opt.swatch_css.as_deref(), Some("var(--gds-primary)"));
    assert!(opt.disabled);
}
