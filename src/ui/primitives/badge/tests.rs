use super::{TagSize, TagTone, format_badge_count};

#[test]
fn badge_count_hides_zero_and_caps_at_max() {
    assert_eq!(format_badge_count(0, 99), None);
    assert_eq!(format_badge_count(1, 99), Some("1".to_owned()));
    assert_eq!(format_badge_count(99, 99), Some("99".to_owned()));
    assert_eq!(format_badge_count(100, 99), Some("99+".to_owned()));
    assert_eq!(format_badge_count(12, 9), Some("9+".to_owned()));
}

#[test]
fn tag_tone_and_size_identifiers_are_stable() {
    assert_eq!(TagTone::Danger.as_str(), "danger");
    assert_eq!(TagTone::Warning.as_str(), "warning");
    assert_eq!(TagTone::Primary.as_str(), "primary");
    assert_eq!(TagSize::Xs.as_str(), "xs");
    assert_eq!(TagSize::Sm.as_str(), "sm");
    assert_eq!(TagSize::Md.as_str(), "md");
}
