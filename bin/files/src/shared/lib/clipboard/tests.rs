use super::{
    Clipboard, Error, Identity, Mode, Snapshot, UriSnapshot,
    native::{EncodedSnapshot, EncodedUris, NativeClipboard},
    protocol::{
        CLIPBOARD_ID, GNOME_FILES, KDE_CUT, PORTAL_FILE_TRANSFER, TEXT_PLAIN_MIMES,
        TEXT_PLAIN_UTF8, URI_LIST,
    },
    state::{Cache, OfferContents, OfferProbe, ProbedOffer},
};
use std::{path::PathBuf, sync::Arc};
use zgui::platform::{ClipboardMime, ClipboardMimeOffer};

#[test]
fn closing_windows_and_reinstalling_the_app_isolates_clipboard_offers() {
    use futures_lite::future::block_on;
    use gds::{app::Gds, service::task_manager::Scope};
    use zgui::reactive::{Mounted, install};

    install().expect("install reactive runtime");
    let root = Mounted::new();
    root.with(|| Gds::install(Scope::default()));
    let first_window = Mounted::new();
    let second_window = Mounted::new();
    let old = first_window.with(|| Clipboard::for_application(&Gds::current()));
    let path = PathBuf::from("/tmp/clipboard-root-offer");
    block_on(old.write(Mode::Cut, vec![path.clone()])).expect("write fallback offer");
    first_window.unmount();
    let second = second_window.with(|| Clipboard::for_application(&Gds::current()));
    assert!(second.is_cut(&path));
    second_window.unmount();
    root.unmount();
    assert!(old.snapshot_untracked().is_none());

    let root = Mounted::new();
    let next = root.with(|| Clipboard::for_application(&Gds::install(Scope::default())));
    assert!(!next.can_paste_untracked());
    block_on(next.write(Mode::Copy, vec![path.clone()])).expect("write new offer");
    assert!(matches!(
        block_on(old.write(Mode::Cut, vec![path])),
        Err(Error::Closed)
    ));
    assert_eq!(
        next.snapshot_untracked().expect("new offer").mode,
        Mode::Copy
    );
    root.unmount();
}

#[test]
fn stale_cut_validation_cannot_override_a_newer_intent() {
    let a = PathBuf::from("/tmp/stale-a");
    let b = PathBuf::from("/tmp/stale-b");
    let cut = Snapshot::new(Mode::Cut, vec![a.clone()]).expect("cut snapshot");
    let mut cache = Cache::default();
    cache.record_write(&cut);
    let generation = cache.begin_refresh().expect("validation read");
    assert!(
        cache.begin_refresh().is_none(),
        "only one validation read is in flight"
    );
    let newer = Snapshot::new(Mode::Cut, vec![b.clone()]).expect("newer cut");
    cache.record_write(&newer);
    let validating_generation = cache
        .begin_refresh()
        .expect("the newer intent validates at once");

    assert!(
        !cache.reconcile(
            generation,
            Ok(OfferProbe {
                snapshot: Some(cut),
                uri_snapshot: None,
                remote_copy: false,
                portal_transfer: false,
            }
            .into()),
        )
    );
    assert!(cache.is_cut(&b) && !cache.is_cut(&a));
    assert!(
        cache.begin_refresh().is_none(),
        "a stale completion must not release the newer read"
    );
    assert!(
        !cache.reconcile(
            validating_generation,
            Ok(OfferProbe {
                snapshot: Some(newer),
                uri_snapshot: None,
                remote_copy: false,
                portal_transfer: false,
            }
            .into()),
        )
    );
    assert!(cache.is_cut(&b));
}

#[test]
fn shared_snapshot_removal_preserves_order_and_rejects_replaced_identity() {
    let paths: Vec<PathBuf> = (0..512)
        .map(|index| PathBuf::from(format!("/tmp/clip-{index}")))
        .collect();
    let removed = PathBuf::from("/tmp/clip-257");
    let expected = Arc::new(Snapshot::new(Mode::Copy, paths.clone()).expect("copy snapshot"));
    let current = expected.as_ref().clone();

    let remaining = expected
        .excluding(&current, std::slice::from_ref(&removed))
        .expect("matching snapshot removes target entry");
    assert_eq!(remaining.len(), paths.len() - 1);
    assert!(!remaining.contains(&removed));
    assert_eq!(remaining[256], PathBuf::from("/tmp/clip-256"));
    assert_eq!(remaining[257], PathBuf::from("/tmp/clip-258"));
    assert!(
        expected
            .excluding(&current, &[PathBuf::from("/tmp/not-in-clipboard")])
            .is_none(),
        "absent paths must not republish an unchanged offer"
    );

    let replaced = Snapshot::new(Mode::Copy, paths.clone()).expect("newer copy with same paths");
    assert!(
        expected
            .excluding(&replaced, std::slice::from_ref(&removed))
            .is_none(),
        "a newer offer with the same paths has a distinct identity and must not be overwritten"
    );

    let foreign = Snapshot {
        mode: Mode::Copy,
        paths,
        identity: Identity(None),
    };
    assert!(
        expected
            .excluding(&foreign, std::slice::from_ref(&removed))
            .is_none(),
        "a foreign clipboard offer must not be overwritten"
    );
}

