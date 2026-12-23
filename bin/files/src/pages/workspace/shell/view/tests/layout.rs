use crate::pages::workspace::shell::chrome::tests::click_at;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gds::app::Gds;
use gds::appearance::tokens::{COLLAPSED_SIDEBAR_WIDTH, SIDEBAR_WIDTH};
use gds::i18n::Language;
use gds::service::task_manager::{Scope, Supervisor};
use zgui::app::Fonts;
use zgui::geom::{CssPx, DevicePx, Point, Size};
use zgui::platform::{AppHandler, PlatformError, SurfaceEvent};
use zgui::prelude::GetUntracked;
use zgui::vocab::{
    KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, PointerAction, PointerButton,
    PointerEvent, Role, Timestamp,
};
use zgui_platform_headless::Harness;

use super::super::list::{column_width, column_width_untracked};
use super::{
    assert_content_width_matches_layout, assert_directory_header_and_row_cell_parity,
    clear_view_probes, header_resize_node, last_color_sprites, noop_renderer, observing_renderer,
    row_cell_node, send_ctrl_b, send_key_chord,
};
use crate::entities::file::{ViewMode, columns::Column};
use crate::entities::location::{Location, places::Places, volumes};
use crate::entities::preferences;
use crate::pages::workspace::{
    navigation::Navigator,
    panes::Inspection,
    projection::Geometry,
    shell::{Browser, keyboard::Keyboard},
    state::LaunchOptions,
};
use crate::shared::i18n as files_i18n;

