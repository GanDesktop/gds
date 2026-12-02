//! Driven end-to-end functional verification scenario for the Files workspace.

use std::cell::Cell;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use gds::app::Gds;
use zgui::geom::{CssPx, Point};
use zgui::platform::SurfaceEvent;
use zgui::prelude::GetUntracked;
use zgui::vocab::{
    ImeEvent, KeyCode, KeyEvent, Modifiers, NamedKey, PhysicalKey, PointerAction, PointerButton,
    PointerEvent, Role, Timestamp,
};

use crate::entities::file::ViewMode;
use crate::entities::location::{Location, scheme::TagAddress};
use crate::entities::preferences::Preferences;
use crate::features::file_operations::PreviewSession;
use crate::pages::workspace::navigation::Navigator;
use crate::shared::i18n as files_i18n;

use super::super::a11y::SemanticStore;
use super::super::driver::{
    HeadlessSession, WINDOW_HEIGHT, WINDOW_WIDTH, WorkspaceLaunch, capture_checkpoint, pump_frames,
    run_headless_workspace, send_click, send_key, type_chars, wait_until,
};

fn prepare_artifacts() -> Result<(PathBuf, PathBuf)> {
    let artifacts = match std::env::var_os("GDS_E2E_ARTIFACTS") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => std::env::temp_dir().join(format!("gds-files-e2e-{}", std::process::id())),
    };
    fs::create_dir_all(&artifacts)?;
    let work = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("work"))
        .filter(|dir| dir.is_dir())
        .unwrap_or_else(|| artifacts.join("work"));
    fs::create_dir_all(&work)?;
    if !work.join("original.txt").exists() {
        fs::write(work.join("original.txt"), b"original payload\n")?;
    }
    if !work.join("notes.txt").exists() {
        fs::write(work.join("notes.txt"), b"notes payload\n")?;
    }
    let sub = work.join("folder_a");
    fs::create_dir_all(&sub)?;
    if !sub.join("sub.txt").exists() {
        fs::write(sub.join("sub.txt"), b"sub payload\n")?;
    }
    Ok((artifacts, work))
}

