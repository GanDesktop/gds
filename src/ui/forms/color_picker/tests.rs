use zgui::elements::kurbo::Vec2;

use super::model::{Hsv, RgbColor, WheelPart};

#[test]
fn hex_parsing_and_formatting_roundtrip() {
    let blue = RgbColor::parse_hex("#3b82f6").expect("valid hex");
    assert_eq!(blue, RgbColor::new(0x3B, 0x82, 0xF6));
    assert_eq!(blue.to_hex(), "#3B82F6");
    assert_eq!(
        RgbColor::parse_hex("ff00aa"),
        Some(RgbColor::new(255, 0, 170))
    );
    assert_eq!(
        RgbColor::parse_hex("  #12aB34  "),
        Some(RgbColor::new(0x12, 0xAB, 0x34))
    );
    assert_eq!(RgbColor::parse_hex("000000"), Some(RgbColor::new(0, 0, 0)));

    for malformed in [
        "##FF0000",
        "##12345",
        "+12345",
        "#+12345",
        "-12345",
        "",
        "   ",
        "#",
        "#FFF",
        "#12345",
        "#FF0000FF",
        "#GGGGGG",
        "ééé",
    ] {
        assert_eq!(
            RgbColor::parse_hex(malformed),
            None,
            "malformed hex {malformed:?} should be rejected"
        );
    }
}

#[test]
fn triangle_uses_same_geometry_for_pick_and_marker() {
    let color = RgbColor::new(106, 18, 212);
    let hsv = Hsv::from_rgb(color, 0.0);
    assert_eq!(hsv.pick(WheelPart::Triangle, hsv.marker()).rgb(), color);
    let [hue, white, black] = hsv.axes();
    assert_eq!(
        hsv.pick(WheelPart::Triangle, white * 2.0).rgb(),
        RgbColor::new(255, 255, 255)
    );
    assert_eq!(
        hsv.pick(WheelPart::Triangle, black * 2.0).rgb(),
        RgbColor::new(0, 0, 0)
    );
    let gray = Hsv::from_rgb(RgbColor::new(127, 127, 127), hsv.hue);
    assert_eq!(gray.hue, hsv.hue);
    let saturated = gray.pick(WheelPart::Triangle, hue * super::model::TRIANGLE);
    assert!((saturated.value - 1.0).abs() < 1e-6);
    assert!((saturated.saturation - 1.0).abs() < 1e-6);
}

#[test]
fn hsv_roundtrips_colors_and_preserves_previous_hue_on_grays() {
    for sample in [
        RgbColor::new(255, 0, 0),
        RgbColor::new(0, 255, 0),
        RgbColor::new(0, 0, 255),
        RgbColor::new(59, 130, 246),
        RgbColor::new(245, 158, 11),
        RgbColor::new(0, 0, 0),
        RgbColor::new(255, 255, 255),
    ] {
        let hsv = Hsv::from_rgb(sample, 0.35);
        let back = hsv.rgb();
        assert!(
            sample.r.abs_diff(back.r) <= 1
                && sample.g.abs_diff(back.g) <= 1
                && sample.b.abs_diff(back.b) <= 1,
            "roundtrip drifted for {sample:?} -> {back:?}"
        );
    }

    let gray = Hsv::from_rgb(RgbColor::new(128, 128, 128), 0.42);
    assert!((gray.hue - 0.42).abs() < 1e-9);
}

#[test]
fn wheel_hit_and_pick_clamp_inside_hue_ring_and_triangle() {
    let base = Hsv::from_rgb(RgbColor::new(255, 0, 0), 0.0);
    assert_eq!(base.hit(Vec2::new(0.0, -0.9)), Some(WheelPart::Hue));
    assert_eq!(base.hit(Vec2::new(0.0, 0.0)), Some(WheelPart::Triangle));
    assert_eq!(base.hit(Vec2::new(1.5, 0.0)), None);

    let shifted = base.pick(WheelPart::Hue, Vec2::new(0.9, 0.0));
    assert!((shifted.hue - 0.25).abs() < 1e-3);
}