#[test]
fn column_header_resize_drag_tracks_continuous_pointer_moves_without_losing_capture() {
    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    std::fs::create_dir_all(home.join("Desktop")).expect("create Desktop");
    std::fs::write(home.join("notes.txt"), b"hello\n").expect("create notes.txt");
    clear_view_probes();

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let start = home;

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1280.0),
            DevicePx(800.0),
        )));
        harness.settle(16);

        let browser = browser_slot.borrow().clone().expect("browser constructed");
        super::wait_for_ui(&mut harness, "directory rows", |_| {
            browser.read_untracked(|state| !state.tab().rows.is_empty())
        });
        harness.settle(8);

        let initial = column_width_untracked(&browser, Column::Name);
        let initial_name_cell_0 = row_cell_node(0, Column::Name)
            .and_then(|n| n.get_untracked())
            .expect("bound row 0 Column::Name cell NodeId");
        assert_directory_header_and_row_cell_parity(&browser, &[0, 1]);
        let resize_node = header_resize_node(Column::Name)
            .expect("recorded .gds-files-header-resize for Column::Name");
        let initial_node_id = resize_node
            .get_untracked()
            .expect("bound resize handle NodeId");
        let scale = resize_node.scale().max(1.0);
        let bounds = resize_node
            .window_bounds()
            .expect("measured bounds for .gds-files-header-resize");
        let start_x = (bounds.origin.x.0 + bounds.size.width.0 * 0.5) / scale;
        let start_y = (bounds.origin.y.0 + bounds.size.height.0 * 0.5) / scale;

        // 1. PointerDown on `.gds-files-header-resize`, then multiple PointerMove steps (+40, +110, +180)
        // settled across frames to prove DOM nodes & pointer capture survive reactive width updates!
        let down_pos = Point::new(CssPx(start_x), CssPx(start_y));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(down_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);

        for delta in [40.0_f32, 110.0, 180.0] {
            let move_pos = Point::new(CssPx(start_x + delta), CssPx(start_y + 12.0));
            harness.deliver_to_first(SurfaceEvent::Pointer {
                action: PointerAction::Moved,
                event: PointerEvent::mouse(move_pos),
                modifiers: Modifiers::NONE,
                timestamp: Timestamp::ORIGIN,
            });
            harness.settle(6);

            let current = column_width(&browser, Column::Name);
            assert!(
                (current - (initial + delta)).abs() < 0.5,
                "expected Column::Name width == {:.1} after +{delta}px drag, got {current:.1}",
                initial + delta
            );
            let latest_resize = header_resize_node(Column::Name)
                .and_then(|n| n.get_untracked())
                .expect("resize handle still live");
            assert_eq!(
                latest_resize, initial_node_id,
                "header resize DOM node must not be destroyed/recreated during column drag"
            );
            assert_eq!(
                row_cell_node(0, Column::Name).and_then(|n| n.get_untracked()),
                Some(initial_name_cell_0),
                "row cell DOM node must remain stable during column resize drag"
            );
            assert_directory_header_and_row_cell_parity(&browser, &[0, 1]);
        }

        let up_pos = Point::new(CssPx(start_x + 180.0), CssPx(start_y + 12.0));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(up_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(6);
        assert!(
            (column_width(&browser, Column::Name) - (initial + 180.0)).abs() < 0.5,
            "expected final Column::Name width == {:.1} on PointerUp",
            initial + 180.0
        );

        // Moving after PointerUp must NOT continue resizing.
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(Point::new(CssPx(start_x + 250.0), CssPx(start_y))),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);
        assert!(
            (column_width(&browser, Column::Name) - (initial + 180.0)).abs() < 0.5,
            "pointer capture must release on PointerUp"
        );

        // Starting a second drag and firing PointerCancel must release capture and restore width.
        let resized_bounds = resize_node
            .window_bounds()
            .expect("updated bounds for .gds-files-header-resize");
        let second_x = (resized_bounds.origin.x.0 + resized_bounds.size.width.0 * 0.5) / scale;
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(Point::new(CssPx(second_x), CssPx(start_y)))
                .with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(Point::new(CssPx(second_x + 50.0), CssPx(start_y))),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);
        assert!(
            (column_width(&browser, Column::Name) - (initial + 230.0)).abs() < 0.5,
            "expected second drag to reach {:.1} before cancel",
            initial + 230.0
        );
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Cancelled,
            event: PointerEvent::mouse(Point::new(CssPx(second_x + 50.0), CssPx(start_y))),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);
        assert!(
            (column_width(&browser, Column::Name) - (initial + 180.0)).abs() < 0.5,
            "PointerCancel must restore pre-drag width ({:.1})",
            initial + 180.0
        );
        assert_directory_header_and_row_cell_parity(&browser, &[0, 1]);

        // Keyboard resize on the Role::Splitter handle: ArrowRight (+16px), Shift+ArrowLeft (-48px),
        // Home (min width 180px), and End (max width 900px).
        resize_node.focus();
        harness.settle(4);
        let send_resize_key =
            |harness: &mut Harness<Box<dyn AppHandler>>, key: NamedKey, modifiers: Modifiers| {
                harness.deliver_to_first(SurfaceEvent::Key {
                    state: KeyState::Pressed,
                    event: KeyEvent::named(key, PhysicalKey::Unidentified(0)),
                    modifiers,
                    timestamp: Timestamp::ORIGIN,
                });
                harness.settle(4);
            };

        let before_kb = column_width_untracked(&browser, Column::Name);
        send_resize_key(&mut harness, NamedKey::ArrowRight, Modifiers::NONE);
        assert!(
            (column_width(&browser, Column::Name) - (before_kb + 16.0)).abs() < 0.5,
            "ArrowRight on column splitter must widen by 16px"
        );
        send_resize_key(&mut harness, NamedKey::ArrowLeft, Modifiers::SHIFT);
        assert!(
            (column_width(&browser, Column::Name) - (before_kb + 16.0 - 48.0)).abs() < 0.5,
            "Shift+ArrowLeft on column splitter must narrow by 48px"
        );
        send_resize_key(&mut harness, NamedKey::Home, Modifiers::NONE);
        assert!(
            (column_width(&browser, Column::Name) - 180.0).abs() < 0.5,
            "Home on Column::Name splitter must clamp to min width (180px)"
        );
        send_resize_key(&mut harness, NamedKey::End, Modifiers::NONE);
        assert!(
            (column_width(&browser, Column::Name) - 900.0).abs() < 0.5,
            "End on Column::Name splitter must clamp to max width (900px)"
        );
        assert_directory_header_and_row_cell_parity(&browser, &[0, 1]);

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(1280.0, 800.0)
        .run_on(driver, move || {
            let scope: Scope = bg_scope.clone();
            let app = crate::entities::file::directory::MimeCatalog::install_fixture(Gds::install(
                scope.clone(),
            ));
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::Chinese).expect("Chinese catalog"));
            // Disable host-dependent external thumbnailer probing so environments without `bwrap`
            // (e.g. Nix/CI sandboxes) do not emit an unrelated scaling toast during Grid frames.
            let mut initial_prefs = preferences::Preferences::default();
            initial_prefs.thumbnailers.enabled = false;
            let _prefs =
                preferences::Service::install(initial_prefs, &scope).expect("preferences service");
            let browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: start.clone(),
                    home: start.clone(),
                    picker: None,
                },
                volumes::Service::new(scope),
                Rc::new(|_| {}),
            );
            *slot_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .expect("column header resize harness");
}

