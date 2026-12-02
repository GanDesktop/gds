use std::path::PathBuf;

use gds::service::{
    desktop::file_uri::{
        GnomeCopiedAction, parse_gnome_copied_files, parse_strict_local_file_url_with_host,
    },
    image::source::{Format, MemoryOrigin, Origin},
    task_manager::Supervisor,
};
use zgui::platform::{ClipboardMime, ClipboardMimeOffer};

use super::{
    ClipboardOfferKind, GNOME_FILES, URI_LIST, extract_candidate_local_image_paths,
    extract_candidate_local_image_paths_with_host, first_raw_mime_format, offer_from_mime_offer,
    origin_from_mime_offer, probe_mime_types,
};

#[test]
fn local_file_uri_supports_local_hostname_and_rejects_invalid_forms() {
    assert_eq!(
        parse_strict_local_file_url_with_host("file:///tmp/photo.png", Some("workstation")),
        Some(PathBuf::from("/tmp/photo.png"))
    );
    assert_eq!(
        parse_strict_local_file_url_with_host(
            "file://localhost/tmp/photo%201.jpg",
            Some("workstation")
        ),
        Some(PathBuf::from("/tmp/photo 1.jpg"))
    );
    assert_eq!(
        parse_strict_local_file_url_with_host(
            "file://WORKSTATION/tmp/photo.png",
            Some("workstation")
        ),
        Some(PathBuf::from("/tmp/photo.png"))
    );

    assert!(parse_strict_local_file_url_with_host("file:photo.png", Some("workstation")).is_none());
    assert!(
        parse_strict_local_file_url_with_host(
            "file://remote-host/tmp/photo.png",
            Some("workstation")
        )
        .is_none()
    );
    assert!(
        parse_strict_local_file_url_with_host(
            "file://user@localhost/tmp/photo.png",
            Some("workstation")
        )
        .is_none()
    );
    assert!(
        parse_strict_local_file_url_with_host(
            "file://user:pass@localhost/tmp/photo.png",
            Some("workstation")
        )
        .is_none()
    );
    assert!(
        parse_strict_local_file_url_with_host(
            "file://localhost:8080/tmp/photo.png",
            Some("workstation")
        )
        .is_none()
    );
    assert!(
        parse_strict_local_file_url_with_host("file:///tmp/photo.png?raw=1", Some("workstation"))
            .is_none()
    );
    assert!(
        parse_strict_local_file_url_with_host("file:///tmp/photo.png#section", Some("workstation"))
            .is_none()
    );
    assert!(
        parse_strict_local_file_url_with_host("file:///tmp/photo\0.png", Some("workstation"))
            .is_none()
    );
    assert!(
        parse_strict_local_file_url_with_host("https://example.com/photo.png", Some("workstation"))
            .is_none()
    );
}

#[test]
fn gnome_copied_files_requires_copy_or_cut_intent_header() {
    assert_eq!(
        parse_gnome_copied_files("copy\nfile:///tmp/a.png\n"),
        Some((GnomeCopiedAction::Copy, vec!["file:///tmp/a.png"]))
    );
    assert_eq!(
        parse_gnome_copied_files("cut\r\nfile:///tmp/a.png"),
        Some((GnomeCopiedAction::Cut, vec!["file:///tmp/a.png"]))
    );
    assert!(parse_gnome_copied_files("move\nfile:///tmp/a.png").is_none());
    assert!(parse_gnome_copied_files("file:///tmp/a.png").is_none());
}

#[test]
fn offer_extraction_filters_supported_formats_and_detects_actual_mime() {
    let offer = ClipboardMimeOffer {
        revision: 1,
        offered_mime_types: vec![GNOME_FILES.into(), URI_LIST.into()],
        entries: vec![
            ClipboardMime {
                mime_type: GNOME_FILES.into(),
                bytes: b"copy\nfile:///tmp/notes.txt\nfile:///tmp/pic.webp?bad=1\nfile:///tmp/pic.webp\n".to_vec(),
            },
            ClipboardMime {
                mime_type: URI_LIST.into(),
                bytes: b"file:///tmp/ignored.png".to_vec(),
            },
        ],
    };
    assert_eq!(
        extract_candidate_local_image_paths(&offer),
        vec![PathBuf::from("/tmp/pic.webp")]
    );

    // Malformed `x-special/gnome-copied-files` falls back to `text/uri-list`.
    let invalid_gnome = ClipboardMimeOffer {
        revision: 2,
        offered_mime_types: vec![GNOME_FILES.into(), URI_LIST.into()],
        entries: vec![
            ClipboardMime {
                mime_type: GNOME_FILES.into(),
                bytes: b"bogus\nfile:///tmp/a.png".to_vec(),
            },
            ClipboardMime {
                mime_type: URI_LIST.into(),
                bytes: b"file:///tmp/a.png\n".to_vec(),
            },
        ],
    };
    assert_eq!(
        extract_candidate_local_image_paths(&invalid_gnome),
        vec![PathBuf::from("/tmp/a.png")]
    );

    // Local-hostname RFC 8089 URIs are accepted while foreign hosts are filtered out.
    let host_offer = ClipboardMimeOffer {
        revision: 3,
        offered_mime_types: vec![URI_LIST.into()],
        entries: vec![ClipboardMime {
            mime_type: URI_LIST.into(),
            bytes: b"file://other-host/tmp/skip.png\nfile://workstation/tmp/local.png\n".to_vec(),
        }],
    };
    assert_eq!(
        extract_candidate_local_image_paths_with_host(&host_offer, Some("workstation")),
        vec![PathBuf::from("/tmp/local.png")]
    );

    #[cfg(unix)]
    {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};
        let raw_bytes_offer = ClipboardMimeOffer {
            revision: 4,
            offered_mime_types: vec![URI_LIST.into()],
            entries: vec![ClipboardMime {
                mime_type: URI_LIST.into(),
                bytes: b"file:///tmp/img%FF.png\n".to_vec(),
            }],
        };
        assert_eq!(
            extract_candidate_local_image_paths_with_host(&raw_bytes_offer, None),
            vec![PathBuf::from(OsString::from_vec(
                b"/tmp/img\xff.png".to_vec()
            ))]
        );
    }

    // Probe only requests URI list MIME types so raw image pixel buffers are never transferred.
    assert_eq!(probe_mime_types(), vec![GNOME_FILES, URI_LIST]);

    // Zero-pixel probing detects raw image offers from `offered_mime_types` alone.
    let raw_webp = ClipboardMimeOffer {
        revision: 3,
        offered_mime_types: vec!["text/plain".into(), "image/webp".into()],
        entries: Vec::new(),
    };
    assert_eq!(first_raw_mime_format(&raw_webp), Some(Format::WebP));

    let prioritized = ClipboardMimeOffer {
        revision: 4,
        offered_mime_types: vec!["image/webp".into(), "image/png".into()],
        entries: Vec::new(),
    };
    assert_eq!(first_raw_mime_format(&prioritized), Some(Format::Png));

    let non_image = ClipboardMimeOffer {
        revision: 5,
        offered_mime_types: vec!["text/plain".into(), "text/html".into()],
        entries: Vec::new(),
    };
    assert_eq!(first_raw_mime_format(&non_image), None);
}

