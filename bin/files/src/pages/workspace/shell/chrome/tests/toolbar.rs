use std::{cell::RefCell, path::Path, rc::Rc, time::Duration};

use gds::{
    app::Gds,
    appearance::tokens::{COLLAPSED_SIDEBAR_WIDTH, SIDEBAR_WIDTH},
    i18n::Language,
    service::task_manager::{Scope, Supervisor},
};
use zgui::{
    app::Fonts,
    geom::{DevicePx, Size},
    platform::{AppHandler, PlatformError, SurfaceEvent},
    prelude::*,
    reactive::{Mounted, flush, install},
    view,
    vocab::{KeyCode, KeyEvent, Modifiers, NamedKey, PhysicalKey},
};
use zgui_platform_headless::Harness;

use super::super::{Breadcrumb, Chrome};
use super::{
    clear_recorded_tab_nodes, click_at, collect_live_buttons, find_button_by_label, noop_renderer,
    run_browser_harness,
};
use crate::pages::workspace::shell::view::tests::send_key_chord;
use crate::{
    entities::{
        location::{Location, places::Places, scheme::TagAddress, volumes},
        preferences,
    },
    pages::workspace::{
        navigation::Navigator,
        panes::Inspection,
        projection::{Geometry, UiState},
        shell::Browser,
        state::LaunchOptions,
    },
    shared::i18n,
};

#[test]
fn filesystem_breadcrumbs_ignore_curdir_and_mark_only_leaf_as_current() {
    let crumbs = Breadcrumb::for_location(
        &Location::from(Path::new("/mnt/./storage/projects")),
        Some(Path::new("/mnt/./storage/projects")),
    );
    assert_eq!(crumbs.len(), 4);
    assert_eq!(crumbs[0].label, "/");
    assert!(!crumbs[0].scheme);
    assert!(!crumbs[0].current);
    assert!(!crumbs[0].separated);
    assert_eq!(crumbs[1].label, "mnt/");
    assert_eq!(crumbs[1].location, Some(Location::from(Path::new("/mnt"))));
    assert_eq!(crumbs[2].label, "storage/");
    assert_eq!(crumbs[3].label, "projects");
    assert!(crumbs[3].current);
}

#[test]
fn tag_breadcrumbs_build_clickable_separated_hierarchy_from_root_to_leaf() {
    let _ = install();
    let root = Mounted::new();
    root.with(|| {
        let app = crate::app::with_test_mime(Gds::install(Scope::default()));
        app.i18n()
            .install_catalog(i18n::prepare(Language::English).expect("English catalog"));

        let leaf = TagAddress::new("work/urgent").expect("valid tag path");
        let crumbs = Breadcrumb::for_location(&Location::Tags(leaf.clone()), None);
        let root_tag = TagAddress::new("").expect("root tag");
        let work_tag = TagAddress::new("work").expect("work tag");

        assert_eq!(crumbs.len(), 3);
        assert_eq!(crumbs[0].label, i18n::text_untracked("scheme-tags"));
        assert!(crumbs[0].scheme);
        assert_eq!(crumbs[0].location, Some(Location::Tags(root_tag)));
        assert!(!crumbs[0].current);
        assert!(!crumbs[0].separated);

        assert_eq!(crumbs[1].label, "work");
        assert!(!crumbs[1].scheme);
        assert_eq!(crumbs[1].location, Some(Location::Tags(work_tag)));
        assert!(!crumbs[1].current);
        assert!(crumbs[1].separated);

        assert_eq!(crumbs[2].label, "urgent");
        assert_eq!(crumbs[2].location, Some(Location::Tags(leaf)));
        assert!(crumbs[2].current);
        assert!(crumbs[2].separated);
    });
    root.unmount();
}

