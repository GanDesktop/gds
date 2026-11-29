use std::path::Path;
use std::time::{Duration, Instant};

use image::{ImageBuffer, Rgba};
use tempfile::TempDir;
use zgui::reactive::{Mounted, flush, install};

use super::{Cache, Options, State};
use crate::service::file_inspection::{Kind, Request, Source};
use crate::service::task_manager::Supervisor;

fn write_test_png(dir: &Path, name: &str, color: [u8; 4], size: u32) -> Source {
    let path = dir.join(name);
    let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_fn(size, size, |_, _| Rgba(color));
    img.save(&path).expect("write PNG fixture");
    let len = std::fs::metadata(&path).expect("stat PNG fixture").len();
    Source {
        path,
        kind: Kind::Image,
        mime: None,
        mime_ancestors: Vec::new(),
        size: Some(len),
        modified: None,
    }
}

fn drive_until(mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !predicate() {
        assert!(
            Instant::now() < deadline,
            "async inspection worker timed out"
        );
        flush();
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn async_worker_decodes_png_thumbnail_and_metadata_for_real_image() {
    install().ok();
    let supervisor = Supervisor::new(true).expect("start supervisor");
    let dir = TempDir::new().expect("tempdir");
    let source = write_test_png(dir.path(), "sample.png", [24, 144, 220, 255], 32);

    let scope = Mounted::new();
    scope.with(|| {
        let cache = Cache::with_scope(supervisor.scope(), Options::default());
        let initial = cache.snapshot(&source, Request::Both);
        assert!(matches!(initial.thumbnail, State::Loading));
        assert!(matches!(initial.metadata, State::Loading));

        drive_until(|| {
            matches!(
                cache.peek(&source),
                Some(ref snap)
                    if matches!(snap.thumbnail, State::Ready(_))
                        && matches!(snap.metadata, State::Ready(_))
            )
        });

        let ready = cache.peek(&source).expect("cached snapshot");
        match ready.thumbnail {
            State::Ready(bytes) => assert!(bytes.url().starts_with("zgui-bytes:")),
            _ => panic!("expected Ready thumbnail ImageBytes"),
        }
        assert!(cache.byte_usage() > 0);
        assert_eq!(cache.running_count(), 0);
        assert_eq!(cache.pending_count(), 0);
    });
    scope.unmount();
    supervisor.shutdown();
}

#[test]
fn lru_eviction_and_byte_budget_drop_oldest_entries() {
    install().ok();
    let supervisor = Supervisor::new(true).expect("start supervisor");
    let dir = TempDir::new().expect("tempdir");
    let src_a = write_test_png(dir.path(), "a.png", [200, 10, 10, 255], 32);
    let src_b = write_test_png(dir.path(), "b.png", [10, 200, 10, 255], 32);
    let src_c = write_test_png(dir.path(), "c.png", [10, 10, 200, 255], 32);

    let scope = Mounted::new();
    scope.with(|| {
        let opts = Options {
            capacity: 2,
            workers: 1,
            ..Options::default()
        };
        let cache = Cache::with_scope(supervisor.scope(), opts);

        for src in [&src_a, &src_b, &src_c] {
            let _ = cache.snapshot(src, Request::Thumbnail);
            drive_until(|| {
                matches!(
                    cache.peek(src),
                    Some(ref snap) if matches!(snap.thumbnail, State::Ready(_))
                )
            });
        }

        assert_eq!(cache.entry_count(), 2);
        assert!(
            cache.peek(&src_a).is_none(),
            "oldest entry should be evicted"
        );
        assert!(cache.peek(&src_b).is_some());
        assert!(cache.peek(&src_c).is_some());

        let total_for_two = cache.byte_usage();
        cache.set_options(Options {
            capacity: 16,
            byte_budget: total_for_two.saturating_sub(1),
            workers: 1,
            ..Options::default()
        });
        assert_eq!(cache.entry_count(), 1);
        assert!(cache.peek(&src_b).is_none());
        assert!(cache.peek(&src_c).is_some());
    });
    scope.unmount();
    supervisor.shutdown();
}

#[test]
fn scoped_cache_runs_through_task_manager_supervisor() {
    install().ok();
    let supervisor = Supervisor::new(true).expect("start supervisor");
    let dir = TempDir::new().expect("tempdir");
    let source = write_test_png(dir.path(), "scoped.png", [40, 180, 120, 255], 32);

    let scope = Mounted::new();
    scope.with(|| {
        let cache = Cache::with_scope(supervisor.scope(), Options::default());
        let initial = cache.snapshot(&source, Request::Thumbnail);
        assert!(matches!(initial.thumbnail, State::Loading));

        drive_until(|| {
            matches!(
                cache.peek(&source),
                Some(ref snap) if matches!(snap.thumbnail, State::Ready(_))
            )
        });
    });
    scope.unmount();
    supervisor.shutdown();
}

#[test]
fn oversized_source_reports_too_large_state_and_clear_resets() {
    install().ok();
    let supervisor = Supervisor::new(true).expect("start supervisor");
    let dir = TempDir::new().expect("tempdir");
    let source = write_test_png(dir.path(), "large.png", [90, 90, 90, 255], 32);

    let scope = Mounted::new();
    scope.with(|| {
        let mut opts = Options::default();
        opts.inspection.max_thumbnail_source_bytes = 8;
        let cache = Cache::with_scope(supervisor.scope(), opts);
        let _ = cache.snapshot(&source, Request::Thumbnail);

        drive_until(|| {
            matches!(
                cache.peek(&source),
                Some(ref snap) if matches!(snap.thumbnail, State::TooLarge)
            )
        });

        cache.clear();
        assert_eq!(cache.entry_count(), 0);
        assert_eq!(cache.byte_usage(), 0);
    });
    scope.unmount();
    supervisor.shutdown();
}

#[test]
fn concurrent_request_upgrade_completes_both_metadata_and_thumbnail() {
    install().ok();
    let supervisor = Supervisor::new(true).expect("start supervisor");
    let dir = TempDir::new().expect("tempdir");
    let source = write_test_png(dir.path(), "upgrade.png", [64, 128, 255, 255], 32);

    let scope = Mounted::new();
    scope.with(|| {
        let cache = Cache::with_scope(
            supervisor.scope(),
            Options {
                workers: 1,
                ..Options::default()
            },
        );
        let first = cache.request(&source, Request::Metadata);
        assert!(matches!(first.metadata, State::Loading));
        assert!(matches!(first.thumbnail, State::NotRequested));

        let second = cache.request(&source, Request::Thumbnail);
        assert!(matches!(second.thumbnail, State::Loading));

        drive_until(|| {
            matches!(
                cache.peek(&source),
                Some(ref snap)
                    if matches!(snap.metadata, State::Ready(_))
                        && matches!(snap.thumbnail, State::Ready(_))
            )
        });
    });
    scope.unmount();
    supervisor.shutdown();
}

#[cfg(unix)]
fn write_executable_script(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt as _;

    let path = dir.join(name);
    std::fs::write(&path, body).expect("write helper script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
        .expect("chmod +x helper script");
    path
}

#[cfg(unix)]
fn write_fake_video_source(dir: &Path, name: &str) -> Source {
    let path = dir.join(name);
    std::fs::write(&path, b"not-a-real-mp4-for-mock-thumbnailer").expect("write mock video");
    let meta = std::fs::metadata(&path).expect("stat mock video");
    Source {
        path,
        kind: Kind::Video,
        mime: Some(std::sync::Arc::from("video/mp4")),
        mime_ancestors: Vec::new(),
        size: Some(meta.len()),
        modified: meta.modified().ok(),
    }
}

#[cfg(unix)]
#[test]
fn transient_external_timeout_auto_retries_once_and_recovers() {
    use std::sync::Arc;

    use crate::service::file_inspection::{
        ExternalThumbnailers, SandboxMode, invalidate_thumbnail_cache,
    };

    install().ok();
    let supervisor = Supervisor::new(true).expect("start supervisor");
    let dir = TempDir::new().expect("tempdir");
    let fixture = write_test_png(dir.path(), "fixture.png", [30, 160, 210, 255], 16);
    let source = write_fake_video_source(dir.path(), "timeout_once.mp4");
    let counter = dir.path().join("attempts");
    let script = write_executable_script(
        dir.path(),
        "flaky-thumb.sh",
        &format!(
            "#!/bin/sh\ncount=0\nif [ -f \"{}\" ]; then count=$(cat \"{}\"); fi\ncount=$((count + 1))\necho \"$count\" > \"{}\"\nif [ \"$count\" -eq 1 ]; then sleep 3; fi\ncp \"{}\" \"$2\"\n",
            counter.display(),
            counter.display(),
            counter.display(),
            fixture.path.display(),
        ),
    );
    let external = ExternalThumbnailers::from_specs_for_test(
        SandboxMode::Unsandboxed,
        "flaky-timeout",
        script.clone(),
        vec![
            script.display().to_string(),
            "%i".to_owned(),
            "%o".to_owned(),
        ],
        vec!["video/mp4".to_owned()],
        false,
    );

    let scope = Mounted::new();
    scope.with(|| {
        let mut opts = Options {
            workers: 1,
            ..Options::default()
        };
        opts.inspection.external_thumbnail_timeout = Duration::from_secs(1);
        opts.inspection.external_thumbnailers = Some(Arc::new(external));
        let cache = Cache::with_scope(supervisor.scope(), opts);

        let initial = cache.snapshot(&source, Request::Thumbnail);
        assert!(matches!(initial.thumbnail, State::Loading));

        let deadline = Instant::now() + Duration::from_secs(6);
        while !matches!(
            cache.peek(&source),
            Some(ref snap) if matches!(snap.thumbnail, State::Ready(_))
        ) {
            assert!(
                Instant::now() < deadline,
                "expected transient timeout to auto-retry and recover to Ready"
            );
            flush();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            std::fs::read_to_string(&counter)
                .expect("read attempts")
                .trim(),
            "2"
        );
    });
    scope.unmount();
    supervisor.shutdown();
    invalidate_thumbnail_cache(&source.path);
}

#[cfg(unix)]
#[test]
fn repeated_transient_timeouts_settle_failed_and_recover_on_retry_failed_in() {
    use std::sync::Arc;

    use crate::service::file_inspection::{
        ExternalThumbnailers, SandboxMode, invalidate_thumbnail_cache,
    };

    install().ok();
    let supervisor = Supervisor::new(true).expect("start supervisor");
    let dir = TempDir::new().expect("tempdir");
    let fixture = write_test_png(dir.path(), "fixture.png", [210, 120, 40, 255], 16);
    let source = write_fake_video_source(dir.path(), "timeout_twice.mp4");
    let counter = dir.path().join("attempts");
    let script = write_executable_script(
        dir.path(),
        "twice-timeout.sh",
        &format!(
            "#!/bin/sh\ncount=0\nif [ -f \"{}\" ]; then count=$(cat \"{}\"); fi\ncount=$((count + 1))\necho \"$count\" > \"{}\"\nif [ \"$count\" -le 2 ]; then sleep 3; fi\ncp \"{}\" \"$2\"\n",
            counter.display(),
            counter.display(),
            counter.display(),
            fixture.path.display(),
        ),
    );
    let external = ExternalThumbnailers::from_specs_for_test(
        SandboxMode::Unsandboxed,
        "twice-timeout",
        script.clone(),
        vec![
            script.display().to_string(),
            "%i".to_owned(),
            "%o".to_owned(),
        ],
        vec!["video/mp4".to_owned()],
        false,
    );

    let scope = Mounted::new();
    scope.with(|| {
        let mut opts = Options {
            workers: 1,
            ..Options::default()
        };
        opts.inspection.external_thumbnail_timeout = Duration::from_secs(1);
        opts.inspection.external_thumbnailers = Some(Arc::new(external));
        let cache = Cache::with_scope(supervisor.scope(), opts);

        let _ = cache.snapshot(&source, Request::Thumbnail);
        let deadline = Instant::now() + Duration::from_secs(8);
        while !matches!(
            cache.peek(&source),
            Some(ref snap) if matches!(snap.thumbnail, State::Failed(_))
        ) {
            assert!(
                Instant::now() < deadline,
                "expected repeated transient timeouts to settle in State::Failed"
            );
            flush();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            std::fs::read_to_string(&counter)
                .expect("read attempts")
                .trim(),
            "2",
            "auto-retry must be bounded to 1 retry (2 total attempts)"
        );

        // Refreshing the directory clears failed entries so the next read retries cleanly.
        cache.retry_failed_in(dir.path());
        assert!(cache.peek(&source).is_none());

        let retried = cache.snapshot(&source, Request::Thumbnail);
        assert!(matches!(retried.thumbnail, State::Loading));
        drive_until(|| {
            matches!(
                cache.peek(&source),
                Some(ref snap) if matches!(snap.thumbnail, State::Ready(_))
            )
        });
        assert_eq!(
            std::fs::read_to_string(&counter)
                .expect("read attempts")
                .trim(),
            "3"
        );
    });
    scope.unmount();
    supervisor.shutdown();
    invalidate_thumbnail_cache(&source.path);
}

#[cfg(unix)]
#[test]
fn invalidate_other_path_does_not_strand_unrelated_in_flight_job() {
    use std::sync::Arc;

    use crate::service::file_inspection::{
        ExternalThumbnailers, SandboxMode, invalidate_thumbnail_cache,
    };

    install().ok();
    let supervisor = Supervisor::new(true).expect("start supervisor");
    let dir = TempDir::new().expect("tempdir");
    let fixture = write_test_png(dir.path(), "fixture.png", [60, 200, 90, 255], 16);
    let other = write_test_png(dir.path(), "other.png", [180, 50, 50, 255], 16);
    let source = write_fake_video_source(dir.path(), "in_flight.mp4");
    let script = write_executable_script(
        dir.path(),
        "slow-ok.sh",
        &format!(
            "#!/bin/sh\nsleep 0.15\ncp \"{}\" \"$2\"\n",
            fixture.path.display()
        ),
    );
    let external = ExternalThumbnailers::from_specs_for_test(
        SandboxMode::Unsandboxed,
        "slow-ok",
        script.clone(),
        vec![
            script.display().to_string(),
            "%i".to_owned(),
            "%o".to_owned(),
        ],
        vec!["video/mp4".to_owned()],
        false,
    );

    let scope = Mounted::new();
    scope.with(|| {
        let mut opts = Options {
            workers: 2,
            ..Options::default()
        };
        opts.inspection.external_thumbnailers = Some(Arc::new(external));
        let cache = Cache::with_scope(supervisor.scope(), opts);

        let initial = cache.snapshot(&source, Request::Thumbnail);
        assert!(matches!(initial.thumbnail, State::Loading));
        assert_eq!(cache.running_count(), 1);

        // Invalidating an unrelated path must not discard or strand the running job.
        cache.invalidate(&other.path);

        drive_until(|| {
            matches!(
                cache.peek(&source),
                Some(ref snap) if matches!(snap.thumbnail, State::Ready(_))
            )
        });
    });
    scope.unmount();
    supervisor.shutdown();
    invalidate_thumbnail_cache(&source.path);
}

#[cfg(unix)]
fn fake_video_source_path(dir: &Path, name: &str) -> Source {
    Source {
        path: dir.join(name),
        kind: Kind::Video,
        mime: Some(std::sync::Arc::from("video/mp4")),
        mime_ancestors: Vec::new(),
        size: Some(64),
        modified: None,
    }
}

#[cfg(unix)]
#[test]
fn rapid_unwatched_requests_evict_stale_pending_and_stay_bounded() {
    use std::sync::Arc;

    use crate::service::file_inspection::{
        ExternalThumbnailers, SandboxMode, invalidate_thumbnail_cache,
    };

    install().ok();
    let supervisor = Supervisor::new(true).expect("start supervisor");
    let dir = TempDir::new().expect("tempdir");
    let blocker = write_fake_video_source(dir.path(), "slow_0000.mp4");
    let started = dir.path().join("started");
    let script = write_executable_script(
        dir.path(),
        "block-forever.sh",
        &format!(
            "#!/bin/sh\necho started > \"{}\"\nexec sleep 30\n",
            started.display()
        ),
    );
    let external = ExternalThumbnailers::from_specs_for_test(
        SandboxMode::Unsandboxed,
        "block-forever",
        script.clone(),
        vec![
            script.display().to_string(),
            "%i".to_owned(),
            "%o".to_owned(),
        ],
        vec!["video/mp4".to_owned()],
        false,
    );

    let scope = Mounted::new();
    scope.with(|| {
        let capacity = 64;
        let mut opts = Options {
            capacity,
            workers: 1,
            ..Options::default()
        };
        opts.inspection.external_thumbnail_timeout = Duration::from_secs(30);
        opts.inspection.external_thumbnailers = Some(Arc::new(external));
        let cache = Cache::with_scope(supervisor.scope(), opts);

        let _ = cache.request(&blocker, Request::Thumbnail);
        drive_until(|| started.exists());
        assert_eq!(cache.running_count(), 1);

        // Enqueue 1,500 distinct unwatched video sources while the single worker is busy;
        // `trim()` must bound queued unwatched work in amortized O(1) without stalling the UI thread.
        let started_at = Instant::now();
        for idx in 1..=1_500 {
            let src = fake_video_source_path(dir.path(), &format!("slow_{idx:04}.mp4"));
            let _ = cache.request(&src, Request::Thumbnail);
        }
        let elapsed = started_at.elapsed();

        assert!(
            cache.entry_count() <= capacity,
            "entry count {} exceeded capacity {capacity}",
            cache.entry_count()
        );
        assert!(
            cache.pending_count() <= capacity,
            "pending count {} exceeded capacity {capacity}",
            cache.pending_count()
        );
        assert_eq!(cache.running_count(), 1);
        assert!(
            elapsed < Duration::from_secs(2),
            "enqueueing 1,500 requests took {elapsed:?}; expected amortized O(1)"
        );

        cache.clear();
        assert_eq!(cache.entry_count(), 0);
        assert_eq!(cache.pending_count(), 0);
        assert_eq!(cache.running_count(), 0);
    });
    scope.unmount();
    supervisor.shutdown();
    invalidate_thumbnail_cache(&blocker.path);
}

#[cfg(unix)]
#[test]
fn sliding_viewport_cancels_offscreen_external_thumbnailers_and_completes_visible() {
    use std::sync::Arc;

    use crate::service::file_inspection::{
        ExternalThumbnailers, SandboxMode, invalidate_thumbnail_cache,
    };

    install().ok();
    let supervisor = Supervisor::new(true).expect("start supervisor");
    let dir = TempDir::new().expect("tempdir");
    let fixture = write_test_png(dir.path(), "fixture.png", [40, 180, 240, 255], 16);
    let started_log = dir.path().join("started.log");
    let script = write_executable_script(
        dir.path(),
        "viewport-thumb.sh",
        &format!(
            "#!/bin/sh\nbase=$(basename \"$1\")\ncase \"$base\" in\n  visible_*)\n    cp \"{}\" \"$2\"\n    ;;\n  *)\n    echo \"$base\" >> \"{}\"\n    exec sleep 30\n    ;;\nesac\n",
            fixture.path.display(),
            started_log.display(),
        ),
    );
    let external = ExternalThumbnailers::from_specs_for_test(
        SandboxMode::Unsandboxed,
        "viewport-thumb",
        script.clone(),
        vec![
            script.display().to_string(),
            "%i".to_owned(),
            "%o".to_owned(),
        ],
        vec!["video/mp4".to_owned()],
        false,
    );

    let initial_slow: Vec<Source> = (0..16)
        .map(|i| write_fake_video_source(dir.path(), &format!("slow_{i:04}.mp4")))
        .collect();
    let visible: Vec<Source> = (0..16)
        .map(|i| write_fake_video_source(dir.path(), &format!("visible_{i:04}.mp4")))
        .collect();

    let scope = Mounted::new();
    scope.with(|| {
        let mut opts = Options {
            capacity: 64,
            workers: 2,
            ..Options::default()
        };
        opts.inspection.external_thumbnail_timeout = Duration::from_secs(30);
        opts.inspection.external_thumbnailers = Some(Arc::new(external));
        let cache = Cache::with_scope(supervisor.scope(), opts);

        // Mount initial viewport full of slow external thumbnailers.
        let mut mounted: Vec<_> = initial_slow
            .iter()
            .map(|src| {
                let sub = cache.subscribe(src.clone(), Request::Thumbnail);
                let _ = sub.snapshot();
                sub
            })
            .collect();

        drive_until(|| {
            std::fs::read_to_string(&started_log)
                .map(|body| body.lines().count() >= 2)
                .unwrap_or(false)
        });
        assert_eq!(cache.running_count(), 2);
        assert_eq!(cache.pending_count(), 14);

        // Rapidly scroll past hundreds of off-screen tiles, dropping old subscriptions as we go.
        for window_start in (16..400).step_by(16) {
            mounted.clear();
            mounted = (window_start..window_start + 16)
                .map(|i| {
                    let src = fake_video_source_path(dir.path(), &format!("slow_{i:04}.mp4"));
                    let sub = cache.subscribe(src, Request::Thumbnail);
                    let _ = sub.snapshot();
                    sub
                })
                .collect();
        }

        // Land on the visible tiles at the bottom of the directory.
        mounted.clear();
        mounted = visible
            .iter()
            .map(|src| {
                let sub = cache.subscribe(src.clone(), Request::Thumbnail);
                let _ = sub.snapshot();
                sub
            })
            .collect();

        assert!(
            cache.pending_count() <= visible.len(),
            "off-screen slow jobs should be pruned from pending, got {}",
            cache.pending_count()
        );

        // All visible tiles must complete promptly without waiting 30s for cancelled slow jobs.
        drive_until(|| {
            visible.iter().all(|src| {
                matches!(
                    cache.peek(src),
                    Some(ref snap) if matches!(snap.thumbnail, State::Ready(_))
                )
            })
        });
        assert_eq!(cache.running_count(), 0);
        assert_eq!(cache.pending_count(), 0);
        drop(mounted);
    });
    scope.unmount();
    supervisor.shutdown();
    for src in initial_slow.iter().chain(&visible) {
        invalidate_thumbnail_cache(&src.path);
    }
}

#[cfg(unix)]
#[test]
fn scroll_back_during_cancellation_re_enqueues_and_completes() {
    use std::sync::Arc;

    use crate::service::file_inspection::{
        ExternalThumbnailers, SandboxMode, invalidate_thumbnail_cache,
    };

    install().ok();
    let supervisor = Supervisor::new(true).expect("start supervisor");
    let dir = TempDir::new().expect("tempdir");
    let fixture = write_test_png(dir.path(), "fixture.png", [120, 210, 60, 255], 16);
    let source = write_fake_video_source(dir.path(), "reenter.mp4");
    let counter = dir.path().join("attempts");
    let started = dir.path().join("first_started");
    let script = write_executable_script(
        dir.path(),
        "reenter-thumb.sh",
        &format!(
            "#!/bin/sh\ncount=0\nif [ -f \"{}\" ]; then count=$(cat \"{}\"); fi\ncount=$((count + 1))\necho \"$count\" > \"{}\"\nif [ \"$count\" -eq 1 ]; then echo started > \"{}\"; exec sleep 30; fi\ncp \"{}\" \"$2\"\n",
            counter.display(),
            counter.display(),
            counter.display(),
            started.display(),
            fixture.path.display(),
        ),
    );
    let external = ExternalThumbnailers::from_specs_for_test(
        SandboxMode::Unsandboxed,
        "reenter-thumb",
        script.clone(),
        vec![
            script.display().to_string(),
            "%i".to_owned(),
            "%o".to_owned(),
        ],
        vec!["video/mp4".to_owned()],
        false,
    );

    let scope = Mounted::new();
    scope.with(|| {
        let mut opts = Options {
            workers: 1,
            ..Options::default()
        };
        opts.inspection.external_thumbnail_timeout = Duration::from_secs(30);
        opts.inspection.external_thumbnailers = Some(Arc::new(external));
        let cache = Cache::with_scope(supervisor.scope(), opts);

        let sub1 = cache.subscribe(source.clone(), Request::Thumbnail);
        assert!(matches!(sub1.snapshot().thumbnail, State::Loading));
        drive_until(|| started.exists());
        assert_eq!(cache.running_count(), 1);

        // Unmount (cancels running external helper) and immediately scroll back before reaping finishes.
        drop(sub1);
        let sub2 = cache.subscribe(source.clone(), Request::Thumbnail);
        assert!(matches!(sub2.snapshot().thumbnail, State::Loading));

        drive_until(|| {
            matches!(
                cache.peek(&source),
                Some(ref snap) if matches!(snap.thumbnail, State::Ready(_))
            )
        });
        assert_eq!(
            std::fs::read_to_string(&counter)
                .expect("read attempts")
                .trim(),
            "2"
        );
        drop(sub2);
    });
    scope.unmount();
    supervisor.shutdown();
    invalidate_thumbnail_cache(&source.path);
}

#[test]
fn per_source_subscriptions_and_metadata_triggers_do_not_cross_notify() {
    use std::cell::Cell;
    use std::rc::Rc;

    use zgui::reactive::RenderEffect;

    install().ok();
    let supervisor = Supervisor::new(true).expect("start supervisor");
    let dir = TempDir::new().expect("tempdir");
    let src_a = write_test_png(dir.path(), "a.png", [220, 40, 40, 255], 16);
    let src_b = write_test_png(dir.path(), "b.png", [40, 220, 40, 255], 16);
    let src_c = write_test_png(dir.path(), "c.png", [40, 40, 220, 255], 16);

    let scope = Mounted::new();
    scope.with(|| {
        let cache = Cache::with_scope(
            supervisor.scope(),
            Options {
                workers: 2,
                ..Options::default()
            },
        );

        let runs_a = Rc::new(Cell::new(0usize));
        let runs_b = Rc::new(Cell::new(0usize));
        let runs_c = Rc::new(Cell::new(0usize));

        let sub_b = cache.subscribe(src_b.clone(), Request::Thumbnail);
        let runs_b_fx = Rc::clone(&runs_b);
        let _fx_b = RenderEffect::new(move |_| {
            runs_b_fx.set(runs_b_fx.get() + 1);
            let _ = sub_b.snapshot();
        });

        let cache_c = cache.clone();
        let src_c_fx = src_c.clone();
        let runs_c_fx = Rc::clone(&runs_c);
        let _fx_c = RenderEffect::new(move |_| {
            runs_c_fx.set(runs_c_fx.get() + 1);
            let _ = cache_c.request(&src_c_fx, Request::Metadata);
        });

        drive_until(|| {
            matches!(
                cache.peek(&src_b),
                Some(ref snap) if matches!(snap.thumbnail, State::Ready(_))
            ) && matches!(
                cache.peek(&src_c),
                Some(ref snap) if matches!(snap.metadata, State::Ready(_))
            )
        });
        flush();
        let b_settled = runs_b.get();
        let c_settled = runs_c.get();

        // Now subscribe to an unrelated thumbnail source A and let it finish.
        let sub_a = cache.subscribe(src_a.clone(), Request::Thumbnail);
        let runs_a_fx = Rc::clone(&runs_a);
        let _fx_a = RenderEffect::new(move |_| {
            runs_a_fx.set(runs_a_fx.get() + 1);
            let _ = sub_a.snapshot();
        });

        drive_until(|| {
            matches!(
                cache.peek(&src_a),
                Some(ref snap) if matches!(snap.thumbnail, State::Ready(_))
            )
        });
        flush();

        assert!(
            runs_a.get() >= 2,
            "observer A should re-run on Ready, got {}",
            runs_a.get()
        );
        assert_eq!(
            runs_b.get(),
            b_settled,
            "unrelated thumbnail observer B must not re-run when A completes"
        );
        assert_eq!(
            runs_c.get(),
            c_settled,
            "metadata-only observer C must not re-run when thumbnail A completes"
        );
    });
    scope.unmount();
    supervisor.shutdown();
}

#[cfg(unix)]
#[test]
fn metadata_lane_completes_while_external_thumbnailer_occupies_worker() {
    use std::sync::Arc;

    use crate::service::file_inspection::{
        ExternalThumbnailers, SandboxMode, invalidate_thumbnail_cache,
    };

    install().ok();
    let supervisor = Supervisor::new(true).expect("start supervisor");
    let dir = TempDir::new().expect("tempdir");
    let video = write_fake_video_source(dir.path(), "slow_video.mp4");
    let image = write_test_png(dir.path(), "details.png", [150, 90, 210, 255], 24);
    let started = dir.path().join("video_started");
    let script = write_executable_script(
        dir.path(),
        "hang-video.sh",
        &format!(
            "#!/bin/sh\necho started > \"{}\"\nexec sleep 30\n",
            started.display()
        ),
    );
    let external = ExternalThumbnailers::from_specs_for_test(
        SandboxMode::Unsandboxed,
        "hang-video",
        script.clone(),
        vec![
            script.display().to_string(),
            "%i".to_owned(),
            "%o".to_owned(),
        ],
        vec!["video/mp4".to_owned()],
        false,
    );

    let scope = Mounted::new();
    scope.with(|| {
        let mut opts = Options {
            workers: 1,
            ..Options::default()
        };
        opts.inspection.external_thumbnail_timeout = Duration::from_secs(30);
        opts.inspection.external_thumbnailers = Some(Arc::new(external));
        let cache = Cache::with_scope(supervisor.scope(), opts);

        let sub = cache.subscribe(video.clone(), Request::Thumbnail);
        assert!(matches!(sub.snapshot().thumbnail, State::Loading));
        drive_until(|| started.exists());
        assert_eq!(cache.running_count(), 1);

        // Request pure metadata while the sole thumbnail worker is blocked on the external helper.
        let _ = cache.request(&image, Request::Metadata);
        drive_until(|| {
            matches!(
                cache.peek(&image),
                Some(ref snap) if matches!(snap.metadata, State::Ready(_))
            )
        });
        assert!(
            matches!(
                cache.peek(&video),
                Some(ref snap) if matches!(snap.thumbnail, State::Loading)
            ),
            "video thumbnail worker should still be running while metadata completed in fast lane"
        );

        drop(sub);
        drive_until(|| cache.running_count() == 0);
    });
    scope.unmount();
    supervisor.shutdown();
    invalidate_thumbnail_cache(&video.path);
}

#[cfg(unix)]
#[test]
fn clear_retires_cache_and_stops_pumping_pending_external_jobs() {
    use std::sync::Arc;

    use crate::service::file_inspection::{
        ExternalThumbnailers, SandboxMode, invalidate_thumbnail_cache,
    };

    install().ok();
    let supervisor = Supervisor::new(true).expect("start supervisor");
    let dir = TempDir::new().expect("tempdir");
    let spawned_log = dir.path().join("spawned.log");
    let script = write_executable_script(
        dir.path(),
        "log-and-sleep.sh",
        &format!(
            "#!/bin/sh\necho \"$1\" >> \"{}\"\nexec sleep 30\n",
            spawned_log.display()
        ),
    );
    let external = ExternalThumbnailers::from_specs_for_test(
        SandboxMode::Unsandboxed,
        "log-and-sleep",
        script.clone(),
        vec![
            script.display().to_string(),
            "%i".to_owned(),
            "%o".to_owned(),
        ],
        vec!["video/mp4".to_owned()],
        false,
    );

    let sources: Vec<Source> = (0..8)
        .map(|i| write_fake_video_source(dir.path(), &format!("queued_{i}.mp4")))
        .collect();

    let scope = Mounted::new();
    scope.with(|| {
        let mut opts = Options {
            workers: 1,
            ..Options::default()
        };
        opts.inspection.external_thumbnail_timeout = Duration::from_secs(30);
        opts.inspection.external_thumbnailers = Some(Arc::new(external));
        let cache = Cache::with_scope(supervisor.scope(), opts);

        for src in &sources {
            let _ = cache.request(src, Request::Thumbnail);
        }
        drive_until(|| {
            std::fs::read_to_string(&spawned_log)
                .map(|body| !body.trim().is_empty())
                .unwrap_or(false)
        });
        assert_eq!(cache.running_count(), 1);
        assert_eq!(cache.pending_count(), 7);

        cache.clear();
        assert_eq!(cache.entry_count(), 0);
        assert_eq!(cache.pending_count(), 0);
        assert_eq!(cache.running_count(), 0);

        drive_until(|| supervisor.scope().snapshot().tasks.is_empty());
        flush();
        assert!(supervisor.scope().snapshot().tasks.is_empty());

        let spawned = std::fs::read_to_string(&spawned_log).expect("read spawned log");
        assert_eq!(
            spawned.lines().count(),
            1,
            "clear() must cancel the running job without pumping queued items"
        );
    });
    scope.unmount();
    supervisor.shutdown();
    for src in &sources {
        invalidate_thumbnail_cache(&src.path);
    }
}

#[test]
fn cache_without_executor_reports_failed_instead_of_spawning_unmanaged_thread() {
    install().ok();
    let dir = TempDir::new().expect("tempdir");
    let source = write_test_png(dir.path(), "no_runtime.png", [120, 60, 200, 255], 16);

    let scope = Mounted::new();
    scope.with(|| {
        let cache = Cache::new(Options::default());
        let initial = cache.snapshot(&source, Request::Both);
        assert!(matches!(initial.metadata, State::Loading));
        assert!(matches!(initial.thumbnail, State::Loading));

        drive_until(|| {
            matches!(
                cache.peek(&source),
                Some(ref snap)
                    if matches!(snap.metadata, State::Failed(_))
                        && matches!(snap.thumbnail, State::Failed(_))
            )
        });
        assert_eq!(cache.running_count(), 0);
        assert_eq!(cache.pending_count(), 0);
    });
    scope.unmount();
}

#[cfg(unix)]
#[test]
fn reconfigure_notifies_subscriptions_and_retire_or_drop_stops_pumping() {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;

    use zgui::reactive::RenderEffect;

    use crate::service::file_inspection::{
        ExternalThumbnailers, SandboxMode, invalidate_thumbnail_cache,
    };

    install().ok();
    let supervisor = Supervisor::new(true).expect("start supervisor");
    let dir = TempDir::new().expect("tempdir");
    let fixture = write_test_png(dir.path(), "fixture.png", [20, 140, 220, 255], 16);
    let src1 = write_fake_video_source(dir.path(), "first.mp4");
    let src2 = write_fake_video_source(dir.path(), "second.mp4");
    let counter = dir.path().join("invocations");
    let script = write_executable_script(
        dir.path(),
        "slow-count.sh",
        &format!(
            "#!/bin/sh\ncount=0\nif [ -f \"{}\" ]; then count=$(cat \"{}\"); fi\ncount=$((count + 1))\necho \"$count\" > \"{}\"\nsleep 0.2\ncp \"{}\" \"$2\"\n",
            counter.display(),
            counter.display(),
            counter.display(),
            fixture.path.display(),
        ),
    );
    let external = ExternalThumbnailers::from_specs_for_test(
        SandboxMode::Unsandboxed,
        "slow-count",
        script.clone(),
        vec![
            script.display().to_string(),
            "%i".to_owned(),
            "%o".to_owned(),
        ],
        vec!["video/mp4".to_owned()],
        false,
    );

    let scope = Mounted::new();
    scope.with(|| {
        let mut opts_with_ext = Options {
            workers: 1,
            ..Options::default()
        };
        opts_with_ext.inspection.external_thumbnailers = Some(Arc::new(external));
        let opts_without_ext = Options {
            workers: 1,
            ..Options::default()
        };

        // Start without external thumbnailers; video subscription initially sees Unavailable.
        let cache = Cache::with_scope(supervisor.scope(), opts_without_ext);
        let sub = cache.subscribe(src1.clone(), Request::Thumbnail);
        let observed = Rc::new(Cell::new(0usize));
        let observed_fx = Rc::clone(&observed);
        let _fx = RenderEffect::new(move |_| {
            observed_fx.set(observed_fx.get() + 1);
            let _ = sub.snapshot();
        });
        flush();
        let before_reconfigure = observed.get();
        assert!(matches!(
            cache.peek(&src1),
            None | Some(super::Snapshot {
                thumbnail: State::Unavailable,
                ..
            })
        ));

        // Reconfigure in-place with external thumbnailers: active subscription must wake up and load.
        cache.reconfigure(opts_with_ext.clone());
        flush();
        assert!(
            observed.get() > before_reconfigure,
            "reconfigure() must notify active Subscription observers"
        );
        drive_until(|| {
            matches!(
                cache.peek(&src1),
                Some(ref snap) if matches!(snap.thumbnail, State::Ready(_))
            )
        });

        // Retire invalidates active subscriptions and blocks future scheduling.
        let before_retire = observed.get();
        cache.retire();
        flush();
        assert!(
            observed.get() > before_retire,
            "retire() must wake active Subscription observers"
        );
        let after_retire = cache.snapshot(&src2, Request::Thumbnail);
        assert!(matches!(after_retire.thumbnail, State::NotRequested));
        assert_eq!(cache.running_count(), 0);
        assert_eq!(cache.pending_count(), 0);

        // Drop a separate cache with queued work and ensure pending jobs never self-pump.
        let before_drop_count: usize = std::fs::read_to_string(&counter)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        let ephemeral = Cache::with_scope(supervisor.scope(), opts_with_ext);
        let _ = ephemeral.snapshot(&src1, Request::Thumbnail);
        let _ = ephemeral.snapshot(&src2, Request::Thumbnail);
        assert_eq!(ephemeral.running_count(), 1);
        assert_eq!(ephemeral.pending_count(), 1);
        drop(ephemeral);

        drive_until(|| supervisor.scope().snapshot().tasks.is_empty());
        flush();
        assert!(supervisor.scope().snapshot().tasks.is_empty());
        let after_drop_count: usize = std::fs::read_to_string(&counter)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        assert!(
            after_drop_count <= before_drop_count + 1,
            "dropped cache must not self-pump pending jobs (before={before_drop_count}, after={after_drop_count})"
        );
    });
    scope.unmount();
    supervisor.shutdown();
    invalidate_thumbnail_cache(&src1.path);
    invalidate_thumbnail_cache(&src2.path);
}