#[test]
fn offer_and_origin_resolution_prefers_existing_local_file_and_falls_back_to_raw_mime() {
    let supervisor = Supervisor::new(false).expect("start test supervisor");
    let tasks = supervisor.scope();
    let dir = tempfile::tempdir().expect("temp dir");
    let image_path = dir.path().join("sample.png");
    std::fs::write(&image_path, b"png-bytes").expect("write sample image");
    let file_uri = url::Url::from_file_path(&image_path)
        .expect("file uri")
        .to_string();

    let with_local = ClipboardMimeOffer {
        revision: 10,
        offered_mime_types: vec![URI_LIST.into(), "image/webp".into()],
        entries: vec![
            ClipboardMime {
                mime_type: URI_LIST.into(),
                bytes: format!("{file_uri}\n").into_bytes(),
            },
            ClipboardMime {
                mime_type: "image/webp".into(),
                bytes: vec![4, 5, 6],
            },
        ],
    };
    let probed_local = supervisor
        .block_on(offer_from_mime_offer(with_local.clone(), &tasks))
        .expect("block on local probe");
    assert_eq!(
        probed_local,
        Some(ClipboardOfferKind::LocalImageFile(image_path.clone()))
    );
    let resolved_local = supervisor
        .block_on(origin_from_mime_offer(with_local, &tasks))
        .expect("block on local origin");
    assert!(matches!(
        resolved_local,
        Some(Origin::LocalFile { path, .. }) if path == image_path
    ));

    let missing_uri = url::Url::from_file_path(dir.path().join("missing.png"))
        .expect("missing uri")
        .to_string();
    let fallback_raw = ClipboardMimeOffer {
        revision: 11,
        offered_mime_types: vec![URI_LIST.into(), "image/webp".into()],
        entries: vec![
            ClipboardMime {
                mime_type: URI_LIST.into(),
                bytes: format!("{missing_uri}\n").into_bytes(),
            },
            ClipboardMime {
                mime_type: "image/webp".into(),
                bytes: vec![7, 8, 9],
            },
        ],
    };
    let probed_raw = supervisor
        .block_on(offer_from_mime_offer(fallback_raw.clone(), &tasks))
        .expect("block on raw probe");
    assert_eq!(
        probed_raw,
        Some(ClipboardOfferKind::RawImageMime(Format::WebP))
    );
    let resolved_raw = supervisor
        .block_on(origin_from_mime_offer(fallback_raw, &tasks))
        .expect("block on raw origin");
    assert!(matches!(
        resolved_raw,
        Some(Origin::Memory {
            kind: MemoryOrigin::Clipboard,
            bytes,
            format_hint: Some(Format::WebP),
        }) if bytes.as_ref() == [7, 8, 9]
    ));

    // Probe detects advertised raw image MIME without any transferred image entry bytes.
    let zero_payload_probe = ClipboardMimeOffer {
        revision: 12,
        offered_mime_types: vec!["image/png".into()],
        entries: Vec::new(),
    };
    assert_eq!(
        supervisor
            .block_on(offer_from_mime_offer(zero_payload_probe, &tasks))
            .expect("block on zero-payload probe"),
        Some(ClipboardOfferKind::RawImageMime(Format::Png))
    );

    // Non-image offers probe as None, and empty raw payloads are rejected on actual paste.
    let text_only_offer = ClipboardMimeOffer {
        revision: 13,
        offered_mime_types: vec!["text/plain".into()],
        entries: Vec::new(),
    };
    assert_eq!(
        supervisor
            .block_on(offer_from_mime_offer(text_only_offer, &tasks))
            .expect("block on text-only probe"),
        None
    );

    let empty_payload_offer = ClipboardMimeOffer {
        revision: 14,
        offered_mime_types: vec!["image/png".into()],
        entries: vec![ClipboardMime {
            mime_type: "image/png".into(),
            bytes: Vec::new(),
        }],
    };
    assert_eq!(
        supervisor
            .block_on(origin_from_mime_offer(empty_payload_offer, &tasks))
            .expect("block on empty origin"),
        None
    );

    supervisor.shutdown();
}