#[test]
fn virtual_location_and_remote_breadcrumbs_render_localized_scheme_chips() {
    let _ = install();
    let root = Mounted::new();
    root.with(|| {
        let app = crate::app::with_test_mime(Gds::install(Scope::default()));
        app.i18n()
            .install_catalog(gds::i18n::Catalog::new(Language::Chinese, &["scheme-location = fixture-location-zh\nvolumes = fixture-volumes-zh"]).expect("Chinese fixture catalog"));

        let chinese = Breadcrumb::for_location(&Location::Volumes, None);
        assert_eq!(chinese[0].label, i18n::text_untracked("scheme-location"));
        assert_eq!(chinese[1].label, i18n::text_untracked("volumes"));
        assert_eq!(chinese[0].location, None);
        assert_eq!(chinese[1].location, Some(Location::Volumes));
        assert!(chinese[1].current);

        app.i18n()
            .install_catalog(gds::i18n::Catalog::new(Language::English, &["scheme-location = fixture-location-en\nvolumes = fixture-volumes-en\nscheme-sftp = fixture-sftp\nrecent = recent\nnetwork = network\ntrash = trash"]).expect("English fixture catalog"));
        let english = Breadcrumb::for_location(&Location::Volumes, None);
        assert_eq!(english[1].label, i18n::text_untracked("volumes"));
        assert_ne!(chinese[1].label, english[1].label);
        assert_eq!(chinese[1].location, english[1].location);
        for location in [Location::Recent, Location::Trash, Location::Network] {
            let crumbs = Breadcrumb::for_location(&location, None);
            let [root] = crumbs.as_slice() else {
                panic!("expected a single root for {location:?}");
            };
            assert_eq!(root.location.as_ref(), Some(&location));
            assert!(root.scheme && root.current);
        }

        let remote = gds::service::remote::Address::parse("sftp://nas.local/home/atlas/docs")
            .expect("valid sftp address");
        let remote_crumbs = Breadcrumb::for_location(&Location::Remote(remote.clone()), None);
        assert_eq!(remote_crumbs.len(), 5);
        assert_eq!(remote_crumbs[0].label, i18n::text_untracked("scheme-sftp"));
        assert!(remote_crumbs[0].scheme);
        assert_eq!(remote_crumbs[0].location, None);
        assert_eq!(remote_crumbs[1].label, "nas.local");
        assert_eq!(remote_crumbs[2].label, "home");
        assert_eq!(remote_crumbs[3].label, "atlas");
        assert_eq!(remote_crumbs[4].label, "docs");
        assert!(remote_crumbs[4].current);
        assert_eq!(remote_crumbs[3].location, remote.parent().map(Location::Remote));
        assert_eq!(remote_crumbs[4].location, Some(Location::Remote(remote)));
        assert!(remote_crumbs[1..].iter().all(|c| c.separated && !c.scheme));
    });
    root.unmount();
}

#[test]
fn overflowing_address_bar_keeps_the_leaf_and_edit_button_visible() {
    let supervisor = Supervisor::new(false).expect("test runtime");
    let bg_scope = supervisor.scope();
    let temp = tempfile::tempdir().expect("tempdir");
    let deep = temp.path().join(
        "projects/desktop/integration/fixtures/documents/quarterly-reports/working-drafts/work",
    );
    std::fs::create_dir_all(&deep).expect("create deep directory");

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        let offscreen = harness
            .platform()
            .offscreens()
            .first()
            .cloned()
            .expect("offscreen surface");
        offscreen.set_a11y_listener(true);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(480.0),
            DevicePx(120.0),
        )));
        harness.settle(8);

        let buttons = collect_live_buttons(&offscreen);
        let root = find_button_by_label(&buttons, "/").expect("root breadcrumb button");
        let leaf = find_button_by_label(&buttons, "work").expect("leaf breadcrumb button");
        let edit = find_button_by_label(&buttons, "Edit location").expect("edit location button");

        assert!(
            root.x0 < 0.0,
            "expected deep path to overflow horizontally and scroll root crumb offscreen left, got root={root:?}, leaf={leaf:?}, edit={edit:?}"
        );

        assert!(
            leaf.x0 >= 0.0 && leaf.x0 < leaf.x1 && leaf.x1 <= edit.x0 + 1.0,
            "expected overflowing breadcrumb track to scroll right so leaf ({:.1}..{:.1}) stays visible before edit button ({:.1}..{:.1}); all buttons: {buttons:?}",
            leaf.x0,
            leaf.x1,
            edit.x0,
            edit.x1
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::system())
        .with_renderer(Box::new(noop_renderer))
        .with_size(480.0, 120.0)
        .run_on(driver, move || {
            let scope = bg_scope.clone();
            let app = crate::app::with_test_mime(Gds::install(scope.clone()));
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(i18n::prepare(Language::English).expect("English catalog"));
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences service");
            let browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: deep.clone(),
                    home: deep.clone(),
                    picker: None,
                },
                volumes::Service::new(scope),
                Rc::new(|_| {}),
            );
            view! {
                row(style:width = "100%", style:height = "48px", style:align_items = "center") {
                    {Chrome(&browser).address_bar()}
                }
            }
        })
        .expect("headless overflowing breadcrumb harness");
}

