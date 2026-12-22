use super::{TabsSize, TabsVariant};

#[test]
fn tabs_variant_and_size_names_are_stable() {
    assert_eq!(TabsVariant::Underline.as_str(), "underline");
    assert_eq!(TabsVariant::Pill.as_str(), "pill");
    assert_eq!(TabsVariant::Outline.as_str(), "outline");
    assert_eq!(TabsVariant::Segmented.as_str(), "segmented");
    assert_eq!(TabsSize::Sm.as_str(), "sm");
    assert_eq!(TabsSize::Md.as_str(), "md");
}
