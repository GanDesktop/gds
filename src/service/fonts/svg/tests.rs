use super::*;

fn sample(path: &Path) -> (SvgFonts, Sources) {
    (
        SvgFonts {
            db: Arc::default(),
            #[cfg(feature = "image-engine")]
            bounds: Mutex::default(),
        },
        Sources {
            environment: Sources::env(),
            paths: vec![(path.to_owned(), Stamp::read(path))],
        },
    )
}

#[test]
fn changed_sources_replace_snapshots_without_invalidating_workers_using_the_previous_generation() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("fonts.conf");
    fs::write(&file, "first").unwrap();
    let cache = Cache::default();
    let now = Instant::now();
    let first = cache.snapshot(now, || sample(&file));
    let reused = cache.snapshot(now + RECHECK, || panic!("unchanged configuration"));
    assert!(Arc::ptr_eq(&first, &reused));
    fs::write(&file, "new configuration").unwrap();
    let refreshed = cache.snapshot(now + RECHECK * 2, || sample(&file));
    assert!(!Arc::ptr_eq(&first, &refreshed));
    drop(cache);
    assert_eq!(Arc::strong_count(&refreshed), 1);
}

#[test]
fn scoped_catalog_is_shared_on_workers_and_restored_after_unwinding() {
    let owner = Arc::new(SystemFonts::default());
    let worker = owner.clone();
    std::thread::spawn(move || {
        worker.scope(|| {
            let inner = SystemFonts::default();
            let _ = std::panic::catch_unwind(|| {
                inner.scope(|| {
                    SystemFonts::with_current(|fonts| assert!(std::ptr::eq(fonts, &inner)));
                    panic!("end nested scope");
                })
            });
            SystemFonts::with_current(|fonts| assert!(std::ptr::eq(fonts, &*worker)));
        });
        assert!(!super::super::ACTIVE.is_set());
    })
    .join()
    .unwrap();
    assert!(owner.ready_svg().is_none());
}

#[test]
fn missing_sans_alias_falls_back_to_an_installed_face() {
    let mut db = Database::new();
    db.load_system_fonts();
    let has_faces = db.faces().next().is_some();
    db.set_sans_serif_family("__missing_gds_test_alias__");
    let query = Query {
        families: &[Family::SansSerif],
        ..Default::default()
    };
    assert!(db.query(&query).is_none());
    set_fallback(&mut db);
    assert_eq!(db.query(&query).is_some(), has_faces);
}