#[test]
fn clicking_outside_address_bar_exits_edit_mode() {
    let supervisor = Supervisor::new(false).expect("test runtime");
    let bg_scope = supervisor.scope();
    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path().join("work");
    std::fs::create_dir_all(&dir).expect("create work directory");

    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        let offscreen = harness
            .platform()
            .offscreens()
            .first()
            .cloned()
            .expect("offscreen surface");
        offscreen.set_a11y_listener(true);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1280.0),
            DevicePx(800.0),
        )));
        harness.settle(16);

        let browser = browser_slot.borrow().clone().expect("browser constructed");
        let buttons = collect_live_buttons(&offscreen);
        let edit = find_button_by_label(&buttons, "Edit location")
            .expect("edit location button")
            .clone();
        let leaf = buttons
            .iter()
            .find(|btn| btn.label == "work" && btn.y0 < 60.0)
            .expect("current leaf breadcrumb")
            .clone();

        let assert_editing_and_focused = |browser: &Browser, context: &str| {
            assert!(
                matches!(
                    browser.0.address_presentation.get_untracked(),
                    crate::pages::workspace::state::model::AddressPresentation::Editing { .. }
                ),
                "{context}: expected address edit mode"
            );
            let input_id = browser
                .0
                .address_node
                .get_untracked()
                .expect("address input node bound in edit mode");
            let focused = browser
                .0
                .owner
                .with(|| zgui::view::current_host().and_then(|h| h.focused().get_untracked()));
            assert_eq!(
                focused,
                Some(input_id),
                "{context}: address input must hold focus"
            );
        };

        // 1. Click Edit location button (press & release in separate frames like a real user).
        click_at(
            &mut harness,
            edit.center_x() as f32,
            edit.center_y() as f32,
            100,
        );
        assert_editing_and_focused(&browser, "after clicking Edit location");

        // 2. Clicking inside the address input itself keeps edit mode open.
        click_at(
            &mut harness,
            (edit.x0 - 40.0) as f32,
            edit.center_y() as f32,
            250,
        );
        assert_editing_and_focused(&browser, "after clicking inside address input");

        // 3. Click outside onto the blank file-list / marquee area.
        click_at(&mut harness, 700.0, 500.0, 400);
        assert!(
            matches!(
                browser.0.address_presentation.get_untracked(),
                crate::pages::workspace::state::model::AddressPresentation::Breadcrumbs
            ),
            "clicking blank file-list area outside the address bar must exit edit mode"
        );

        // 4. Click directly on the address bar blank area to re-enter edit mode.
        click_at(
            &mut harness,
            (edit.x0 - 30.0) as f32,
            edit.center_y() as f32,
            600,
        );
        assert_editing_and_focused(&browser, "after clicking address bar blank area");

        // 5. Click outside onto the sidebar blank area.
        click_at(&mut harness, 80.0, 500.0, 800);
        assert!(
            matches!(
                browser.0.address_presentation.get_untracked(),
                crate::pages::workspace::state::model::AddressPresentation::Breadcrumbs
            ),
            "clicking sidebar area outside the address bar must exit edit mode"
        );

        // 6. Click current leaf breadcrumb to enter edit mode, then click toolbar drag strip.
        click_at(
            &mut harness,
            leaf.center_x() as f32,
            leaf.center_y() as f32,
            1000,
        );
        assert_editing_and_focused(&browser, "after clicking current leaf breadcrumb");

        click_at(&mut harness, 100.0, edit.center_y() as f32, 1200);
        assert!(
            matches!(
                browser.0.address_presentation.get_untracked(),
                crate::pages::workspace::state::model::AddressPresentation::Breadcrumbs
            ),
            "clicking toolbar drag area outside the address bar must exit edit mode"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::system())
        .with_renderer(Box::new(noop_renderer))
        .with_size(1280.0, 800.0)
        .run_on(driver, move || {
            let scope = bg_scope.clone();
            let app = crate::app::with_test_mime(Gds::install(scope.clone()));
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(i18n::prepare(Language::English).expect("English catalog"));
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences service");
            let browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: dir.clone(),
                    home: dir.clone(),
                    picker: None,
                },
                volumes::Service::new(scope),
                Rc::new(|_| {}),
            );
            *slot_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .expect("headless address outside-click harness");
}

