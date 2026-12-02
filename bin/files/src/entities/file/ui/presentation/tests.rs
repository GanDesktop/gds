use std::{ffi::OsString, path::PathBuf, sync::Arc};

use gds::i18n::Language;

use super::*;
use crate::entities::file::directory::{
    ContentCategory, ContentType, DetectionSource, Entry, EntryDetails, EntryKind,
};

fn catalog(language: Language) -> Catalog {
    Catalog::new(
        language,
        &["content-document = doc
content-text = txt
content-binary = bin
content-application = app
content-shortcut = shortcut
content-disk-image = disk
mime-fallback-application-epub-zip = epub-fallback
mime-fallback-application-x-desktop = desktop
detailed-type-extension-file = file({ $ext })
detailed-type-extension-category = category({ $ext }, { $category })
detailed-type-source-code = source({ $language })
type-link = link({ $target })
"],
    )
    .expect("fixture catalog")
}

fn file_entry(name: &str, content: Option<ContentType>) -> Entry {
    Entry::new(
        PathBuf::from(format!("/tmp/{name}")),
        OsString::from(name),
        EntryKind::File,
        Some(128),
        None,
        EntryDetails {
            content,
            ..EntryDetails::default()
        },
    )
}

fn mime_content(
    category: ContentCategory,
    mime: &str,
    source: DetectionSource,
    text_previewable: bool,
) -> ContentType {
    ContentType {
        category,
        code_language: None,
        mime: Some(Arc::from(mime)),
        source,
        text_previewable,
    }
}

#[test]
fn detailed_type_follows_localized_comment_fluent_english_and_category_fallbacks() {
    let zh = catalog(Language::Chinese);
    let en = catalog(Language::English);

    let lookup = |mime: &str| match mime {
        "application/x-blender" => Some(mime_descriptions::parse_xml_comments(
            r#"<mime-type type="application/x-blender">
  <comment>Blender scene</comment>
  <comment xml:lang="zh-Hans-CN">Blender 场景</comment>
</mime-type>"#,
        )),
        // A different script cannot supply the Simplified Chinese label.
        "application/epub+zip" => Some(mime_descriptions::parse_xml_comments(
            r#"<mime-type type="application/epub+zip">
  <comment>Electronic book document</comment>
  <comment xml:lang="zh-Hant-TW">電子書文件</comment>
</mime-type>"#,
        )),
        // Rare MIME absent from Fluent fallback: falls back to default English comment in non-English UI.
        "application/font-tdpfr" => Some(mime_descriptions::parse_xml_comments(
            r#"<mime-type type="application/font-tdpfr">
  <comment>TDPFR font</comment>
</mime-type>"#,
        )),
        _ => None,
    };

    // 1. Primary truth: XML localized comments in GDS interface language (independent of system locale).
    let blend = file_entry(
        "scene.blend",
        Some(mime_content(
            ContentCategory::Image,
            "application/x-blender",
            DetectionSource::Filename,
            false,
        )),
    );
    assert_eq!(
        EntryPresentation::detailed_type_with_catalog(&blend, &zh, lookup),
        "Blender 场景"
    );
    assert_eq!(
        EntryPresentation::detailed_type_with_catalog(&blend, &en, lookup),
        "Blender scene"
    );
    assert_eq!(
        EntryPresentation::mime_type(&blend),
        Some("application/x-blender")
    );

    // 2. Missing Simplified Chinese comment -> Fluent fallback for common types (`epub`),
    //    and default English comment for rare types (`font-tdpfr`).
    let epub = file_entry(
        "book.epub",
        Some(mime_content(
            ContentCategory::Document,
            "application/epub+zip",
            DetectionSource::Filename,
            false,
        )),
    );
    assert_eq!(
        EntryPresentation::detailed_type_with_catalog(&epub, &zh, lookup),
        "epub-fallback"
    );
    assert_eq!(
        EntryPresentation::detailed_type_with_catalog(&epub, &en, lookup),
        "Electronic book document"
    );

    let rare_font = file_entry(
        "custom.pfr",
        Some(mime_content(
            ContentCategory::Font,
            "application/font-tdpfr",
            DetectionSource::Filename,
            false,
        )),
    );
    assert_eq!(
        EntryPresentation::detailed_type_with_catalog(&rare_font, &zh, lookup),
        "TDPFR font"
    );

    // 3. Missing database description -> localized category (+ extension).
    let unlisted = file_entry(
        "report.qxz",
        Some(mime_content(
            ContentCategory::Document,
            "application/x-custom-qxz",
            DetectionSource::Filename,
            false,
        )),
    );
    assert_eq!(
        EntryPresentation::detailed_type_with_catalog(&unlisted, &zh, lookup),
        "category(QXZ, doc)"
    );

    // 4. Heuristic generic fallback on unknown extension retains uppercase extension.
    let heur_text = file_entry(
        "notes.foo",
        Some(mime_content(
            ContentCategory::Text,
            "text/plain",
            DetectionSource::Heuristic,
            true,
        )),
    );
    assert_eq!(
        EntryPresentation::detailed_type_with_catalog(&heur_text, &zh, lookup),
        "category(FOO, txt)"
    );

    let heur_bin = file_entry(
        "data.bar",
        Some(mime_content(
            ContentCategory::Binary,
            "application/octet-stream",
            DetectionSource::Heuristic,
            false,
        )),
    );
    assert_eq!(
        EntryPresentation::detailed_type_with_catalog(&heur_bin, &zh, lookup),
        "category(BAR, bin)"
    );

    // 5. Unprobed unknown extension (e.g. content probing disabled) -> localized extension template.
    let unprobed_ext = file_entry("archive.xyz", None);
    assert_eq!(
        EntryPresentation::detailed_type_with_catalog(&unprobed_ext, &zh, lookup),
        "file(XYZ)"
    );

    // 6. Linguist zero-I/O code fallback.
    let zig = file_entry(
        "main.zig",
        Some(ContentType {
            category: ContentCategory::Code,
            code_language: Some(Arc::from("Zig")),
            mime: None,
            source: DetectionSource::Linguist,
            text_previewable: true,
        }),
    );
    assert_eq!(
        EntryPresentation::detailed_type_with_catalog(&zig, &zh, lookup),
        "source(Zig)"
    );
}

#[cfg(unix)]
#[test]
fn broad_type_label_distinguishes_desktop_entries_shortcuts_symlinks_and_disk_images() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let en = catalog(Language::English);

    let temp = tempfile::tempdir().expect("tempdir");

    // Trusted Application .desktop (+x)
    let app_path = temp.path().join("zed.desktop");
    std::fs::write(
        &app_path,
        "[Desktop Entry]\nType=Application\nName=Zed\nExec=zed\n",
    )
    .expect("write app desktop");
    std::fs::set_permissions(&app_path, std::fs::Permissions::from_mode(0o755)).expect("chmod app");
    let app_entry = Entry::inspect(&app_path).expect("inspect trusted app");
    assert_eq!(
        EntryPresentation::type_label_with_catalog(&app_entry, &en),
        "app"
    );

    // Symlink pointing to trusted Application .desktop
    let app_link_path = temp.path().join("satty.desktop");
    symlink(&app_path, &app_link_path).expect("symlink to app desktop");
    let app_link_entry = Entry::inspect(&app_link_path).expect("inspect symlinked app");
    assert_eq!(
        EntryPresentation::type_label_with_catalog(&app_link_entry, &en),
        "link(app)"
    );

    // Trusted Link .desktop (+x)
    let link_path = temp.path().join("docs.desktop");
    std::fs::write(
        &link_path,
        "[Desktop Entry]\nType=Link\nName=Docs\nURL=https://example.com\n",
    )
    .expect("write link desktop");
    std::fs::set_permissions(&link_path, std::fs::Permissions::from_mode(0o755))
        .expect("chmod link");
    let link_entry = Entry::inspect(&link_path).expect("inspect trusted link");
    assert_eq!(
        EntryPresentation::type_label_with_catalog(&link_entry, &en),
        "shortcut"
    );

    // Untrusted .desktop (0644) -> Desktop entry (not Plain text)
    let untrusted_path = temp.path().join("untrusted.desktop");
    std::fs::write(
        &untrusted_path,
        "[Desktop Entry]\nType=Application\nName=Spoof\nExec=/bin/true\n",
    )
    .expect("write untrusted desktop");
    std::fs::set_permissions(&untrusted_path, std::fs::Permissions::from_mode(0o644))
        .expect("chmod untrusted");
    let untrusted_entry = Entry::inspect(&untrusted_path).expect("inspect untrusted desktop");
    assert_eq!(
        EntryPresentation::type_label_with_catalog(&untrusted_entry, &en),
        "desktop"
    );

    // Disk image and generic shortcut
    let iso = file_entry(
        "arch.iso",
        Some(mime_content(
            ContentCategory::DiskImage,
            "application/vnd.efi.iso",
            DetectionSource::Filename,
            false,
        )),
    );
    assert_eq!(
        EntryPresentation::type_label_with_catalog(&iso, &en),
        "disk"
    );

    let lnk = file_entry(
        "app.lnk",
        Some(mime_content(
            ContentCategory::Shortcut,
            "application/x-ms-shortcut",
            DetectionSource::Filename,
            false,
        )),
    );
    assert_eq!(
        EntryPresentation::type_label_with_catalog(&lnk, &en),
        "shortcut"
    );
}

#[test]
fn format_size_covers_bytes_through_tebibytes() {
    assert_eq!(format_size(512), "512 B");
    assert_eq!(format_size(1024), "1.0 KiB");
    assert_eq!(format_size(1024 * 1024), "1.0 MiB");
    assert_eq!(format_size(1024_u64.pow(3)), "1.0 GiB");
    assert_eq!(format_size(1024_u64.pow(4)), "1.0 TiB");
    assert_eq!(format_size(1024_u64.pow(4) * 3 / 2), "1.5 TiB");
}