#[test]
fn multi_mime_offers_preserve_intent_identity_and_ignore_plain_uri_text() {
    let snapshot =
        Snapshot::new(Mode::Cut, vec![PathBuf::from("/tmp/a b#%.txt")]).expect("selection");
    let EncodedSnapshot {
        snapshot: written,
        entries,
    } = NativeClipboard::encode_snapshot(&snapshot).expect("encoded offer");
    assert_eq!(written, snapshot);
    for expected_mime in [URI_LIST, GNOME_FILES, KDE_CUT, CLIPBOARD_ID]
        .into_iter()
        .chain(TEXT_PLAIN_MIMES)
    {
        assert!(
            entries.iter().any(|entry| entry.mime_type == expected_mime),
            "missing expected MIME {expected_mime}"
        );
    }
    for text_mime in TEXT_PLAIN_MIMES {
        let plain = entries
            .iter()
            .find(|entry| entry.mime_type == text_mime)
            .expect("plain text fallback entry");
        assert_eq!(plain.bytes, b"/tmp/a b#%.txt");
    }

    let offered_mime_types = entries
        .iter()
        .map(|entry| entry.mime_type.clone())
        .collect();
    let mut offer = ClipboardMimeOffer {
        revision: 7,
        offered_mime_types,
        entries,
    };
    assert_eq!(
        NativeClipboard::decode_snapshot(&offer).expect("owned cut"),
        Some(snapshot.clone())
    );
    offer
        .entries
        .retain(|entry| entry.mime_type != CLIPBOARD_ID);
    let foreign = NativeClipboard::decode_snapshot(&offer)
        .expect("GNOME cut")
        .expect("files");
    assert_eq!(foreign.mode, Mode::Cut);
    assert_eq!(foreign.paths, snapshot.paths);
    assert!(!foreign.can_cancel());

    offer.entries.retain(|entry| entry.mime_type != GNOME_FILES);
    assert_eq!(
        NativeClipboard::decode_snapshot(&offer).expect("KDE cut"),
        Some(foreign)
    );

    offer.entries = vec![ClipboardMime::new(TEXT_PLAIN_UTF8, b"file:///tmp/a")];
    assert!(
        NativeClipboard::decode_snapshot(&offer)
            .expect("ordinary text")
            .is_none()
    );
}

#[test]
fn remote_file_offers_preserve_cut_intent_without_becoming_local_paths() {
    let offer = ClipboardMimeOffer {
        revision: 4,
        offered_mime_types: vec![GNOME_FILES.to_owned()],
        entries: vec![ClipboardMime::new(
            GNOME_FILES,
            b"cut\nsftp://example.com/home/user/a%20b",
        )],
    };
    let decoded = NativeClipboard::decode_uris(&offer)
        .expect("URI format")
        .expect("offer");
    assert_eq!(decoded.mode, Mode::Cut);
    assert_eq!(decoded.uris, ["sftp://example.com/home/user/a%20b"]);
    assert!(!decoded.can_cancel());
    assert!(matches!(
        NativeClipboard::decode_snapshot(&offer),
        Err(Error::InvalidUri(_))
    ));
}

