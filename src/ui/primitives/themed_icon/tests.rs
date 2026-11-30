use std::{
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use zgui::reactive::{Mounted, flush, install};

use super::{
    DecodedAsset, IconCandidates, IconFormat, IconName, IconStyle, IconThemeIndex, IconThemeSource,
    decode::{decode_raster_icon, decode_symbolic_svg, normalize_symbolic_svg},
    resolve_lucide_icon,
};
use crate::{app::Gds, service::task_manager::Supervisor};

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
fn svg_rasterization_and_png_passthrough_preserve_icon_pixels() {
    let temp = tempfile::tempdir().expect("tempdir");
    let svg_path = temp.path().join("application-pdf.svg");
    fs::write(
        &svg_path,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48"><rect width="48" height="48" fill="#cc241d"/></svg>"##,
    )
    .expect("write svg");
    let svg_img = decode_raster_icon(&svg_path, IconFormat::Svg, 64).expect("rasterize svg icon");
    let svg_bytes = zgui_image::bytes_for_url(&svg_img.url()).expect("registered SVG raster");
    let raster = image::load_from_memory(&svg_bytes)
        .expect("decodable raster")
        .into_rgba8();
    assert_eq!(raster.dimensions(), (64, 64));
    assert_eq!(
        raster.get_pixel(32, 32),
        &image::Rgba([0xcc, 0x24, 0x1d, 0xff])
    );

    // Write a tiny valid 4x4 PNG and verify direct passthrough succeeds.
    let png_path = temp.path().join("folder.png");
    let raw_img = image::RgbaImage::from_pixel(4, 4, image::Rgba([0x35, 0x84, 0xe4, 0xff]));
    raw_img.save(&png_path).expect("save png");
    let png_img = decode_raster_icon(&png_path, IconFormat::Png, 64).expect("decode png icon");
    let png_bytes = zgui_image::bytes_for_url(&png_img.url()).expect("registered PNG");
    assert_eq!(
        image::load_from_memory(&png_bytes)
            .expect("decodable PNG")
            .into_rgba8(),
        raw_img
    );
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

fn drive_until(mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !predicate() {
        assert!(
            Instant::now() < deadline,
            "themed icon async test timed out"
        );
        flush();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn write_test_svg(dir: &Path, name: &str, fill: &str) {
    fs::create_dir_all(dir).expect("create icon subdir");
    fs::write(
        dir.join(format!("{name}.svg")),
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect width="24" height="24" fill="{fill}"/></svg>"##
        ),
    )
    .expect("write test svg");
}

fn write_index_theme(theme_dir: &Path, name: &str) {
    fs::create_dir_all(theme_dir).expect("create theme dir");
    fs::write(
        theme_dir.join("index.theme"),
        format!(
            "[Icon Theme]\nName={name}\nDirectories=scalable/apps\n\n[scalable/apps]\nSize=48\nType=Scalable\nMinSize=16\nMaxSize=256\n"
        ),
    )
    .expect("write index.theme");
}

#[cfg(unix)]
#[test]
fn icon_decoders_reject_fifo_and_symlink_to_fifo_without_blocking() {
    let temp = tempfile::tempdir().expect("tempdir");
    let fifo_svg = temp.path().join("pipe-symbolic.svg");
    nix::unistd::mkfifo(&fifo_svg, nix::sys::stat::Mode::S_IRWXU).expect("create fifo");
    let symlink_fifo = temp.path().join("link-pipe.svg");
    std::os::unix::fs::symlink(&fifo_svg, &symlink_fifo).expect("symlink to fifo");

    assert!(decode_raster_icon(&fifo_svg, IconFormat::Svg, 64).is_none());
    assert!(decode_raster_icon(&symlink_fifo, IconFormat::Svg, 64).is_none());
    assert!(decode_symbolic_svg(&fifo_svg).is_none());
    assert!(decode_symbolic_svg(&symlink_fifo).is_none());
}

#[test]
fn lru_hit_protects_hot_asset_and_eviction_releases_image_bytes() {
    install().ok();
    let supervisor = Supervisor::new(false).expect("start supervisor");
    let temp = tempfile::tempdir().expect("tempdir");
    let icon_root = temp.path().join("icons");
    let theme_dir = icon_root.join("LruTheme");
    let apps_dir = theme_dir.join("scalable/apps");
    write_index_theme(&theme_dir, "LruTheme");
    write_test_svg(&apps_dir, "icon-a", "#cc241d");
    write_test_svg(&apps_dir, "icon-b", "#98971a");
    write_test_svg(&apps_dir, "icon-c", "#458588");

    let index = Arc::new(IconThemeIndex::load_from_roots(
        "LruTheme",
        std::slice::from_ref(&icon_root),
        &[],
    ));

    let mounted = Mounted::new();
    mounted.with(|| {
        let gds = Gds::install(supervisor.scope());
        let registry = gds.ui().icon_theme().clone();
        registry.0.max_cached_assets.set(2);
        registry.install_index(index);

        let a = IconCandidates::from("icon-a");
        let b = IconCandidates::from("icon-b");
        let c = IconCandidates::from("icon-c");

        let _ = registry.lookup_asset(&a, 24.0, IconStyle::Color);
        let _ = registry.lookup_asset(&b, 24.0, IconStyle::Color);

        let mut url_a = None;
        let mut url_b = None;
        drive_until(|| {
            if let Some(DecodedAsset::Raster(img)) =
                registry.lookup_asset(&a, 24.0, IconStyle::Color)
            {
                url_a = Some(img.url());
            }
            if let Some(DecodedAsset::Raster(img)) =
                registry.lookup_asset(&b, 24.0, IconStyle::Color)
            {
                url_b = Some(img.url());
            }
            url_a.is_some() && url_b.is_some()
        });
        let url_a = url_a.expect("decoded icon-a");
        let url_b = url_b.expect("decoded icon-b");
        assert!(zgui_image::bytes_for_url(&url_a).is_some());
        assert!(zgui_image::bytes_for_url(&url_b).is_some());

        // Hit `icon-a` so `icon-b` becomes least recently used.
        assert!(matches!(
            registry.lookup_asset(&a, 24.0, IconStyle::Color),
            Some(DecodedAsset::Raster(_))
        ));

        // Requesting `icon-c` with capacity 2 must evict `icon-b` and immediately unregister its ImageBytes.
        let _ = registry.lookup_asset(&c, 24.0, IconStyle::Color);
        drive_until(|| {
            matches!(
                registry.lookup_asset(&c, 24.0, IconStyle::Color),
                Some(DecodedAsset::Raster(_))
            )
        });
        assert!(
            zgui_image::bytes_for_url(&url_b).is_none(),
            "evicted asset must drop its ImageBytes registration instead of leaking in app Owner"
        );
        assert!(
            zgui_image::bytes_for_url(&url_a).is_some(),
            "touched LRU hit must remain cached"
        );

        // Switching to Lucide must release remaining cached ImageBytes immediately.
        registry.apply_source(IconThemeSource::Lucide);
        assert!(
            zgui_image::bytes_for_url(&url_a).is_none(),
            "switching to Lucide must drop cached ImageBytes"
        );
    });
    mounted.unmount();
    supervisor.shutdown();
}

#[test]
fn refresh_rescans_same_theme_name_when_files_change_on_disk() {
    install().ok();
    let supervisor = Supervisor::new(false).expect("start supervisor");
    let temp = tempfile::tempdir().expect("tempdir");
    let icon_root = temp.path().join("icons");
    let theme_dir = icon_root.join("LiveTheme");
    let apps_dir = theme_dir.join("scalable/apps");
    write_index_theme(&theme_dir, "LiveTheme");
    write_test_svg(&apps_dir, "first-icon", "#d79921");

    let mounted = Mounted::new();
    mounted.with(|| {
        let gds = Gds::install(supervisor.scope());
        let registry = gds.ui().icon_theme().clone();
        *registry.0.test_roots.borrow_mut() = Some((vec![icon_root.clone()], Vec::new()));
        registry.apply_source(IconThemeSource::Custom("LiveTheme".to_owned()));

        let first = IconCandidates::from("first-icon");
        let second = IconCandidates::from("second-icon");
        drive_until(|| {
            registry
                .lookup_asset(&first, 24.0, IconStyle::Color)
                .is_some()
        });
        assert!(
            registry
                .lookup_asset(&second, 24.0, IconStyle::Color)
                .is_none()
        );

        // Add a new icon under the exact same theme name and advance index.theme's mtime
        // deterministically so the filesystem stamp changes regardless of clock granularity.
        write_test_svg(&apps_dir, "second-icon", "#b16286");
        std::fs::OpenOptions::new()
            .write(true)
            .open(theme_dir.join("index.theme"))
            .expect("open index.theme to advance mtime")
            .set_modified(std::time::SystemTime::now() + Duration::from_secs(2))
            .expect("advance index.theme mtime");
        registry.refresh();

        drive_until(|| {
            matches!(
                registry.lookup_asset(&second, 24.0, IconStyle::Color),
                Some(DecodedAsset::Raster(_))
            )
        });
    });
    mounted.unmount();
    supervisor.shutdown();
}

#[cfg(target_os = "linux")]
#[test]
fn watcher_picks_up_theme_created_under_previously_missing_directory() {
    install().ok();
    let supervisor = Supervisor::new(false).expect("start supervisor");
    let temp = tempfile::tempdir().expect("tempdir");
    let icon_root = temp.path().join("icons");
    let theme_dir = icon_root.join("LateTheme");
    let apps_dir = theme_dir.join("scalable/apps");

    let mounted = Mounted::new();
    mounted.with(|| {
        let gds = Gds::install(supervisor.scope());
        let registry = gds.ui().icon_theme().clone();
        *registry.0.test_roots.borrow_mut() = Some((vec![icon_root.clone()], Vec::new()));
        *registry.0.test_watch_paths.borrow_mut() = Some(Vec::new());
        // Select the theme before its root directory even exists.
        registry.apply_source(IconThemeSource::Custom("LateTheme".to_owned()));
        assert!(
            registry.0.watcher.borrow().is_some(),
            "Sources watcher must attach via nearest existing ancestor"
        );

        let late = IconCandidates::from("late-icon");
        drive_until(|| registry.0.index.borrow().is_some());
        assert!(
            registry
                .lookup_asset(&late, 24.0, IconStyle::Color)
                .is_none()
        );

        // Now create the missing icons root, theme directory, index.theme, and icon file.
        write_test_svg(&apps_dir, "late-icon", "#689d6a");
        write_index_theme(&theme_dir, "LateTheme");

        drive_until(|| {
            matches!(
                registry.lookup_asset(&late, 24.0, IconStyle::Color),
                Some(DecodedAsset::Raster(_))
            )
        });
    });
    mounted.unmount();
    supervisor.shutdown();
}