#[test]
fn dragging_across_files_top_bar_controls_suppresses_clicks_while_editing_stays_selectable() {
    let temp = tempfile::tempdir().expect("tempdir");
    let start = temp.path().join("workspace/sub");
    std::fs::create_dir_all(&start).expect("create nested dir");

    run_browser_harness(
        &start,
        (1240.0, 760.0),
        volumes::Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        |harness, browser| {
            let surface = harness.platform().offscreens()[0].clone();
            let buttons = collect_live_buttons(&surface);
            let sidebar_btn =
                find_button_by_label(&buttons, &gds::i18n::text_untracked("sidebar-toggle"))
                    .expect("sidebar toggle button")
                    .clone();
            let edit_btn = find_button_by_label(&buttons, &gds::i18n::text_untracked("path-edit"))
                .expect("edit location button")
                .clone();
            let parent_crumb = buttons
                .iter()
                .find(|btn| btn.y0 < 56.0 && btn.label == "workspace/")
                .expect("parent breadcrumb")
                .clone();

            let drag_from =
                |harness: &mut Harness<Box<dyn AppHandler>>, x: f32, y: f32, dx: f32, dy: f32| {
                    use zgui::geom::{CssPx, Point};
                    use zgui::vocab::{PointerAction, PointerButton, PointerEvent, Timestamp};

                    let start_pt = Point::new(CssPx(x), CssPx(y));
                    let end_pt = Point::new(CssPx(x + dx), CssPx(y + dy));
                    harness.deliver_to_first(SurfaceEvent::Pointer {
                        action: PointerAction::Moved,
                        event: PointerEvent::mouse(start_pt),
                        modifiers: Modifiers::NONE,
                        timestamp: Timestamp::from_origin(Duration::from_millis(100)),
                    });
                    harness.deliver_to_first(SurfaceEvent::Pointer {
                        action: PointerAction::Pressed,
                        event: PointerEvent::mouse(start_pt).with_button(PointerButton::Primary),
                        modifiers: Modifiers::NONE,
                        timestamp: Timestamp::from_origin(Duration::from_millis(100)),
                    });
                    harness.settle(6);
                    harness.deliver_to_first(SurfaceEvent::Pointer {
                        action: PointerAction::Moved,
                        event: PointerEvent::mouse(end_pt),
                        modifiers: Modifiers::NONE,
                        timestamp: Timestamp::from_origin(Duration::from_millis(120)),
                    });
                    harness.settle(6);
                    harness.deliver_to_first(SurfaceEvent::Pointer {
                        action: PointerAction::Released,
                        event: PointerEvent::mouse(end_pt).with_button(PointerButton::Primary),
                        modifiers: Modifiers::NONE,
                        timestamp: Timestamp::from_origin(Duration::from_millis(140)),
                    });
                    harness.settle(12);
                };

            // 1. Dragging on the blank area of the non-editing address bar must NOT enter edit mode.
            drag_from(
                harness,
                (edit_btn.x0 - 40.0) as f32,
                edit_btn.center_y() as f32,
                18.0,
                0.0,
            );
            assert!(
                matches!(
                    browser.0.address_presentation.get_untracked(),
                    crate::pages::workspace::state::model::AddressPresentation::Breadcrumbs
                ),
                "dragging non-editing address bar must move window instead of entering edit mode"
            );

            // 2. Dragging starting on the Edit button must NOT enter edit mode.
            drag_from(
                harness,
                edit_btn.center_x() as f32,
                edit_btn.center_y() as f32,
                0.0,
                20.0,
            );
            assert!(
                matches!(
                    browser.0.address_presentation.get_untracked(),
                    crate::pages::workspace::state::model::AddressPresentation::Breadcrumbs
                ),
                "dragging from address edit button must suppress click"
            );

            // 3. Dragging starting on the sidebar toggle button must NOT collapse the sidebar.
            let initial_sidebar = browser.sidebar_width().get_untracked();
            drag_from(
                harness,
                sidebar_btn.center_x() as f32,
                sidebar_btn.center_y() as f32,
                0.0,
                24.0,
            );
            assert_eq!(
                browser.sidebar_width().get_untracked(),
                initial_sidebar,
                "dragging from sidebar toggle button must not toggle sidebar"
            );

            // 4. Dragging starting on a parent breadcrumb chip must NOT navigate away.
            drag_from(
                harness,
                parent_crumb.center_x() as f32,
                parent_crumb.center_y() as f32,
                16.0,
                0.0,
            );
            assert_eq!(
                browser.read_untracked(|ws| ws.tab().navigation.path().map(Path::to_path_buf)),
                Some(start.clone()),
                "dragging from breadcrumb chip must not navigate"
            );

            // 5. Clicking the blank address bar still enters edit mode, and dragging inside the
            //    editing text input keeps edit mode active.
            click_at(
                harness,
                (edit_btn.x0 - 40.0) as f32,
                edit_btn.center_y() as f32,
                300,
            );
            assert!(
                matches!(
                    browser.0.address_presentation.get_untracked(),
                    crate::pages::workspace::state::model::AddressPresentation::Editing { .. }
                ),
                "clicking non-editing address bar must still enter edit mode"
            );
            drag_from(
                harness,
                (edit_btn.x0 - 80.0) as f32,
                edit_btn.center_y() as f32,
                40.0,
                0.0,
            );
            assert!(
                matches!(
                    browser.0.address_presentation.get_untracked(),
                    crate::pages::workspace::state::model::AddressPresentation::Editing { .. }
                ),
                "dragging inside the editing address input must preserve text selection/edit mode"
            );
        },
    );
}

