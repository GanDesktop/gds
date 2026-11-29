use super::*;

#[test]
fn parses_and_formats_wayland_and_x11_identifiers() {
    let wayland: ParentWindow = "wayland:abc-123_XYZ".parse().expect("valid wayland handle");
    assert_eq!(wayland, ParentWindow::Wayland("abc-123_XYZ".to_owned()));
    assert_eq!(wayland.to_string(), "wayland:abc-123_XYZ");

    let x11: ParentWindow = "x11:1a2b3c".parse().expect("valid x11 handle");
    assert_eq!(x11, ParentWindow::X11(0x1a2b3c));
    assert_eq!(x11.to_string(), "x11:1a2b3c");

    let x11_prefixed: ParentWindow = "x11:0x42".parse().expect("valid 0x x11 handle");
    assert_eq!(x11_prefixed, ParentWindow::X11(0x42));
    assert_eq!(x11_prefixed.to_string(), "x11:42");
}

#[test]
fn rejects_empty_malformed_and_zero_identifiers() {
    for invalid in [
        "",
        "wayland:",
        "wayland:bad handle",
        "wayland:bad\nhandle",
        "x11:",
        "x11:0",
        "x11:0x0",
        "x11:xyz",
        "macos:123",
        "bare-handle",
    ] {
        assert!(
            invalid.parse::<ParentWindow>().is_err(),
            "expected {invalid:?} to fail"
        );
    }
}