#[test]
fn grid_thumbnails_and_fallbacks_preserve_details_layout_across_selection_changes() {
    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    std::fs::create_dir_all(home.join("Pictures")).expect("create Pictures");
    std::fs::write(home.join("Pictures/nested.bin"), vec![0xabu8; 4096])
        .expect("create nested file inside Pictures");
    std::fs::write(home.join("notes.txt"), b"hello\n").expect("create notes.txt");
    let two_line_name = "eb72d0c7423da74ca3d41fb9e570ce33470697977.txt";
    let very_long_name =
        "release_artifact_2026_11_21_x86_64_unknown_linux_gnu_symbols_bundle.tar.zst";
    std::fs::write(home.join(two_line_name), b"two lines\n").expect("create 2-line fixture");
    std::fs::write(home.join(very_long_name), b"long\n").expect("create 3-line fixture");
    let png_path = home.join("screenshot.png");
    let img: image::ImageBuffer<image::Rgba<u8>, Vec<u8>> =
        image::ImageBuffer::from_fn(320, 180, |x, y| {
            image::Rgba([(x & 0xff) as u8, (y & 0xff) as u8, 200, 255])
        });
    img.save(&png_path).expect("write 16:9 PNG fixture");
    let png_len = std::fs::metadata(&png_path).expect("png metadata").len();
    let expected_multi_size =
        crate::entities::file::ui::EntryPresentation::format_size(png_len + 5 + 4096);

    clear_view_probes();
    crate::pages::workspace::panes::inspection::tests::clear_recorded_artwork_nodes();

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let start = home;

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        let offscreen = harness
            .platform()
            .offscreens()
            .first()
            .cloned()
            .expect("primary offscreen");
        offscreen.set_a11y_listener(true);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1280.0),
            DevicePx(800.0),
        )));
        harness.settle(16);

        let browser = browser_slot.borrow().clone().expect("browser constructed");
        super::wait_for_ui(&mut harness, "directory rows", |_| {
            browser.read_untracked(|state| state.tab().rows.len() >= 5)
        });

        // Switch to Grid view and open the Details pane.
        Navigator(&browser).toggle_view();
        Inspection(&browser).toggle_details();
        zgui::reactive::flush();
        harness.settle(16);

        let (screenshot_idx, notes_idx, pictures_idx, two_line_idx, very_long_idx) = browser
            .read_untracked(|state| {
                let tab = state.tab();
                let mut s_idx = None;
                let mut n_idx = None;
                let mut p_idx = None;
                let mut t_idx = None;
                let mut l_idx = None;
                for (idx, row) in tab.rows.iter().enumerate() {
                    match row.label().as_str() {
                        "screenshot.png" => s_idx = Some(idx),
                        "notes.txt" => n_idx = Some(idx),
                        "Pictures" => p_idx = Some(idx),
                        name if name == two_line_name => t_idx = Some(idx),
                        name if name == very_long_name => l_idx = Some(idx),
                        _ => {}
                    }
                }
                (
                    s_idx.expect("screenshot.png row index"),
                    n_idx.expect("notes.txt row index"),
                    p_idx.expect("Pictures row index"),
                    t_idx.expect("two-line row index"),
                    l_idx.expect("very-long row index"),
                )
            });

        // Select screenshot.png and wait for background inspection worker to decode its PNG thumbnail.
        Keyboard(&browser).select_row(screenshot_idx, Modifiers::NONE);
        zgui::reactive::flush();
        harness.settle(8);

        let cache = browser.inspections().cache();
        super::wait_for_ui(
            &mut harness,
            "decoded thumbnail painted in Grid and Details",
            |_| {
                cache.pending_count() == 0
                    && cache.running_count() == 0
                    && last_color_sprites().len() >= 2
            },
        );
        zgui::reactive::flush();
        harness.settle(16);

        use crate::pages::workspace::panes::inspection::tests as artwork;

        assert!(artwork::tile_thumb_node("screenshot.png").is_some_and(|node| node.is_bound()));
        assert!(artwork::tile_fallback_node("Pictures").is_some_and(|node| node.is_bound()));
        assert!(artwork::tile_fallback_node("notes.txt").is_some_and(|node| node.is_bound()));

        let details_anchors = || {
            [
                artwork::details_thumb_node(),
                artwork::details_title_slot_node(),
                artwork::details_body_node(),
            ]
            .map(|node| {
                node.expect("details node")
                    .window_bounds()
                    .expect("visible details")
                    .origin
                    .y
                    .0
            })
        };
        let image_anchors = details_anchors();
        assert!(image_anchors[0] < image_anchors[1] && image_anchors[1] < image_anchors[2]);
        let check_anchors = |label: &str| {
            let anchors = details_anchors();
            assert!(
                anchors
                    .iter()
                    .zip(image_anchors)
                    .all(|(actual, initial)| (actual - initial).abs() < 1.0),
                "switching to {label} shifted details from {image_anchors:?} to {anchors:?}"
            );
        };

        Keyboard(&browser).select_row(notes_idx, Modifiers::NONE);
        zgui::reactive::flush();
        harness.settle(16);
        let details_fallback = artwork::details_fallback_node().expect("text file fallback");
        assert!(details_fallback.is_bound());
        check_anchors("notes.txt");

        for (idx, name) in [
            (pictures_idx, "Pictures"),
            (two_line_idx, two_line_name),
            (very_long_idx, very_long_name),
        ] {
            Keyboard(&browser).select_row(idx, Modifiers::NONE);
            zgui::reactive::flush();
            harness.settle(16);
            check_anchors(name);
        }

        // Check multi-selection (`Ctrl` toggle across 2 files + 1 folder): 0px anchor shift
        // AND displays item count ("项目数量"), folder/file breakdown, and combined byte size!
        Keyboard(&browser).select_row(screenshot_idx, Modifiers::CONTROL);
        Keyboard(&browser).select_row(pictures_idx, Modifiers::CONTROL);
        let visible_texts = || {
            let mut nodes = std::collections::HashMap::new();
            for update in offscreen.a11y_log() {
                for (id, node) in update.nodes {
                    nodes.insert(id, node);
                }
            }
            nodes
                .values()
                .filter(|n| !n.is_hidden())
                .filter_map(|n| n.value().or_else(|| n.label()).map(str::to_owned))
                .collect::<Vec<_>>()
        };
        super::wait_for_ui(&mut harness, "multi-selection combined size", |_| {
            visible_texts().contains(&expected_multi_size)
        });
        let live_texts = visible_texts();
        let items_label = gds::i18n::text("details-items");
        let size_label = gds::i18n::text("size");
        let folders_label = gds::i18n::text("details-folders");
        let files_label = gds::i18n::text("details-files");
        for expected_token in [
            items_label.as_str(),
            "3",
            size_label.as_str(),
            expected_multi_size.as_str(),
            folders_label.as_str(),
            files_label.as_str(),
        ] {
            assert!(
                live_texts.iter().any(|t| t == expected_token),
                "expected multi-select details row token {expected_token:?} in {live_texts:?}"
            );
        }
        check_anchors("multi-selection");
        Keyboard(&browser).select_row(screenshot_idx, Modifiers::NONE);
        zgui::reactive::flush();
        harness.settle(16);
        assert!(artwork::details_fallback_node().is_none_or(|node| !node.is_bound()));
        check_anchors("image reselected");

        Inspection(&browser).toggle_details();
        zgui::reactive::flush();
        harness.settle(8);
        Inspection(&browser).toggle_details();
        zgui::reactive::flush();
        harness.settle(8);
        Keyboard(&browser).select_row(screenshot_idx, Modifiers::NONE);
        zgui::reactive::flush();
        harness.settle(8);
        Keyboard(&browser).select_row(notes_idx, Modifiers::NONE);
        zgui::reactive::flush();
        harness.settle(8);
        Keyboard(&browser).select_row(screenshot_idx, Modifiers::NONE);
        zgui::reactive::flush();
        harness.settle(16);
        check_anchors("image after reopening details");

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(1280.0, 800.0)
        .run_on(driver, move || {
            let scope: Scope = bg_scope.clone();
            let app = crate::entities::file::directory::MimeCatalog::install_fixture(Gds::install(
                scope.clone(),
            ));
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::English).expect("English catalog"));
            // Disable host-dependent external thumbnailer probing so environments without `bwrap`
            // (e.g. Nix/CI sandboxes) do not emit an unrelated scaling toast during Grid frames.
            let mut initial_prefs = preferences::Preferences::default();
            initial_prefs.thumbnailers.enabled = false;
            let _prefs =
                preferences::Service::install(initial_prefs, &scope).expect("preferences service");
            let browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: start.clone(),
                    home: start.clone(),
                    picker: None,
                },
                volumes::Service::new(scope),
                Rc::new(|_| {}),
            );
            *slot_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .expect("grid thumbnail and details media layout harness");
}