#[test]
fn remote_cut_uris_round_trip_with_identity_and_partial_cas_cleanup() {
    let u1 = "sftp://example.com/srv/a.txt".to_owned();
    let u2 = "sftp://example.com/srv/b.txt".to_owned();
    let snapshot = UriSnapshot::new(Mode::Cut, vec![u1.clone(), u2.clone()]);
    let EncodedUris {
        snapshot: written,
        copyable,
        entries,
    } = NativeClipboard::encode_uris(&snapshot).expect("encode remote cut");
    assert!(copyable);
    assert_eq!(written.mode, Mode::Cut);
    assert!(written.can_cancel());
    assert!(
        entries
            .iter()
            .any(|e| e.mime_type == GNOME_FILES && e.bytes.starts_with(b"cut\n"))
    );
    assert!(
        entries
            .iter()
            .any(|e| e.mime_type == KDE_CUT && e.bytes == b"1")
    );
    assert!(entries.iter().any(|e| e.mime_type == CLIPBOARD_ID));

    let offer = ClipboardMimeOffer {
        revision: 12,
        offered_mime_types: entries.iter().map(|e| e.mime_type.clone()).collect(),
        entries,
    };
    let decoded = NativeClipboard::decode_uris(&offer)
        .expect("decode uris")
        .expect("uri snapshot");
    assert_eq!(decoded, written);

    let probed = Clipboard::interpret_offer(&offer).expect("interpret remote cut offer");
    let mut cache = Cache::default();
    let generation = cache.begin_refresh().expect("refresh");
    assert!(cache.reconcile(generation, Ok(probed)));
    assert!(cache.can_paste());
    assert!(cache.is_cut_uri(&u1));
    assert!(cache.is_cut_uri(&u2));

    // Partial CAS cleanup keeps failed/skipped URI on the clipboard.
    let remaining = written
        .remaining_after(&decoded, std::slice::from_ref(&u1))
        .expect("partial remaining");
    assert_eq!(remaining, vec![u2.clone()]);

    cache.note_uris_pasted(&written, std::slice::from_ref(&u1));
    assert!(!cache.is_cut_uri(&u1));
    assert!(cache.is_cut_uri(&u2));

    // Newer clipboard write with distinct identity must never be overwritten by stale CAS.
    let newer = UriSnapshot::new(Mode::Cut, vec![u1.clone(), u2.clone()]);
    assert!(
        written
            .remaining_after(&newer, std::slice::from_ref(&u1))
            .is_none()
    );

    // Foreign remote cut without CLIPBOARD_ID cannot be cleared via CAS.
    let foreign = UriSnapshot {
        mode: Mode::Cut,
        uris: vec![u1.clone()],
        identity: Identity(None),
    };
    assert!(
        foreign
            .remaining_after(&foreign, std::slice::from_ref(&u1))
            .is_none()
    );
}

#[test]
fn local_unfocused_fallback_tracks_baseline_revision_until_platform_changes() {
    let path = PathBuf::from("/tmp/headless-cut");
    let snapshot = Snapshot::new(Mode::Cut, vec![path.clone()]).expect("cut snapshot");
    let mut cache = Cache::default();
    cache.record_local_write(&snapshot, Some(3));

    assert!(cache.is_local_fallback());
    assert!(cache.fallback_matches_platform(Some(3)));
    assert!(!cache.fallback_matches_platform(Some(4)));
    assert!(!cache.fallback_matches_platform(None));
    assert!(cache.is_cut(&path));
    assert!(cache.can_paste());

    let gen1 = cache.begin_refresh().expect("refresh starts");
    assert!(cache.reconcile(gen1, Ok(ProbedOffer::Empty)));
    assert!(!cache.is_local_fallback());
    assert!(!cache.can_paste());
}

#[test]
fn portal_file_transfer_offer_enables_paste_without_consuming_payload() {
    let offer = ClipboardMimeOffer {
        revision: 9,
        offered_mime_types: vec![PORTAL_FILE_TRANSFER.to_owned()],
        entries: Vec::new(),
    };
    let probed = Clipboard::interpret_offer(&offer).expect("portal offer");
    assert_eq!(
        probed,
        ProbedOffer::Available(OfferContents {
            snapshot: None,
            uri_snapshot: None,
            remote_copy: false,
            portal_transfer: true,
        })
    );

    let mut cache = Cache::default();
    let gen1 = cache.begin_refresh().expect("refresh starts");
    assert!(cache.reconcile(gen1, Ok(probed.clone())));
    assert!(cache.can_paste());
    assert!(cache.current().is_none());

    // Repeated unchanged refresh stays idempotent.
    let gen2 = cache.begin_refresh().expect("second refresh starts");
    assert!(!cache.reconcile(gen2, Ok(probed)));
    assert!(cache.can_paste());

    // Clearing the clipboard clears portal paste readiness.
    let gen3 = cache.begin_refresh().expect("third refresh starts");
    assert!(cache.reconcile(gen3, Ok(ProbedOffer::Empty)));
    assert!(!cache.can_paste());
}

#[test]
fn portal_file_transfer_survives_unreadable_uri_offer() {
    let offer = ClipboardMimeOffer {
        revision: 10,
        offered_mime_types: vec![GNOME_FILES.to_owned(), PORTAL_FILE_TRANSFER.to_owned()],
        entries: vec![ClipboardMime::new(GNOME_FILES, b"\xff\xfe")],
    };
    assert!(NativeClipboard::decode_uris(&offer).is_err());
    let probed = Clipboard::interpret_offer(&offer)
        .expect("portal fallback must stay reachable when URI offer is unreadable");
    assert_eq!(
        probed,
        ProbedOffer::Available(OfferContents {
            snapshot: None,
            uri_snapshot: None,
            remote_copy: false,
            portal_transfer: true,
        })
    );
}
