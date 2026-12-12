use std::{ffi::OsStr, fs, path::PathBuf};

use super::{
    IconFormat, IconStyle, IconThemeIndex, detect::detect_for_test,
    index::available_themes_in_roots, xdg_icon_search_roots_from, xdg_pixmap_search_roots_from,
};

fn write_file(path: &std::path::Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create test icon directories");
    }
    fs::write(path, contents).expect("write test file");
}

#[test]
fn xdg_icon_roots_ignore_relative_env_paths_and_keep_spec_precedence() {
    let home = PathBuf::from("/home/alice");
    let roots = xdg_icon_search_roots_from(
        Some(&home),
        Some(std::path::Path::new("relative/data")),
        Some(OsStr::new("relative/sys:/opt/share:/usr/share")),
    );
    assert_eq!(
        roots,
        vec![
            PathBuf::from("/home/alice/.icons"),
            PathBuf::from("/home/alice/.local/share/icons"),
            PathBuf::from("/opt/share/icons"),
            PathBuf::from("/usr/share/icons"),
        ]
    );

    let pixmaps = xdg_pixmap_search_roots_from(
        Some(&home),
        Some(std::path::Path::new("/custom/data")),
        Some(OsStr::new("relative/only")),
    );
    assert_eq!(
        pixmaps,
        vec![
            PathBuf::from("/custom/data/pixmaps"),
            PathBuf::from("/usr/local/share/pixmaps"),
            PathBuf::from("/usr/share/pixmaps"),
        ]
    );
}

#[test]
fn index_handles_inheritance_cycles_merged_roots_size_distance_and_symbolic_selection() {
    let temp = tempfile::tempdir().expect("tempdir");
    let user_icons = temp.path().join("user-icons");
    let sys_icons = temp.path().join("sys-icons");
    let pixmaps = temp.path().join("pixmaps");

    // Child theme (`custom`) inherits `parent`, which cycles back to `custom` to test cycle guard.
    write_file(
        &sys_icons.join("custom/index.theme"),
        r#"[Icon Theme]
Name=Custom Theme
Inherits=parent
Directories=16/places,48/mimetypes,scalable/mimetypes,symbolic/devices
ScaledDirectories=16@2x/places

[16/places]
Size=16
Type=Fixed

[16@2x/places]
Size=16
Scale=2
Type=Fixed

[48/mimetypes]
Size=48
Type=Threshold
Threshold=4

[scalable/mimetypes]
Size=48
MinSize=16
MaxSize=256
Type=Scalable

[symbolic/devices]
Size=16
MinSize=16
MaxSize=64
Type=Scalable
"#,
    );

    // User root overrides `folder.png` with `folder.svg` in the same theme name.
    write_file(&sys_icons.join("custom/16/places/folder.png"), "sys-png");
    write_file(&user_icons.join("custom/16/places/folder.svg"), "<svg/>");
    write_file(
        &sys_icons.join("custom/16@2x/places/folder.png"),
        "hidpi-png",
    );
    // `.xpm` must be ignored so `.png` is picked instead.
    write_file(
        &sys_icons.join("custom/48/mimetypes/application-pdf.xpm"),
        "xpm",
    );
    write_file(
        &sys_icons.join("custom/48/mimetypes/application-pdf.png"),
        "pdf-48",
    );
    write_file(
        &sys_icons.join("custom/scalable/mimetypes/application-pdf.svg"),
        "<svg/>",
    );
    // Generic fallback in child theme; parent theme has the specific `text-rust` icon.
    write_file(
        &sys_icons.join("custom/scalable/mimetypes/text-x-generic.svg"),
        "<svg/>",
    );
    write_file(
        &sys_icons.join("custom/symbolic/devices/drive-harddisk-symbolic.svg"),
        "<svg/>",
    );

    // Parent theme with cyclic `Inherits=custom`.
    write_file(
        &sys_icons.join("parent/index.theme"),
        r#"[Icon Theme]
Name=Parent Theme
Inherits=custom
Directories=scalable/mimetypes,scalable/devices

[scalable/mimetypes]
Size=48
MinSize=16
MaxSize=256
Type=Scalable

[scalable/devices]
Size=48
MinSize=16
MaxSize=256
Type=Scalable
"#,
    );
    write_file(
        &sys_icons.join("parent/scalable/mimetypes/text-rust.svg"),
        "<svg/>",
    );
    write_file(
        &sys_icons.join("parent/scalable/devices/drive-harddisk.svg"),
        "<svg/>",
    );
    write_file(
        &sys_icons.join("parent/scalable/devices/drive-removable-media.svg"),
        "<svg/>",
    );

    // Implicit `hicolor` fallback + legacy pixmaps fallback.
    write_file(
        &sys_icons.join("hicolor/index.theme"),
        "[Icon Theme]\nName=Hicolor\nHidden=true\nDirectories=48x48/apps\n\n[48x48/apps]\nSize=48\nType=Threshold\n",
    );
    write_file(
        &sys_icons.join("hicolor/48x48/apps/org.example.App.png"),
        "app-png",
    );
    write_file(&pixmaps.join("legacy-tool.png"), "legacy");

    let index = IconThemeIndex::load_from_roots(
        "custom",
        &[user_icons.clone(), sys_icons.clone()],
        std::slice::from_ref(&pixmaps),
    );

    // Merged user root SVG beats system PNG at 16@1x.
    let folder_1x = index
        .resolve("folder", 16, 1, IconStyle::Color)
        .expect("folder at 1x");
    assert_eq!(
        folder_1x.path,
        user_icons.join("custom/16/places/folder.svg")
    );
    assert_eq!(folder_1x.format, IconFormat::Svg);
    assert!(!folder_1x.is_symbolic);

    // HiDPI scale=2 prefers the Scale=2 directory.
    let folder_2x = index
        .resolve("folder", 16, 2, IconStyle::Color)
        .expect("folder at 2x");
    assert_eq!(
        folder_2x.path,
        sys_icons.join("custom/16@2x/places/folder.png")
    );
    assert_eq!(folder_2x.format, IconFormat::Png);

    // SVG wins over PNG at equal exact size match; XPM is ignored.
    let pdf = index
        .resolve("application-pdf", 48, 1, IconStyle::Color)
        .expect("pdf icon");
    assert_eq!(
        pdf.path,
        sys_icons.join("custom/scalable/mimetypes/application-pdf.svg")
    );

    // Multi-candidate resolution prefers specific icon in parent theme over generic icon in child theme.
    let rust = index
        .resolve_first(&["text-rust", "text-x-generic"], 24, 1, IconStyle::Color)
        .expect("rust icon");
    assert_eq!(
        rust.path,
        sys_icons.join("parent/scalable/mimetypes/text-rust.svg")
    );

    // Symbolic style prefers `-symbolic` even when a color icon exists in a parent theme.
    let drive_sym = index
        .resolve("drive-harddisk", 16, 1, IconStyle::Symbolic)
        .expect("symbolic drive");
    assert_eq!(
        drive_sym.path,
        sys_icons.join("custom/symbolic/devices/drive-harddisk-symbolic.svg")
    );
    assert!(drive_sym.is_symbolic);

    // Color style prefers color icon in parent before falling back to symbolic.
    let drive_color = index
        .resolve("drive-harddisk", 24, 1, IconStyle::Color)
        .expect("color drive");
    assert_eq!(
        drive_color.path,
        sys_icons.join("parent/scalable/devices/drive-harddisk.svg")
    );
    assert!(!drive_color.is_symbolic);

    // Dash-segment fallback finds `drive-removable-media` for `drive-removable-media-usb`.
    let usb = index
        .resolve("drive-removable-media-usb", 24, 1, IconStyle::Color)
        .expect("usb dash fallback");
    assert_eq!(
        usb.path,
        sys_icons.join("parent/scalable/devices/drive-removable-media.svg")
    );

    // Implicit `hicolor` and `pixmaps` fallbacks work even without listing `hicolor` in `Inherits`.
    let app = index
        .resolve("org.example.App", 48, 1, IconStyle::Color)
        .expect("hicolor app icon");
    assert_eq!(
        app.path,
        sys_icons.join("hicolor/48x48/apps/org.example.App.png")
    );
    let legacy = index
        .resolve("legacy-tool", 32, 1, IconStyle::Color)
        .expect("pixmaps fallback");
    assert_eq!(legacy.path, pixmaps.join("legacy-tool.png"));

    // `available_themes_in_roots` omits `Hidden=true` themes like `hicolor`.
    let listed = available_themes_in_roots(&[user_icons, sys_icons]);
    let ids: Vec<&str> = listed.iter().map(|theme| theme.id.as_str()).collect();
    assert_eq!(ids, vec!["custom", "parent"]);
}