#[test]
fn fresh_launch_ctrl_b_toggles_sidebar_repeatedly_across_frame_zero_transitions_and_sidebar_focus()
{
    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    std::fs::create_dir_all(home.join("Desktop")).expect("create Desktop");
    std::fs::write(home.join("notes.txt"), b"hello\n").expect("create notes.txt");
    clear_view_probes();
    crate::pages::workspace::shell::chrome::tests::clear_recorded_tab_nodes();

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let start = home;

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        let browser = browser_slot.borrow().clone().expect("browser constructed");
        assert!(
            browser.sidebar().open.get_untracked(),
            "sidebar starts expanded at desktop width"
        );

        // 1. Frame 0 immediately after mounting `browser.view()`, BEFORE `settle()` / frame callbacks!
        for (step, expected) in [false, true, false, true].into_iter().enumerate() {
            send_ctrl_b(&mut harness);
            assert_eq!(
                browser.sidebar().open.get_untracked(),
                expected,
                "Frame-0 Ctrl+B press #{} expected sidebar == {expected}",
                step + 1
            );
        }

        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1280.0),
            DevicePx(800.0),
        )));
        harness.settle(8);
        super::wait_for_ui(&mut harness, "directory rows", |_| {
            browser.read_untracked(|state| state.tab().rows.len() >= 2)
        });
        harness.settle(8);

        let sidebar_width = browser.sidebar_width();
        let wait_for_width = |h: &mut Harness<Box<dyn AppHandler>>, expanded| {
            let end = if expanded {
                SIDEBAR_WIDTH
            } else {
                COLLAPSED_SIDEBAR_WIDTH
            };
            super::drive_ui_deadlines_until(h, "sidebar transition endpoint", || {
                sidebar_width.get_untracked() == end
            });
        };

        // Reverse the transition after the sidebar moves but before it reaches the target.
        for (step, expected) in [false, true, false, true].into_iter().enumerate() {
            let start = sidebar_width.get_untracked();
            let end = if expected {
                SIDEBAR_WIDTH
            } else {
                COLLAPSED_SIDEBAR_WIDTH
            };
            send_ctrl_b(&mut harness);
            super::drive_ui_deadlines_until(&mut harness, "intermediate sidebar width", || {
                let width = sidebar_width.get_untracked();
                width > start.min(end) && width < start.max(end)
            });
            assert_content_width_matches_layout(&browser);
            assert_directory_header_and_row_cell_parity(&browser, &[0, 1]);
            assert_eq!(
                browser.sidebar().open.get_untracked(),
                expected,
                "interrupted Ctrl+B transition {}",
                step + 1
            );
        }
        wait_for_width(&mut harness, true);

        // Repeat the same interactions with each transition completed.
        for (step, expected) in [false, true, false, true].into_iter().enumerate() {
            send_ctrl_b(&mut harness);
            wait_for_width(&mut harness, expected);
            assert_eq!(
                browser.sidebar().open.get_untracked(),
                expected,
                "completed Ctrl+B transition {}",
                step + 1
            );
        }

        // 4. While a sidebar tab holds focus, and across unrelated revision / selection bumps!
        let tab_id = browser.read_untracked(|state| state.tab().id);
        let tab_node = crate::pages::workspace::shell::chrome::tests::recorded_tab_node(tab_id)
            .expect("recorded active sidebar tab node");
        let initial_tab_id = tab_node.get_untracked().expect("bound sidebar tab NodeId");
        browser.changed();
        browser.update_selection(|_| {});
        zgui::reactive::flush();
        harness.settle(4);
        assert_eq!(
            tab_node.get_untracked(),
            Some(initial_tab_id),
            "unrelated revision/selection bumps must never unmount or recreate sidebar_tab"
        );

        tab_node.focus();
        harness.settle(4);
        for (step, expected) in [false, true, false, true].into_iter().enumerate() {
            send_ctrl_b(&mut harness);
            wait_for_width(&mut harness, expected);
            zgui::reactive::flush();
            harness.settle(4);
            assert_eq!(
                browser.sidebar().open.get_untracked(),
                expected,
                "Tab-focused Ctrl+B press #{} expected sidebar == {expected}",
                step + 1
            );
            assert_eq!(
                tab_node.get_untracked(),
                Some(initial_tab_id),
                "sidebar_tab DOM node must remain stable across collapse/expand"
            );
        }

        // 5. While a sidebar heading (`Locations`) holds focus across `is_collapsed_rail`!
        let heading_node = crate::pages::workspace::shell::chrome::tests::heading_node("locations")
            .expect("recorded Locations sidebar heading node");
        let initial_heading_id = heading_node
            .get_untracked()
            .expect("bound sidebar heading NodeId");
        heading_node.focus();
        harness.settle(4);
        for (step, expected) in [false, true, false, true].into_iter().enumerate() {
            send_ctrl_b(&mut harness);
            wait_for_width(&mut harness, expected);
            zgui::reactive::flush();
            harness.settle(4);
            assert_eq!(
                browser.sidebar().open.get_untracked(),
                expected,
                "Heading-focused Ctrl+B press #{} expected sidebar == {expected}",
                step + 1
            );
            assert_eq!(
                heading_node.get_untracked(),
                Some(initial_heading_id),
                "sidebar_heading DOM node must remain stable across collapsed-rail tooltip gating"
            );
        }

        // 6. Micro window (< 600px) guards Ctrl+B so `sidebar` preference stays intact.
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(540.0),
            DevicePx(800.0),
        )));
        super::drive_ui_deadlines_until(&mut harness, "micro window layout", || {
            Geometry(&browser).width_tier_untracked() == gds::ui::window::WidthTier::Micro
        });
        wait_for_width(&mut harness, false);
        assert_eq!(
            Geometry(&browser).width_tier_untracked(),
            gds::ui::window::WidthTier::Micro
        );
        assert_content_width_matches_layout(&browser);
        send_ctrl_b(&mut harness);
        assert!(
            browser.sidebar().open.get_untracked(),
            "Ctrl+B in micro mode (< 600px) must not flip underlying sidebar state"
        );

        harness.deliver_to_first(SurfaceEvent::ScaleFactorChanged {
            scale_factor: 1.25,
            size: Size::new(DevicePx(960.0), DevicePx(800.0)),
        });
        super::drive_ui_deadlines_until(&mut harness, "scaled workspace size", || {
            browser.chrome().window_width.get_untracked() == 960.0 / 1.25
        });
        wait_for_width(&mut harness, true);
        assert_content_width_matches_layout(&browser);
        assert_directory_header_and_row_cell_parity(&browser, &[0, 1]);

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(1280.0, 800.0)
        .run_on(driver, move || {
            let scope: Scope = bg_scope.clone();
            let app = crate::entities::file::directory::MimeCatalog::install_fixture(Gds::install(
                scope.clone(),
            ));
            app.appearance().motion().set_enabled(true);
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::Chinese).expect("Chinese catalog"));
            // Disable host-dependent external thumbnailer probing so environments without `bwrap`
            // (e.g. Nix/CI sandboxes) do not emit an unrelated scaling toast during Grid frames.
            let mut initial_prefs = preferences::Preferences::default();
            initial_prefs.thumbnailers.enabled = false;
            let _prefs =
                preferences::Service::install(initial_prefs, &scope).expect("preferences service");
            let browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: start.clone(),
                    home: start.clone(),
                    picker: None,
                },
                volumes::Service::new(scope),
                Rc::new(|_| {}),
            );
            *slot_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .expect("fresh-launch repeated Ctrl+B harness");
}