#[test]
fn orthogonal_responsive_tiers_and_proportional_list_scaling_contracts() {
    let temp = tempfile::tempdir().expect("tempdir");
    let start = temp.path().join("workspace");
    std::fs::create_dir_all(&start).expect("create workspace");
    std::fs::write(start.join("alpha.txt"), b"a\n").expect("write alpha");
    std::fs::write(start.join("bravo.txt"), b"b\n").expect("write bravo");
    clear_recorded_tab_nodes();

    run_browser_harness(
        &start,
        (1240.0, 760.0),
        volumes::Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        |harness, browser| {
            let surface = harness.platform().offscreens()[0].clone();
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while browser.read_untracked(|ws| ws.tab().rows.len() < 2) {
                assert!(
                    std::time::Instant::now() < deadline,
                    "timed out loading fixture rows"
                );
                harness.advance(Duration::from_millis(25));
                harness.pump();
            }
            harness.settle(8);

            // 1. Wide x Normal (1240 x 760): Details toggles cleanly; Locations starts expanded.
            assert_eq!(
                Geometry(browser).width_tier_untracked(),
                gds::ui::window::WidthTier::Wide
            );
            assert_eq!(
                Geometry(browser).height_tier_untracked(),
                gds::ui::window::HeightTier::Normal
            );
            Inspection(browser).toggle_details();
            flush();
            harness.settle(8);
            assert!(browser.0.details.get_untracked());
            let loc_bounds_normal = browser
                .0
                .locations_node
                .window_bounds()
                .expect("expanded locations bounds in Normal height");
            assert!(loc_bounds_normal.size.height.0 > 60.0);

            // 2. Compact x Normal (960 x 760): Details is suppressed while Sidebar stays toggleable.
            harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
                DevicePx(960.0),
                DevicePx(760.0),
            )));
            harness.advance(Duration::from_millis(25));
            harness.settle(12);
            assert_eq!(
                Geometry(browser).width_tier_untracked(),
                gds::ui::window::WidthTier::Compact
            );
            assert!(!Geometry(browser).details_permitted_untracked());
            assert_eq!(browser.sidebar_width().get_untracked(), SIDEBAR_WIDTH);
            UiState(browser).toggle_sidebar();
            flush();
            harness.settle(8);
            assert_eq!(
                browser.sidebar_width().get_untracked(),
                COLLAPSED_SIDEBAR_WIDTH
            );
            UiState(browser).toggle_sidebar();
            flush();
            harness.settle(8);
            assert_eq!(browser.sidebar_width().get_untracked(), SIDEBAR_WIDTH);

            // 3. Compact x Micro (960 x 440): Locations auto-collapses without mutating preferences,
            //    toolbar exposes `page-actions` (`...`), and Ctrl+F opens + Esc collapses the 24px
            //    footer filter.
            harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
                DevicePx(960.0),
                DevicePx(440.0),
            )));
            harness.advance(Duration::from_millis(25));
            harness.settle(12);
            assert_eq!(
                Geometry(browser).height_tier_untracked(),
                gds::ui::window::HeightTier::Micro
            );
            assert!(
                !browser
                    .0
                    .preferences
                    .snapshot()
                    .files
                    .sidebar
                    .locations_collapsed,
                "Micro height auto-collapse must not mutate persisted locations_collapsed preference"
            );
            let buttons_micro = collect_live_buttons(&surface);
            let page_menu_btn =
                find_button_by_label(&buttons_micro, &gds::i18n::text_untracked("page-tools"))
                    .expect("toolbar trailing ... page-tools button in Micro height");
            assert!(
                page_menu_btn.y1 <= 48.0,
                "expected ... page-actions button inside 48px toolbar when H < 520, got {page_menu_btn:?}"
            );
            let filter_btn =
                find_button_by_label(&buttons_micro, &gds::i18n::text_untracked("filter"))
                    .expect("24px footer Search trigger button in Micro height");
            assert!(
                (filter_btn.y1 - filter_btn.y0 - 24.0).abs() <= 1.0 && filter_btn.y0 >= 408.0,
                "expected 24px subordinate filter button inside 32px footer, got {filter_btn:?}"
            );

            browser.focus_content();
            harness.settle(4);
            send_key_chord(harness, KeyEvent::character("f"), Modifiers::CONTROL);
            assert!(
                browser.0.footer_filter_open.get_untracked() && browser.0.filter_node.is_bound(),
                "Ctrl+F in Micro height must expand and bind the inline footer filter"
            );
            Navigator(browser).filter("alpha".to_owned());
            flush();
            harness.settle(6);
            assert_eq!(browser.read_untracked(|ws| ws.tab().rows.len()), 1);

            send_key_chord(
                harness,
                KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
                Modifiers::NONE,
            );
            assert!(
                browser.0.filter.get_untracked().is_empty()
                    && !browser.0.footer_filter_open.get_untracked(),
                "Escape in Micro height must clear filter text and collapse the footer filter"
            );

            // 4. Proportional list scaling at 20px font size (`scale = 20 / DEFAULT_SIZE`).
            harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
                DevicePx(1240.0),
                DevicePx(760.0),
            )));
            harness.advance(Duration::from_millis(25));
            browser.0.owner.with(|| {
                Gds::current()
                    .appearance()
                    .typography()
                    .apply(&gds::appearance::typography::Preferences {
                        family: None,
                        size: 20.0,
                    })
                    .expect("valid 20px font size");
            });
            flush();
            harness.settle(12);
            let expected_scale = 20.0_f32 / gds::appearance::typography::DEFAULT_SIZE;
            assert!(
                (Geometry(browser).list_row_height_untracked() - 40.0 * expected_scale).abs()
                    < 0.05,
                "expected scaled 40px list row height, got {}",
                Geometry(browser).list_row_height_untracked()
            );
            assert!(
                (browser
                    .0
                    .owner
                    .with(|| Geometry(browser).list_header_height())
                    - 30.0 * expected_scale)
                    .abs()
                    < 0.05,
                "expected scaled 30px list header height"
            );
        },
    );
}

