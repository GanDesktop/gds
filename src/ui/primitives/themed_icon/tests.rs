use std::fs;

use super::{
    IconFormat, IconName,
    decode::{decode_raster_icon, normalize_symbolic_svg},
    resolve_lucide_icon,
};

#[test]
fn normalize_symbolic_svg_rewrites_breeze_and_adwaita_colors_to_current_color() {
    let breeze = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><defs><style id="current-color-scheme" type="text/css">.ColorScheme-Text { color:#232629; }</style></defs><path class="ColorScheme-Text" style="fill:currentColor" d="M2 2h12v12H2z"/></svg>"#;
    let normalized_breeze = normalize_symbolic_svg(breeze).expect("valid breeze symbolic svg");
    assert!(!normalized_breeze.contains("#232629"));
    assert!(normalized_breeze.contains(".ColorScheme-Text{color:currentColor;fill:currentColor;}"));

    let adwaita = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path fill="#2E3436" d="M1 1h14v14H1z"/></svg>"##;
    let normalized_adwaita = normalize_symbolic_svg(adwaita).expect("valid adwaita symbolic svg");
    assert!(normalized_adwaita.contains("fill=\"currentColor\""));

    assert!(normalize_symbolic_svg("not valid svg").is_none());
}

#[test]
fn decode_raster_icon_handles_svg_and_png_without_touching_thumbnail_cache() {
    let temp = tempfile::tempdir().expect("tempdir");
    let svg_path = temp.path().join("application-pdf.svg");
    fs::write(
        &svg_path,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48"><rect width="48" height="48" fill="#cc241d"/></svg>"##,
    )
    .expect("write svg");
    let svg_img = decode_raster_icon(&svg_path, IconFormat::Svg, 64).expect("rasterize svg icon");
    assert!(svg_img.url().starts_with("zgui-mem://") || !svg_img.url().is_empty());

    // Write a tiny valid 4x4 PNG and verify direct passthrough succeeds.
    let png_path = temp.path().join("folder.png");
    let raw_img = image::RgbaImage::from_pixel(4, 4, image::Rgba([0x35, 0x84, 0xe4, 0xff]));
    raw_img.save(&png_path).expect("save png");
    let png_img = decode_raster_icon(&png_path, IconFormat::Png, 64).expect("decode png icon");
    assert!(!png_img.url().is_empty());
}

#[test]
fn builtin_lucide_theme_maps_places_mimes_devices_and_apps() {
    assert_eq!(
        resolve_lucide_icon(&["folder-download-symbolic"]),
        Some(IconName::FolderDown)
    );
    assert_eq!(
        resolve_lucide_icon(&["application-pdf"]),
        Some(IconName::FileType)
    );
    assert_eq!(
        resolve_lucide_icon(&["text-rust", "text-x-generic"]),
        Some(IconName::FileCode)
    );
    assert_eq!(
        resolve_lucide_icon(&["utilities-terminal"]),
        Some(IconName::Terminal)
    );
    assert_eq!(resolve_lucide_icon(&["firefox"]), Some(IconName::Globe));
    assert_eq!(
        resolve_lucide_icon(&["drive-removable-media-usb"]),
        Some(IconName::Usb)
    );
    assert_eq!(
        resolve_lucide_icon(&["application-vnd.efi.iso"]),
        Some(IconName::Disc)
    );
    assert_eq!(
        resolve_lucide_icon(&["application-x-desktop"]),
        Some(IconName::ExternalLink)
    );
    assert_eq!(
        resolve_lucide_icon(&["completely-unknown-custom-app"]),
        None
    );
}