#[test]
fn item_properties_dialog_keeps_stable_height_across_tabs_and_recursive_toggle() {
    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    let pictures = home.join("Pictures");
    let photos = home.join("Photos");
    std::fs::create_dir_all(&pictures).expect("create Pictures");

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let start = home;
    let photos_check = photos.clone();
    let pictures_check = pictures.clone();

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        let offscreen = harness
            .platform()
            .offscreens()
            .first()
            .cloned()
            .expect("primary offscreen");
        offscreen.set_a11y_listener(true);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1280.0),
            DevicePx(800.0),
        )));
        harness.settle(16);

        let browser = browser_slot.borrow().clone().expect("browser constructed");
        browser.edit_preferences(|prefs| prefs.tags.enabled = true);
        zgui::reactive::flush();
        harness.settle(8);

        let entry =
            crate::entities::file::directory::Entry::inspect(&pictures).expect("inspect Pictures");
        Inspection(&browser).edit_item_properties(entry, None);
        zgui::reactive::flush();
        let find_bounds = |h: &Harness<Box<dyn AppHandler>>,
                           role: Role,
                           label: Option<&str>|
         -> Option<(f64, f64, f64, f64)> {
            let surface = h.platform().offscreens().first().cloned()?;
            let mut nodes = HashMap::new();
            let mut root = None;
            for update in surface.a11y_log() {
                if let Some(tree) = update.tree {
                    root = Some(tree.root);
                }
                for (id, node) in update.nodes {
                    nodes.insert(id, node);
                }
            }
            let root_id = root?;
            let mut stack = vec![(root_id, 0.0_f64, 0.0_f64)];
            let mut seen = HashSet::new();
            while let Some((id, ox, oy)) = stack.pop() {
                if !seen.insert(id) {
                    continue;
                }
                let Some(node) = nodes.get(&id) else {
                    continue;
                };
                let (nx, ny) = match node.transform() {
                    Some(t) => {
                        let c = t.as_coeffs();
                        (ox + c[4], oy + c[5])
                    }
                    None => (ox, oy),
                };
                let label_ok = label.is_none_or(|want| {
                    node.label() == Some(want)
                        || node.value() == Some(want)
                        || node.labelled_by().iter().any(|lid| {
                            nodes.get(lid).is_some_and(|labelled| {
                                labelled.label() == Some(want) || labelled.value() == Some(want)
                            })
                        })
                });
                if node.role() == role
                    && label_ok
                    && let Some(rect) = node.bounds()
                {
                    return Some((
                        nx + rect.x0,
                        ny + rect.y0,
                        rect.x1 - rect.x0,
                        rect.y1 - rect.y0,
                    ));
                }
                for &child in node.children().iter().rev() {
                    stack.push((child, nx, ny));
                }
            }
            None
        };

        super::wait_for_ui(&mut harness, "General tab of the properties dialog", |h| {
            find_bounds(h, Role::TextInput, Some("Name")).is_some()
        });

        let (_, _, base_w, base_h) = find_bounds(&harness, Role::Dialog, None)
            .expect("unified properties dialog bounds on General tab");

        // Close button uses IconButton-sized hit box (32x32).
        let (_, _, close_w, close_h) =
            find_bounds(&harness, Role::Button, Some("Close")).expect("dialog close button");
        assert!(
            close_w >= 30.0 && close_h >= 30.0,
            "dialog close button must have IconButton-sized hit box (~32x32), got {close_w:.1}x{close_h:.1}"
        );

        // Switch to Tags tab -> dialog geometry must remain identical.
        let (tx, ty, tw, th) =
            find_bounds(&harness, Role::Tab, Some("Tags")).expect("Tags tab trigger");
        click_at(&mut harness, (tx + tw / 2.0) as f32, (ty + th / 2.0) as f32);
        let (_, _, tags_w, tags_h) =
            find_bounds(&harness, Role::Dialog, None).expect("dialog bounds on Tags tab");
        assert!(
            (tags_w - base_w).abs() < 0.5 && (tags_h - base_h).abs() < 0.5,
            "switching General -> Tags must not jump dialog size: base={base_w:.1}x{base_h:.1}, tags={tags_w:.1}x{tags_h:.1}"
        );

        // Switch to Permissions tab -> dialog geometry must remain identical.
        let (px, py, pw, ph) =
            find_bounds(&harness, Role::Tab, Some("Permissions")).expect("Permissions tab trigger");
        click_at(&mut harness, (px + pw / 2.0) as f32, (py + ph / 2.0) as f32);
        let (_, _, perm_w, perm_h) =
            find_bounds(&harness, Role::Dialog, None).expect("dialog bounds on Permissions tab");
        assert!(
            (perm_w - base_w).abs() < 0.5 && (perm_h - base_h).abs() < 0.5,
            "switching Tags -> Permissions must not jump dialog size: base={base_w:.1}x{base_h:.1}, perm={perm_w:.1}x{perm_h:.1}"
        );

        // Toggle recursive checkbox inside Permissions -> dialog height must stay identical.
        let recursive_label = gds::i18n::text_untracked("permissions-recursive");
        let recursive_hint = gds::i18n::text_untracked("permissions-recursive-hint");
        assert!(
            find_bounds(
                &harness,
                Role::GenericContainer,
                Some(recursive_hint.as_str())
            )
            .is_none(),
            "recursive hint should not be visible before toggling"
        );
        let (rx, ry, rw, rh) =
            find_bounds(&harness, Role::CheckBox, Some(recursive_label.as_str()))
                .expect("recursive permissions checkbox");
        click_at(&mut harness, (rx + rw / 2.0) as f32, (ry + rh / 2.0) as f32);
        assert!(
            find_bounds(
                &harness,
                Role::GenericContainer,
                Some(recursive_hint.as_str())
            )
            .is_some(),
            "clicking recursive checkbox should toggle it and reveal recursive hint"
        );
        let (_, _, rec_w, rec_h) = find_bounds(&harness, Role::Dialog, None)
            .expect("dialog bounds after toggling recursive checkbox");
        assert!(
            (rec_w - base_w).abs() < 0.5 && (rec_h - base_h).abs() < 0.5,
            "toggling recursive permissions must not jump dialog size: base={base_w:.1}x{base_h:.1}, rec={rec_w:.1}x{rec_h:.1}"
        );
        // Untoggle recursive so saving below only tests Basic rename + favorite cleanly.
        click_at(&mut harness, (rx + rw / 2.0) as f32, (ry + rh / 2.0) as f32);

        // Switch to Comment tab -> dialog height must stay identical.
        let (cx, cy, cw, ch) =
            find_bounds(&harness, Role::Tab, Some("Comment")).expect("Comment tab trigger");
        click_at(&mut harness, (cx + cw / 2.0) as f32, (cy + ch / 2.0) as f32);
        let (_, _, comment_w, comment_h) =
            find_bounds(&harness, Role::Dialog, None).expect("dialog bounds on Comment tab");
        assert!(
            (comment_w - base_w).abs() < 0.5 && (comment_h - base_h).abs() < 0.5,
            "switching to Comment tab must not jump dialog size: base={base_w:.1}x{base_h:.1}, comment={comment_w:.1}x{comment_h:.1}"
        );

        // Switch back to General tab -> rename Pictures -> Photos + toggle Favorite -> Save.
        let (gx, gy, gw, gh) =
            find_bounds(&harness, Role::Tab, Some("General")).expect("General tab trigger");
        click_at(&mut harness, (gx + gw / 2.0) as f32, (gy + gh / 2.0) as f32);
        let fav_label = gds::i18n::text_untracked("details-basic-favorite");
        let (fx, fy, fw, fh) = find_bounds(&harness, Role::CheckBox, Some(fav_label.as_str()))
            .expect("favorite checkbox in General tab");
        click_at(&mut harness, (fx + fw / 2.0) as f32, (fy + fh / 2.0) as f32);

        let (nx, ny, nw, nh) =
            find_bounds(&harness, Role::TextInput, Some("Name")).expect("Name input");
        click_at(&mut harness, (nx + nw / 2.0) as f32, (ny + nh / 2.0) as f32);
        send_key_chord(&mut harness, KeyEvent::character("a"), Modifiers::CONTROL);
        for ch in ["P", "h", "o", "t", "o", "s"] {
            send_key_chord(&mut harness, KeyEvent::character(ch), Modifiers::NONE);
        }
        zgui::reactive::flush();
        harness.settle(4);

        let (sx, sy, sw, sh) =
            find_bounds(&harness, Role::Button, Some("Save")).expect("Save button");
        click_at(&mut harness, (sx + sw / 2.0) as f32, (sy + sh / 2.0) as f32);
        super::wait_for_ui(
            &mut harness,
            "properties dialog to close after saving",
            |h| find_bounds(h, Role::Dialog, None).is_none(),
        );
        assert!(
            photos_check.is_dir() && !pictures_check.exists(),
            "saving General tab rename must rename Pictures -> Photos on disk"
        );
        assert!(
            browser.read_untracked(|state| {
                state
                    .places
                    .is_favorite(Location::from(photos_check.as_path()))
            }),
            "saving General tab favorite toggle must star the renamed path"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(1280.0, 800.0)
        .run_on(driver, move || {
            let scope: Scope = bg_scope.clone();
            let app = crate::entities::file::directory::MimeCatalog::install_fixture(Gds::install(
                scope.clone(),
            ));
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::English).expect("English catalog"));
            // Disable host-dependent external thumbnailer probing so environments without `bwrap`
            // (e.g. Nix/CI sandboxes) do not emit an unrelated scaling toast during Grid frames.
            let mut initial_prefs = preferences::Preferences::default();
            initial_prefs.thumbnailers.enabled = false;
            let _prefs =
                preferences::Service::install(initial_prefs, &scope).expect("preferences service");
            let browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: start.clone(),
                    home: start.clone(),
                    picker: None,
                },
                volumes::Service::new(scope),
                Rc::new(|_| {}),
            );
            *slot_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .expect("item properties dialog stability harness");
}