#[test]
fn volumes_page_saves_and_displays_the_selected_mount_point() {
    use super::collect_live_role;
    use crate::pages::workspace::projection::rows::{Loaded, Rows};
    use zgui::vocab::Role;

    let temp = tempfile::tempdir().expect("mount roots");
    let primary = temp.path().join("disk");
    let secondary = primary.join("alternate");
    std::fs::create_dir_all(&secondary).expect("mount points");
    let volume = volumes::Volume {
        id: volumes::VolumeId {
            stable: Some("test-disk".into()),
            attachment: "disk".into(),
        },
        object: "disk".into(),
        drive: None,
        backing_encrypted: None,
        crypto_uuid: None,
        name: "Data".into(),
        size: 0,
        label: "Data".into(),
        filesystem: "ext4".into(),
        read_only: false,
        locked: false,
        mountable: true,
        system_mount: false,
        mount_points: vec![primary.clone(), secondary.clone()],
        visible: true,
        hint_icon_name: None,
        hint_symbolic_icon_name: None,
    };
    run_browser_harness(
        temp.path(),
        (1280.0, 800.0),
        volumes::Snapshot {
            volumes: vec![volume],
            ..Default::default()
        },
        |browser| AnyView::new(browser.view()),
        |harness, browser| {
            // Supply the completed collection load at the UDisks boundary.
            let (id, request) = browser.update(|state| {
                let tab = state.tab_mut();
                (
                    tab.id,
                    tab.navigation
                        .prepare_open(Location::Volumes, None, Default::default()),
                )
            });
            Rows(browser).finish_collection_load(id, &request, Loaded::Volumes);
            flush();
            harness.settle(16);
            let surface = harness.platform().offscreens()[0].clone();
            let buttons = collect_live_buttons(&surface);
            let trigger = find_button_by_label(&buttons, primary.to_str().expect("fixture path"))
                .unwrap_or_else(|| panic!("missing primary mount trigger in {buttons:?}"));
            click_at(
                harness,
                trigger.center_x() as f32,
                trigger.center_y() as f32,
                100,
            );
            let items = collect_live_role(&surface, Role::MenuItemCheckBox);
            let (choice, _) = items
                .iter()
                .find(|(item, _)| item.label == secondary.to_string_lossy())
                .expect("alternate mount in menu");
            click_at(
                harness,
                choice.center_x() as f32,
                choice.center_y() as f32,
                200,
            );
            assert_eq!(
                browser
                    .0
                    .preferences
                    .snapshot()
                    .files
                    .volume_mount_points
                    .get("test-disk"),
                Some(&secondary)
            );
            let buttons = collect_live_buttons(&surface);
            assert!(
                find_button_by_label(&buttons, secondary.to_str().expect("fixture path")).is_some()
            );
        },
    );
}

#[test]
fn extensions_page_discloses_thumbnailers_and_warns_when_unsandboxed() {
    use super::collect_live_nodes;
    use gds::service::file_inspection::{ExternalThumbnailers, ThumbnailerInfo};

    let temp = tempfile::tempdir().expect("tempdir");
    run_browser_harness(
        temp.path(),
        (1280.0, 1400.0),
        volumes::Snapshot::default(),
        |browser| {
            browser
                .settings_view()
                .extensions_with_thumbnailer(ThumbnailerInfo {
                    id: "test-image-thumbnailer".into(),
                    path: "/test/image.thumbnailer".into(),
                    executable: "/test/thumb".into(),
                    mime_types: vec!["image/avif".into()],
                    user_override: false,
                })
        },
        |harness, browser| {
            let surface = harness.platform().offscreens()[0].clone();
            let shows_text = |text: &str| {
                collect_live_nodes(&surface, None)
                    .iter()
                    .any(|(entry, _)| entry.label == text)
            };
            let header = i18n::text_untracked("thumbnailers-discovered");
            let disclosure = || {
                collect_live_buttons(&surface)
                    .into_iter()
                    .find(|button| button.expanded.is_some() && button.label.contains(&header))
                    .expect("discovered thumbnailers disclosure")
            };
            let closed = disclosure();
            assert_eq!(closed.expanded, Some(false));
            assert!(!shows_text("test-image-thumbnailer"));
            click_at(
                harness,
                closed.center_x() as f32,
                closed.center_y() as f32,
                100,
            );
            assert_eq!(disclosure().expanded, Some(true));
            assert!(shows_text("test-image-thumbnailer"));
            assert!(shows_text("AVIF"));

            let warning = i18n::text_untracked(if ExternalThumbnailers::BWRAP_SUPPORTED {
                "thumbnailers-unsandboxed-warning"
            } else {
                "thumbnailers-unsandboxed-warning-non-linux"
            });
            browser.edit_preferences(|prefs| prefs.thumbnailers.use_bwrap = true);
            flush();
            harness.settle(8);
            assert!(!shows_text(&warning));
            browser.edit_preferences(|prefs| prefs.thumbnailers.use_bwrap = false);
            flush();
            harness.settle(8);
            assert!(shows_text(&warning));
        },
    );
}