#[test]
fn system_icon_theme_detection_respects_desktop_precedence_and_portal() {
    let temp = tempfile::tempdir().expect("tempdir");
    let cfg = temp.path();

    write_file(
        &cfg.join("kdeglobals"),
        "[General]\nColorScheme=BreezeDark\n\n[Icons]\nTheme=breeze-dark\n",
    );
    write_file(
        &cfg.join("gtk-4.0/settings.ini"),
        "[Settings]\ngtk-icon-theme-name=Papirus-Dark\n",
    );
    write_file(
        &cfg.join("qt6ct/qt6ct.conf"),
        "[Appearance]\nicon_theme=Tela\n",
    );

    assert_eq!(
        detect_for_test("KDE", Some(cfg), Some("Adwaita")),
        "breeze-dark"
    );
    assert_eq!(detect_for_test("GNOME", Some(cfg), Some("Yaru")), "Yaru");
    assert_eq!(detect_for_test("GNOME", Some(cfg), None), "Papirus-Dark");
    assert_eq!(detect_for_test("Hyprland", Some(cfg), None), "Papirus-Dark");
    assert_eq!(
        detect_for_test("Hyprland", Some(cfg), Some("MoreWaita")),
        "MoreWaita"
    );

    // Standalone environment with only qt6ct configured.
    let qt_only = tempfile::tempdir().expect("qt tempdir");
    write_file(
        &qt_only.path().join("qt6ct/qt6ct.conf"),
        "[Appearance]\nicon_theme = \"Colloid-dark\"\n",
    );
    assert_eq!(
        detect_for_test("sway", Some(qt_only.path()), None),
        "Colloid-dark"
    );
}