pub(in super::super) fn execute(
    mount: impl FnOnce() -> Gds + 'static,
    previews: PreviewSession,
) -> Result<()> {
    let (artifacts, work) = prepare_artifacts()?;
    let home = work.parent().unwrap_or(&artifacts).to_path_buf();

    let launch = WorkspaceLaunch {
        width: WINDOW_WIDTH,
        height: WINDOW_HEIGHT,
        start_dir: work.clone(),
        home_dir: home,
        preferences: Preferences {
            animations_enabled: Some(false),
            ..Preferences::default()
        },
        build_context: "build headless Files application",
        harness_error: "zgui harness failed",
        after_context: None,
    };

    run_headless_workspace(launch, mount, previews, |session| {
        let HeadlessSession {
            harness,
            browser,
            registry,
        } = session;
        let capture_state = registry.primary();
        let ts = Cell::new(100_u64);
        let mut semantic = SemanticStore::default();

        // 01: Open seeded workspace & verify rendered frame + semantic dump.
        ensure!(
            wait_until(harness, Duration::from_secs(3), |h| {
                semantic.ingest_from(h);
                capture_state.borrow().frames() > 0
                    && semantic.find_entry_center("original.txt").is_some()
            }),
            "01: initial workspace listing did not render (frames={}, rows={}, loading={}, root={:?}, dump={})",
            capture_state.borrow().frames(),
            browser.read_untracked(|s| s.tab().rows.len()),
            browser.read_untracked(|s| s.tab().navigation.is_loading()),
            semantic.root(),
            semantic.dump()
        );
        capture_checkpoint("01-open", harness, &mut semantic, capture_state, &artifacts)?;

        // 02: Rename + Undo + Redo.
        let orig_pos = semantic
            .find_entry_center("original.txt")
            .context("02: original.txt row missing")?;
        send_click(harness, orig_pos, PointerButton::Primary, &ts);
        send_key(
            harness,
            KeyEvent::named(NamedKey::F2, PhysicalKey::Code(KeyCode::F2)),
            Modifiers::NONE,
            &ts,
        );
        ensure!(
            wait_until(harness, Duration::from_secs(2), |h| {
                semantic.ingest_from(h);
                semantic.has_role(Role::Dialog)
            }),
            "02: rename dialog did not open"
        );
        send_key(harness, KeyEvent::character("a"), Modifiers::CONTROL, &ts);
        type_chars(harness, "renamed.txt", &ts);
        send_key(
            harness,
            KeyEvent::named(NamedKey::Enter, PhysicalKey::Code(KeyCode::Enter)),
            Modifiers::NONE,
            &ts,
        );
        ensure!(
            wait_until(harness, Duration::from_secs(3), |_| {
                work.join("renamed.txt").exists() && !work.join("original.txt").exists()
            }),
            "02: rename failed to produce renamed.txt"
        );
        pump_frames(harness);
        semantic.ingest_from(harness);
        ensure!(
            !semantic.has_role(Role::Dialog),
            "02: rename dialog stayed open after submit"
        );
        send_key(harness, KeyEvent::character("z"), Modifiers::CONTROL, &ts);
        ensure!(
            wait_until(harness, Duration::from_secs(3), |_| {
                work.join("original.txt").exists() && !work.join("renamed.txt").exists()
            }),
            "02: Ctrl+Z undo failed to restore original.txt"
        );
        send_key(
            harness,
            KeyEvent::character("z"),
            Modifiers::CONTROL | Modifiers::SHIFT,
            &ts,
        );
        ensure!(
            wait_until(harness, Duration::from_secs(3), |_| {
                work.join("renamed.txt").exists() && !work.join("original.txt").exists()
            }),
            "02: Ctrl+Shift+Z redo failed to re-apply renamed.txt"
        );
        capture_checkpoint(
            "02-rename-undo-redo",
            harness,
            &mut semantic,
            capture_state,
            &artifacts,
        )?;

        // 03: New folder shortcut (Ctrl+Shift+N).
        send_key(
            harness,
            KeyEvent::character("n"),
            Modifiers::CONTROL | Modifiers::SHIFT,
            &ts,
        );
        ensure!(
            wait_until(harness, Duration::from_secs(2), |h| {
                semantic.ingest_from(h);
                semantic.has_role(Role::Dialog)
            }),
            "03: new folder dialog did not open"
        );
        send_key(harness, KeyEvent::character("a"), Modifiers::CONTROL, &ts);
        type_chars(harness, "created-dir", &ts);
        send_key(
            harness,
            KeyEvent::named(NamedKey::Enter, PhysicalKey::Code(KeyCode::Enter)),
            Modifiers::NONE,
            &ts,
        );
        ensure!(
            wait_until(harness, Duration::from_secs(3), |_| {
                work.join("created-dir").is_dir()
            }),
            "03: new folder created-dir was not created"
        );
        pump_frames(harness);
        semantic.ingest_from(harness);
        ensure!(
            !semantic.has_role(Role::Dialog),
            "03: new folder dialog stayed open after submit"
        );
        capture_checkpoint(
            "03-new-folder",
            harness,
            &mut semantic,
            capture_state,
            &artifacts,
        )?;

        // 04: Trash & restore flow.
        ensure!(
            wait_until(harness, Duration::from_secs(2), |h| {
                semantic.ingest_from(h);
                semantic.find_entry_center("created-dir").is_some()
            }),
            "04: created-dir row not visible before trashing"
        );
        let dir_pos = semantic
            .find_entry_center("created-dir")
            .context("04: created-dir row missing")?;
        send_click(harness, dir_pos, PointerButton::Primary, &ts);
        send_key(
            harness,
            KeyEvent::named(NamedKey::Delete, PhysicalKey::Code(KeyCode::Delete)),
            Modifiers::NONE,
            &ts,
        );
        ensure!(
            wait_until(harness, Duration::from_secs(3), |_| {
                !work.join("created-dir").exists()
            }),
            "04: created-dir was not moved to Trash"
        );
        Navigator(&browser).open(Location::Trash);
        ensure!(
            wait_until(harness, Duration::from_secs(3), |h| {
                semantic.ingest_from(h);
                semantic.find_entry_center("created-dir").is_some()
            }),
            "04: created-dir did not appear in Trash listing"
        );
        let trash_pos = semantic
            .find_entry_center("created-dir")
            .context("04: created-dir row missing in Trash")?;
        send_click(harness, trash_pos, PointerButton::Primary, &ts);
        capture_checkpoint(
            "04-trash-restore",
            harness,
            &mut semantic,
            capture_state,
            &artifacts,
        )?;
        send_key(harness, KeyEvent::character("r"), Modifiers::ALT, &ts);
        ensure!(
            wait_until(harness, Duration::from_secs(3), |_| {
                work.join("created-dir").is_dir()
            }),
            "04: Alt+R restore from Trash failed to restore created-dir"
        );

        // 05: External filesystem change watch.
        Navigator(&browser).open(Location::from(&work));
        pump_frames(harness);
        fs::write(work.join("external-added.txt"), b"watched payload\n")?;
        ensure!(
            wait_until(harness, Duration::from_secs(3), |h| {
                semantic.ingest_from(h);
                browser
                    .0
                    .state
                    .borrow()
                    .tab()
                    .rows
                    .iter()
                    .any(|row| row.label() == "external-added.txt")
                    && semantic.find_entry_center("external-added.txt").is_some()
            }),
            "05: filesystem watcher did not add external-added.txt"
        );
        capture_checkpoint(
            "05-external-watch",
            harness,
            &mut semantic,
            capture_state,
            &artifacts,
        )?;

        // 06: Grid view switch.
        Navigator(&browser).toggle_view();
        ensure!(
            wait_until(harness, Duration::from_secs(2), |_| {
                browser.read_untracked(|state| state.tab().mode == ViewMode::Grid)
            }),
            "06: toggle_view did not switch to Grid"
        );
        capture_checkpoint(
            "06-grid-switch",
            harness,
            &mut semantic,
            capture_state,
            &artifacts,
        )?;

        // 07: Tabs + pointer drag sequence across sidebar tabs.
        send_key(harness, KeyEvent::character("n"), Modifiers::CONTROL, &ts);
        Navigator(&browser).new_tab(Some(Location::from(work.join("folder_a"))));
        let tabs_label = browser
            .services()
            .owner
            .with(|| files_i18n::text_untracked("tabs"));
        ensure!(
            wait_until(harness, Duration::from_secs(2), |h| {
                semantic.ingest_from(h);
                semantic.find_tab_center(&tabs_label, "folder_a").is_some()
                    && semantic.find_tab_center(&tabs_label, "work").is_some()
            }),
            "07: sidebar tabs did not mount"
        );
        let drag_start = semantic
            .find_tab_center(&tabs_label, "folder_a")
            .context("07: folder_a sidebar tab missing")?;
        let drag_end = semantic
            .find_tab_center(&tabs_label, "work")
            .context("07: work sidebar tab missing")?;
        let drag_nudge = Point::new(CssPx(drag_start.x.0), CssPx(drag_start.y.0 - 8.0));
        let drag_mid = Point::new(
            CssPx((drag_start.x.0 + drag_end.x.0) * 0.5),
            CssPx((drag_start.y.0 + drag_end.y.0) * 0.5),
        );
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(drag_start),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(ts.get())),
        });
        harness.pump();
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(drag_start).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(ts.get() + 16)),
        });
        harness.pump();
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(drag_nudge),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(ts.get() + 24)),
        });
        harness.pump();
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(drag_mid),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(ts.get() + 32)),
        });
        harness.pump();
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(drag_end),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(ts.get() + 40)),
        });
        harness.pump();
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(drag_end).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(ts.get() + 48)),
        });
        ts.set(ts.get() + 64);
        pump_frames(harness);
        ensure!(
            wait_until(harness, Duration::from_secs(2), |_| {
                browser.read_untracked(|state| {
                    state.tabs.len() == 3
                        && state
                            .tabs
                            .first()
                            .and_then(|tab| tab.navigation.location().local_path())
                            .is_some_and(|path| path.ends_with("folder_a"))
                })
            }),
            "07: dragging folder_a sidebar tab onto work tab did not reorder tabs"
        );
        capture_checkpoint(
            "07-tab-drag",
            harness,
            &mut semantic,
            capture_state,
            &artifacts,
        )?;
        let folder_a_center = semantic
            .find_tab_center(&tabs_label, "folder_a")
            .context("07: folder_a sidebar tab missing after reorder")?;
        let work_center = semantic
            .find_tab_center(&tabs_label, "work")
            .context("07: work sidebar tab missing after reorder")?;
        ensure!(
            folder_a_center.y.0 < work_center.y.0,
            "07: post-reorder accessibility bounds for folder_a ({:.1}, {:.1}) were not above work ({:.1}, {:.1})",
            folder_a_center.x.0,
            folder_a_center.y.0,
            work_center.x.0,
            work_center.y.0,
        );

        // 08: Filter + IME composition & commit.
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(Point::new(CssPx(640.0), CssPx(220.0))),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(ts.get())),
        });
        ts.set(ts.get() + 16);
        pump_frames(harness);
        semantic.ingest_from(harness);
        let work_tab_pos = semantic
            .find_tab_center(&tabs_label, "work")
            .context("08: work sidebar tab missing")?;
        send_click(harness, work_tab_pos, PointerButton::Primary, &ts);
        ensure!(
            wait_until(harness, Duration::from_secs(2), |h| {
                semantic.ingest_from(h);
                semantic.find_entry_center("notes.txt").is_some()
                    && semantic.find_entry_center("renamed.txt").is_some()
            }),
            "08: switching back to work tab at ({:.1},{:.1}) did not render work entries (state={:?}, notes={:?}, renamed={:?})",
            work_tab_pos.x.0,
            work_tab_pos.y.0,
            browser.read_untracked(|state| (
                state.active_index(),
                state
                    .tabs
                    .iter()
                    .map(|t| (t.id, t.navigation.location().label(), t.mode, t.rows.len()))
                    .collect::<Vec<_>>()
            )),
            semantic.find_entry_center("notes.txt"),
            semantic.find_entry_center("renamed.txt")
        );
        send_key(harness, KeyEvent::character("f"), Modifiers::CONTROL, &ts);
        harness.deliver_to_first(SurfaceEvent::Ime(ImeEvent::Enabled));
        harness.deliver_to_first(SurfaceEvent::Ime(ImeEvent::Preedit {
            text: "bi".into(),
            cursor: Some(0..2),
        }));
        harness.deliver_to_first(SurfaceEvent::Ime(ImeEvent::Commit("notes".into())));
        harness.deliver_to_first(SurfaceEvent::Ime(ImeEvent::Disabled));
        pump_frames(harness);
        ensure!(
            wait_until(harness, Duration::from_secs(2), |h| {
                semantic.ingest_from(h);
                semantic.find_entry_center("notes.txt").is_some()
                    && semantic.find_entry_center("renamed.txt").is_none()
            }),
            "08: IME filter commit did not filter view"
        );
        capture_checkpoint(
            "08-search-ime",
            harness,
            &mut semantic,
            capture_state,
            &artifacts,
        )?;
        send_key(
            harness,
            KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
            Modifiers::NONE,
            &ts,
        );

        // 09: Open the details panel from the toolbar and the terminal with F4.
        let (details_toggle, empty_details, new_terminal) = browser.services().owner.with(|| {
            (
                files_i18n::text_untracked("details-toggle"),
                files_i18n::text_untracked("preview-empty"),
                files_i18n::text_untracked("files-terminal-new"),
            )
        });
        semantic.ingest_from(harness);
        let toggle = semantic
            .find_button_center(&details_toggle)
            .context("09: details toolbar button missing")?;
        send_click(harness, toggle, PointerButton::Primary, &ts);
        ensure!(
            wait_until(harness, Duration::from_secs(2), |h| {
                semantic.ingest_from(h);
                semantic.resolved_live_nodes().iter().any(|node| {
                    node.label.as_deref() == Some(empty_details.as_str())
                        && node
                            .bounds
                            .is_some_and(|(x0, y0, x1, y1)| x1 > x0 && y1 > y0)
                })
            }),
            "09: details panel did not show {empty_details:?} (visible={})",
            browser.chrome().details.get_untracked()
        );
        send_key(
            harness,
            KeyEvent::named(NamedKey::F4, PhysicalKey::Code(KeyCode::F4)),
            Modifiers::NONE,
            &ts,
        );
        ensure!(
            wait_until(harness, Duration::from_secs(2), |h| {
                semantic.ingest_from(h);
                semantic.find_button_center(&new_terminal).is_some()
            }),
            "09: terminal dock controls did not appear"
        );
        capture_checkpoint(
            "09-details-terminal",
            harness,
            &mut semantic,
            capture_state,
            &artifacts,
        )?;

        // 10: Hierarchical tag address + mouse Back/Forward navigation.
        let tag_root =
            TagAddress::new("work").map_err(|err| anyhow::anyhow!("invalid work tag: {err:?}"))?;
        Navigator(&browser).open(Location::Tags(tag_root));
        let tag_child = TagAddress::new("work/urgent")
            .map_err(|err| anyhow::anyhow!("invalid work/urgent tag: {err:?}"))?;
        Navigator(&browser).open(Location::Tags(tag_child));
        Navigator(&browser).open(Location::from(&work));
        ensure!(
            wait_until(harness, Duration::from_secs(2), |_| {
                browser.read_untracked(|state| {
                    state.tab().navigation.location().local_path() == Some(work.as_path())
                })
            }),
            "10: failed to navigate back to work directory before history check"
        );
        send_click(
            harness,
            Point::new(CssPx(640.0), CssPx(220.0)),
            PointerButton::Back,
            &ts,
        );
        ensure!(
            wait_until(harness, Duration::from_secs(2), |_| {
                browser.read_untracked(|state| {
                    matches!(state.tab().navigation.location(), Location::Tags(_))
                })
            }),
            "10: mouse Back button did not return to tag location"
        );
        send_click(
            harness,
            Point::new(CssPx(640.0), CssPx(220.0)),
            PointerButton::Forward,
            &ts,
        );
        ensure!(
            wait_until(harness, Duration::from_secs(2), |_| {
                browser.read_untracked(|state| {
                    state.tab().navigation.location().local_path() == Some(work.as_path())
                })
            }),
            "10: mouse Forward button did not return to work directory"
        );
        capture_checkpoint(
            "10-location-mouse-history",
            harness,
            &mut semantic,
            capture_state,
            &artifacts,
        )?;

        let guard = capture_state.borrow();
        let summary = format!(
            "PASS driven\nrenderer={}\nframes={}\nartifacts={}\n",
            guard.backend_label(),
            guard.frames(),
            artifacts.display()
        );
        fs::write(artifacts.join("driven-passed.txt"), summary)?;
        Ok(())
    })
}