#[cfg(all(feature = "files-e2e", target_os = "linux"))]
#[test]
fn enabling_external_thumbnailers_refreshes_video_thumbnails_in_grid_and_details() {
    use std::process::Command;

    use gds::ui::file_inspection::State as InspectionState;
    use zgui::{
        render::{RenderTarget, Renderer},
        runtime::AppError,
        vocab::Role,
    };
    use zgui_render_wgpu::{SharedGraphics, wgpu};

    use super::{click_button, collect_live_role};

    let has_tool = |name: &str| {
        Command::new(name)
            .env_remove("LD_LIBRARY_PATH")
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
            || Command::new(name)
                .env_remove("LD_LIBRARY_PATH")
                .arg("--version")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
    };
    if !has_tool("ffmpeg") || !has_tool("bwrap") || !has_tool("ffmpegthumbnailer") {
        return;
    }

    let graphics = SharedGraphics::new();
    if graphics.open_gpu().is_err() {
        return;
    }

    let temp = tempfile::tempdir().expect("tempdir");
    let start = temp.path().to_path_buf();
    let video_path = start.join("clip.mp4");
    let generated = Command::new("ffmpeg")
        .env_remove("LD_LIBRARY_PATH")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=0.5:size=320x240:rate=10",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&video_path)
        .status()
        .expect("spawn ffmpeg");
    assert!(
        generated.success() && video_path.is_file(),
        "ffmpeg fixture generation must succeed"
    );

    let window_graphics = graphics.clone();
    let offscreen_graphics = graphics.clone();
    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let start_driver = start.clone();

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        if let Some(offscreen) = harness.platform().offscreens().first() {
            offscreen.set_a11y_listener(true);
        }
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1280.0),
            DevicePx(920.0),
        )));
        harness.settle(16);

        let browser = browser_slot.borrow().clone().expect("browser constructed");
        // Wait for directory load so clip.mp4 is listed.
        let load_deadline = std::time::Instant::now() + Duration::from_secs(5);
        while browser.read_untracked(|state| state.tab().rows.is_empty()) {
            assert!(
                std::time::Instant::now() < load_deadline,
                "timed out waiting for temp dir listing"
            );
            harness.advance(Duration::from_millis(20));
            harness.pump();
            flush();
            harness.settle(4);
            std::thread::sleep(Duration::from_millis(10));
        }

        crate::pages::workspace::panes::inspection::tests::clear_recorded_artwork_nodes();
        Navigator(&browser).toggle_view();
        Inspection(&browser).toggle_details();
        crate::pages::workspace::shell::keyboard::Keyboard(&browser).select_row(0, Modifiers::NONE);
        flush();
        harness.settle(16);

        assert!(
            crate::pages::workspace::panes::inspection::tests::tile_thumb_node("clip.mp4")
                .is_none(),
            "video thumbnail must not exist before external thumbnailers are enabled"
        );
        assert!(
            crate::pages::workspace::panes::inspection::tests::details_fallback_node().is_some(),
            "details panel must start on fallback icon before external thumbnailers are enabled"
        );

        // Open Settings -> Extensions, wait for bwrap probe, and click the Enable switch.
        UiState(&browser).toggle_settings();
        flush();
        harness.settle(16);

        let surface = harness.platform().offscreens()[0].clone();
        let ext_label = gds::i18n::text_untracked("settings-extensions");
        click_button(&mut harness, &ext_label);
        let probe_deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut clicked_switch = false;
        while std::time::Instant::now() < probe_deadline {
            harness.advance(Duration::from_millis(30));
            harness.pump();
            flush();
            harness.settle(8);
            let buttons = collect_live_buttons(&surface);
            let tags_btn =
                find_button_by_label(&buttons, &gds::i18n::text_untracked("tags-detect"));
            let thumb_btn =
                find_button_by_label(&buttons, &gds::i18n::text_untracked("thumbnailers-detect"));
            if let (Some(tags_btn), Some(thumb_btn)) = (tags_btn, thumb_btn) {
                let switches = collect_live_role(&surface, Role::Switch);
                let mut candidates: Vec<_> = switches
                    .into_iter()
                    .filter(|(sw, disabled)| {
                        !disabled && sw.y0 > tags_btn.y1 && sw.y1 < thumb_btn.y0
                    })
                    .collect();
                candidates.sort_by(|a, b| a.0.y0.total_cmp(&b.0.y0));
                if let Some((enable_sw, _)) = candidates.first() {
                    click_at(
                        &mut harness,
                        enable_sw.center_x() as f32,
                        enable_sw.center_y() as f32,
                        100,
                    );
                    harness.settle(12);
                    clicked_switch = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(
            clicked_switch,
            "enable external thumbnailers switch must become enabled after bwrap probe"
        );
        assert!(
            browser.0.preferences.snapshot().thumbnailers.enabled,
            "clicking the Enable external thumbnailers switch must enable thumbnailers in preferences"
        );

        // Return to directory view and wait for sandboxed ffmpegthumbnailer to populate both Grid & Details.
        crate::pages::workspace::panes::inspection::tests::clear_recorded_artwork_nodes();
        UiState(&browser).toggle_settings();
        flush();
        harness.settle(12);

        let clip_source = browser.read_untracked(|state| {
            state
                .tab()
                .rows
                .iter()
                .find_map(|row| match row {
                    crate::pages::workspace::state::model::Row::File(entry)
                        if entry.path == start_driver.join("clip.mp4") =>
                    {
                        Some(entry.inspection_source())
                    }
                    _ => None,
                })
                .expect("clip.mp4 row present")
        });

        let thumb_deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut ready = false;
        while std::time::Instant::now() < thumb_deadline {
            harness.advance(Duration::from_millis(30));
            harness.pump();
            flush();
            harness.settle(6);
            let cache = browser.0.inspections.get_untracked();
            let peek_ready = Signal::derive_local({
                let cache = cache.clone();
                let clip_source = clip_source.clone();
                move || {
                    cache
                        .peek(&clip_source)
                        .is_some_and(|snap| matches!(snap.thumbnail, InspectionState::Ready(_)))
                }
            })
            .get_untracked();
            if peek_ready
                && crate::pages::workspace::panes::inspection::tests::tile_thumb_node("clip.mp4")
                    .is_some()
                && crate::pages::workspace::panes::inspection::tests::details_thumb_node().is_some()
                && crate::pages::workspace::panes::inspection::tests::details_fallback_node()
                    .is_none()
            {
                ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            ready,
            "enabling external thumbnailers must generate and display clip.mp4 thumbnail in both Grid view and Details panel (external={:?}, tile={:?}, details={:?}, details_fallback={:?}, thumb_state={:?})",
            browser
                .0
                .external_thumbnailers
                .borrow()
                .as_ref()
                .map(|e| e.entry_count()),
            crate::pages::workspace::panes::inspection::tests::tile_thumb_node("clip.mp4")
                .is_some(),
            crate::pages::workspace::panes::inspection::tests::details_thumb_node().is_some(),
            crate::pages::workspace::panes::inspection::tests::details_fallback_node().is_some(),
            Signal::derive_local({
                let cache = browser.0.inspections.get_untracked();
                let clip_source = clip_source.clone();
                move || {
                    cache.peek(&clip_source).map(|snap| match snap.thumbnail {
                        InspectionState::NotRequested => "NotRequested".to_owned(),
                        InspectionState::Loading => "Loading".to_owned(),
                        InspectionState::Ready(_) => "Ready".to_owned(),
                        InspectionState::Unavailable => "Unavailable".to_owned(),
                        InspectionState::TooLarge => "TooLarge".to_owned(),
                        InspectionState::Failed(err) => format!("Failed({err})"),
                    })
                }
            })
            .get_untracked(),
        );

        gds::service::file_inspection::invalidate_thumbnail_cache(&start_driver.join("clip.mp4"));
        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::system())
        .with_size(1280.0, 920.0)
        .with_renderer(Box::new(move |_, target: RenderTarget| {
            let mut r = window_graphics.renderer_offscreen(
                target,
                wgpu::TextureFormat::Rgba8Unorm,
                false,
            )?;
            zgui_render_vector_vello::attach(&mut r, target.size);
            Ok::<_, AppError>(Box::new(r) as Box<dyn Renderer>)
        }))
        .with_offscreen_renderer(Box::new(move |target: RenderTarget| {
            let mut r = offscreen_graphics.renderer_offscreen(
                target,
                wgpu::TextureFormat::Rgba8Unorm,
                false,
            )?;
            zgui_render_vector_vello::attach(&mut r, target.size);
            Ok::<_, AppError>(Box::new(r) as Box<dyn Renderer>)
        }))
        .run_on(driver, move || {
            let scope = bg_scope.clone();
            let app = crate::app::with_test_mime(Gds::install(scope.clone()));
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(i18n::prepare(Language::Chinese).expect("Chinese catalog"));
            let mut initial = preferences::Preferences::default();
            initial.thumbnailers.enabled = false;
            let _prefs =
                preferences::Service::install(initial, &scope).expect("preferences service");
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
        .expect("video thumbnail e2e test ran");
}