#[derive(Clone, Copy)]
struct FractionalGlyphSprite {
    frame: usize,
    subpixel: bool,
    bounds: [f32; 4],
}

impl std::fmt::Debug for FractionalGlyphSprite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "frame={} kind={} bounds={:?}",
            self.frame,
            if self.subpixel { "subpixel" } else { "mono" },
            self.bounds
        )
    }
}

#[derive(Default)]
struct GlyphAlignmentAudit {
    frames: usize,
    glyph_sprites: usize,
    fractional_sprites: Vec<FractionalGlyphSprite>,
}

fn has_fractional_bounds(bounds: [f32; 4]) -> bool {
    bounds.into_iter().any(|v| (v - v.round()).abs() > 1e-4)
}

fn settle_with_animations(harness: &mut Harness<Box<dyn AppHandler>>) {
    let start = harness.now();
    let max_virtual_elapsed = std::time::Duration::from_secs(2);
    for _ in 0..120 {
        harness.settle(8);
        let Some(deadline) = harness.parked_deadline() else {
            break;
        };
        if deadline.saturating_duration_since(start) > max_virtual_elapsed {
            break;
        }
        let step = deadline
            .saturating_duration_since(harness.now())
            .max(std::time::Duration::from_millis(16));
        harness.advance(step);
    }
    harness.settle(8);
}

