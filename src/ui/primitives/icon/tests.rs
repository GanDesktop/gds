use super::IconName;

#[test]
fn every_bundled_icon_is_valid_current_color_svg() {
    for &icon in IconName::ALL {
        let svg = icon.svg();
        assert!(!svg.is_empty(), "empty svg for {}", icon.as_str());
        assert!(svg.contains("<svg"), "missing <svg for {}", icon.as_str());
        assert!(
            svg.contains("currentColor"),
            "missing currentColor for {}",
            icon.as_str()
        );
    }
}