#[test]
fn grid_labels_keep_whole_pixel_glyph_bounds_across_startup_and_fractional_resizes() {
    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    let folders = [
        "Desktop",
        "Documents",
        "Downloads",
        "Github",
        "Music",
        "Pictures",
        "Projects",
        "Videos",
    ];
    for name in folders {
        std::fs::create_dir_all(home.join(name)).expect("create folder fixture");
    }
    clear_view_probes();

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let audit: Rc<RefCell<GlyphAlignmentAudit>> =
        Rc::new(RefCell::new(GlyphAlignmentAudit::default()));
    let audit_for_renderer = Rc::clone(&audit);
    let audit_for_driver = Rc::clone(&audit);
    let start = home;

    let observe: Rc<dyn Fn(&zgui::scene::Scene, &zgui::atlas::MemorySink)> =
        Rc::new(move |scene, _| {
            let mut state = audit_for_renderer.borrow_mut();
            state.frames += 1;
            let frame = state.frames;
            for sprite in &scene.primitives.mono_sprites {
                state.glyph_sprites += 1;
                if has_fractional_bounds(sprite.bounds) && state.fractional_sprites.len() < 16 {
                    state.fractional_sprites.push(FractionalGlyphSprite {
                        frame,
                        subpixel: false,
                        bounds: sprite.bounds,
                    });
                }
            }
            for sprite in &scene.primitives.subpixel_sprites {
                state.glyph_sprites += 1;
                if has_fractional_bounds(sprite.bounds) && state.fractional_sprites.len() < 16 {
                    state.fractional_sprites.push(FractionalGlyphSprite {
                        frame,
                        subpixel: true,
                        bounds: sprite.bounds,
                    });
                }
            }
        });

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1200.0),
            DevicePx(800.0),
        )));
        settle_with_animations(&mut harness);

        let browser = browser_slot.borrow().clone().expect("browser constructed");
        super::wait_for_ui(&mut harness, "grid directory rows", |_| {
            browser.read_untracked(|state| {
                state.tab().mode == ViewMode::Grid && state.tab().rows.len() == folders.len()
            })
        });
        settle_with_animations(&mut harness);

        // Odd and prime width deltas shift centered Grid tile labels by fractional pixels (e.g.
        // +0.5px per column); nearest-sampled glyph sprites must always re-encode onto exact whole
        // device pixels rather than replaying at fractional offsets.
        for width in [1205.0_f32, 1255.0, 1201.0, 1280.0, 1203.0] {
            harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
                DevicePx(width),
                DevicePx(800.0),
            )));
            settle_with_animations(&mut harness);
        }

        let summary = audit_for_driver.borrow();
        assert!(summary.frames > 0, "expected rendered Grid frames");
        assert!(
            summary.glyph_sprites > 0,
            "expected Grid labels to emit coverage glyph sprites"
        );
        assert!(
            summary.fractional_sprites.is_empty(),
            "detected nearest-sampled glyph sprites at fractional device pixels across Grid startup/resize: {:?}",
            summary.fractional_sprites
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(observing_renderer(observe))
        .with_size(1200.0, 800.0)
        .run_on(driver, move || {
            let scope: Scope = bg_scope.clone();
            let app = crate::entities::file::directory::MimeCatalog::install_fixture(Gds::install(
                scope.clone(),
            ));
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::English).expect("English catalog"));
            // Disable host-dependent external thumbnailer probing so environments without `bwrap`
            // (e.g. Nix/CI sandboxes) do not emit an unrelated scaling toast during Grid frames.
            let mut initial_prefs = preferences::Preferences::default();
            initial_prefs.thumbnailers.enabled = false;
            let _prefs =
                preferences::Service::install(initial_prefs, &scope).expect("preferences service");
            let mut places = Places::default();
            places.set_view_mode(&start, ViewMode::Grid);
            let browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(places),
                    start: start.clone(),
                    home: start.clone(),
                    picker: None,
                },
                volumes::Service::new(scope),
                Rc::new(|_| {}),
            );
            *slot_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .expect("grid whole-pixel glyph alignment harness");
}
