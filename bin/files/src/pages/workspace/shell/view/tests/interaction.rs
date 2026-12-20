use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gds::app::Gds;
use gds::i18n::Language;
use gds::service::task_manager::{Scope, Supervisor};
use zgui::app::Fonts;
use zgui::geom::{CssPx, DevicePx, Point, Size};
use zgui::platform::{AppHandler, PlatformError, SurfaceEvent};
use zgui::prelude::GetUntracked;
use zgui::vocab::{
    KeyCode, KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, PointerAction, PointerButton,
    PointerEvent, Role, Timestamp,
};
use zgui_platform_headless::Harness;

use super::{
    clear_view_probes, click_node_center, footer_terminal_node, noop_renderer, send_key_chord,
};
use crate::entities::location::{Location, places::Places, volumes};
use crate::entities::preferences;
use crate::pages::workspace::{
    navigation::Navigator,
    panes::MenuHost,
    projection::Rows,
    shell::{Browser, keyboard::Keyboard},
    state::{
        LaunchOptions,
        menus::Surface,
        model::{Prompt, Row},
    },
};
use crate::shared::i18n as files_i18n;

#[track_caller]
fn wait_until(
    harness: &mut Harness<Box<dyn AppHandler>>,
    timeout: Duration,
    description: &str,
    mut ready: impl FnMut() -> bool,
) {
    let deadline = Instant::now() + timeout;
    'wait: loop {
        harness.pump();
        let outcome = zgui::reactive::flush();
        if ready() {
            break 'wait;
        }
        if outcome.needs_another_frame {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {description}"
            );
            continue;
        }
        let surfaces = harness.platform().offscreens();
        while !harness.platform().has_pending_wakes()
            && !surfaces.iter().any(|surface| surface.has_pending_redraw())
        {
            if ready() {
                break 'wait;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {description}"
            );
            std::thread::yield_now();
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {description}"
        );
    }
}

#[test]
fn footer_terminal_icon_button_pointer_clicks_open_on_first_click_and_close_on_second_click() {
    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).expect("create home");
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
        assert!(
            !browser.chrome().terminal.get_untracked(),
            "terminal dock starts closed"
        );

        let term_btn = footer_terminal_node().expect("recorded footer terminal IconButton NodeRef");

        // 1st click opens terminal dock; 2nd click closes it; 3rd opens; 4th closes!
        for (click_idx, expected_open) in [true, false, true, false].into_iter().enumerate() {
            click_node_center(&mut harness, term_btn);
            assert_eq!(
                browser.chrome().terminal.get_untracked(),
                expected_open,
                "footer terminal IconButton click #{} expected terminal == {expected_open}",
                click_idx + 1
            );
        }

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
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences service");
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
        .expect("footer terminal button click toggle harness");
}

#[test]
fn content_focus_single_dispatch_and_open_menu_or_columns_portal_isolates_workspace_shortcuts() {
    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).expect("create home");
    std::fs::write(home.join("alpha.txt"), b"a\n").expect("write alpha.txt");
    std::fs::write(home.join("beta.txt"), b"b\n").expect("write beta.txt");
    std::fs::write(home.join("gamma.txt"), b"c\n").expect("write gamma.txt");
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
        wait_until(
            &mut harness,
            Duration::from_secs(3),
            "3 directory rows to load",
            || browser.read_untracked(|state| state.tab().rows.len() >= 3),
        );
        zgui::reactive::flush();
        harness.settle(8);

        // 1. Single-dispatch verification when `content_focus` holds focus:
        //    Selecting row 0 and pressing `ArrowDown` ONCE must advance to row 1 (never row 2!).
        browser.focus().content.focus();
        Keyboard(&browser).select_row(0, Modifiers::NONE);
        zgui::reactive::flush();
        harness.settle(4);

        send_key_chord(
            &mut harness,
            KeyEvent::named(NamedKey::ArrowDown, PhysicalKey::Code(KeyCode::ArrowDown)),
            Modifiers::NONE,
        );
        let selected_idx = browser.read_untracked(|state| {
            let tab = state.tab();
            let key = tab
                .navigation
                .view()
                .selection
                .as_slice()
                .first()
                .expect("single selected key");
            tab.backing.position(key).expect("selected row index")
        });
        assert_eq!(
            selected_idx, 1,
            "single ArrowDown on content_focus must advance selection by 1 row (to index 1, never 2)"
        );

        // Open a 2nd tab and record a recent location so `Ctrl+W` and `Alt+C` are observable.
        Navigator(&browser).new_tab(None);
        browser.update(|state| {
            state.places.record(Location::from(state.home.as_path()));
        });
        zgui::reactive::flush();
        harness.settle(8);
        assert_eq!(browser.read_untracked(|state| state.tabs.len()), 2);
        assert_eq!(browser.read_untracked(|state| state.places.recent.len()), 1);

        // 2. Open menu (`show_app_menu`) isolation — both when portaled menu holds focus
        //    and when trigger / `root_focus` holds focus!
        MenuHost(&browser).show_app_menu();
        zgui::reactive::flush();
        harness.settle(8);
        assert!(browser.services().menus.is_open());

        for focus_root in [false, true] {
            if focus_root {
                browser.focus().root.focus();
                harness.settle(4);
            }
            send_key_chord(&mut harness, KeyEvent::character("b"), Modifiers::CONTROL);
            send_key_chord(&mut harness, KeyEvent::character("w"), Modifiers::CONTROL);
            send_key_chord(&mut harness, KeyEvent::character("c"), Modifiers::ALT);
            assert!(
                browser.sidebar().open.get_untracked(),
                "open menu must block Ctrl+B (focus_root={focus_root})"
            );
            assert_eq!(
                browser.read_untracked(|state| state.tabs.len()),
                2,
                "open menu must block Ctrl+W (focus_root={focus_root})"
            );
            assert_eq!(
                browser.read_untracked(|state| state.places.recent.len()),
                1,
                "open menu must block Alt+C ClearRecent (focus_root={focus_root})"
            );
            assert!(
                browser.services().menus.is_open(),
                "menu stays open across unhandled workspace chords (focus_root={focus_root})"
            );
        }

        send_key_chord(
            &mut harness,
            KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
            Modifiers::NONE,
        );
        assert!(
            !browser.services().menus.is_open(),
            "Escape must close open application menu cleanly"
        );

        // 3. `Surface::Columns` portaled `Dialog` isolation — both when portaled dialog holds focus
        //    and when `content_focus` holds focus!
        Rows(&browser).configure_columns();
        zgui::reactive::flush();
        harness.settle(8);
        assert!(matches!(
            browser.services().menus.surface.get_untracked(),
            Surface::Columns { .. }
        ));

        for focus_content in [false, true] {
            if focus_content {
                browser.focus().content.focus();
                harness.settle(4);
            }
            send_key_chord(&mut harness, KeyEvent::character("b"), Modifiers::CONTROL);
            send_key_chord(&mut harness, KeyEvent::character("w"), Modifiers::CONTROL);
            if focus_content {
                // When `DialogContent` itself holds focus, `Alt+C` is `DialogActions`'s own Cancel mnemonic;
                // when `content_focus` holds focus, `menus.is_open()` must block `Alt+C` (`ClearRecent`).
                send_key_chord(&mut harness, KeyEvent::character("c"), Modifiers::ALT);
            }
            send_key_chord(&mut harness, KeyEvent::character("m"), Modifiers::ALT);
            assert!(
                browser.sidebar().open.get_untracked(),
                "Surface::Columns must block Ctrl+B (focus_content={focus_content})"
            );
            assert_eq!(
                browser.read_untracked(|state| state.tabs.len()),
                2,
                "Surface::Columns must block Ctrl+W (focus_content={focus_content})"
            );
            assert_eq!(
                browser.read_untracked(|state| state.places.recent.len()),
                1,
                "Surface::Columns must block Alt+C ClearRecent (focus_content={focus_content})"
            );
            assert!(
                matches!(
                    browser.services().menus.surface.get_untracked(),
                    Surface::Columns { .. }
                ),
                "Surface::Columns must not be overwritten by Alt+M (focus_content={focus_content})"
            );
        }

        send_key_chord(
            &mut harness,
            KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
            Modifiers::NONE,
        );
        assert!(
            !browser.services().menus.is_open(),
            "Escape must close Surface::Columns dialog cleanly"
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
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences service");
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
        .expect("single-dispatch and portal isolation harness");
}

#[test]
fn context_menu_dismissal_modal_scope_cleanup_and_shift_delete_alt_mnemonics() {
    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).expect("create home");
    std::fs::write(home.join("victim.txt"), b"bye\n").expect("write victim.txt");
    clear_view_probes();

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let start = home.clone();

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1280.0),
            DevicePx(800.0),
        )));
        harness.settle(16);

        let browser = browser_slot.borrow().clone().expect("browser constructed");
        wait_until(
            &mut harness,
            Duration::from_secs(3),
            "victim.txt to load",
            || browser.read_untracked(|state| !state.tab().rows.is_empty()),
        );
        zgui::reactive::flush();
        harness.settle(8);

        // 1. Right-click empty directory space -> click "New Folder" (first item) ->
        //    context menu must dismiss immediately and stay dismissed after creating the folder.
        let menu_origin = Point::new(CssPx(640.0), CssPx(420.0));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(menu_origin).with_button(PointerButton::Secondary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(menu_origin).with_button(PointerButton::Secondary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(8);
        zgui::reactive::flush();
        assert!(
            browser.services().menus.is_open(),
            "right-clicking empty directory space must open directory context menu"
        );

        // Opening the context menu via right-click must NOT pre-highlight/focus item 0:
        // pressing Enter before any pointer hover or ArrowDown must leave the menu open
        // without triggering item 0 ("New Folder").
        send_key_chord(
            &mut harness,
            KeyEvent::named(NamedKey::Enter, PhysicalKey::Code(KeyCode::Enter)),
            Modifiers::NONE,
        );
        assert!(
            matches!(browser.prompts().active().get_untracked(), Prompt::Closed),
            "context menu must not pre-focus item 0 on open"
        );
        assert!(
            browser.services().menus.is_open(),
            "unfocused Enter on newly opened context menu must keep menu open"
        );

        // Click the first menu item ("New Folder") inside the anchored context menu.
        let first_item_pos = Point::new(CssPx(680.0), CssPx(438.0));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(first_item_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(first_item_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(8);
        zgui::reactive::flush();
        assert!(
            matches!(
                browser.prompts().active().get_untracked(),
                Prompt::Name { .. }
            ),
            "clicking New Folder must open NameForm prompt"
        );
        assert!(
            !browser.services().menus.is_open(),
            "clicking New Folder in context menu must immediately dismiss the context menu"
        );

        // Submit the new folder with Enter and wait for creation.
        send_key_chord(
            &mut harness,
            KeyEvent::named(NamedKey::Enter, PhysicalKey::Code(KeyCode::Enter)),
            Modifiers::NONE,
        );
        wait_until(
            &mut harness,
            Duration::from_secs(3),
            "created folder to appear",
            || browser.read_untracked(|state| state.tab().rows.len() >= 2),
        );
        zgui::reactive::flush();
        harness.settle(8);
        assert!(
            !browser.services().menus.is_open(),
            "context menu must remain closed after new folder creation completes"
        );

        // 2. Opening and closing a `DialogScope::enter()` modal (`Surface::Columns`) must NOT
        //    leak `modal_scopes` in `KeytipRegistry` (which would block subsequent shortcuts
        //    and suppress modal `Alt` keytips).
        Rows(&browser).configure_columns();
        zgui::reactive::flush();
        harness.settle(8);
        assert!(gds::ui::keytips::has_active_modal_scope());
        send_key_chord(
            &mut harness,
            KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
            Modifiers::NONE,
        );
        assert!(
            !gds::ui::keytips::has_active_modal_scope(),
            "closing Surface::Columns must clean up its modal scope from KeytipRegistry"
        );

        let collect_labels = |harness: &Harness<Box<dyn AppHandler>>| -> Vec<String> {
            let Some(surface) = harness.platform().offscreens().first().cloned() else {
                return Vec::new();
            };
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
            let Some(root_id) = root else {
                return Vec::new();
            };
            let mut stack = vec![root_id];
            let mut seen = HashSet::new();
            let mut labels = Vec::new();
            while let Some(id) = stack.pop() {
                if !seen.insert(id) {
                    continue;
                }
                let Some(node) = nodes.get(&id) else {
                    continue;
                };
                if node.role() == Role::Label
                    && let Some(lbl) = node.label()
                {
                    labels.push(lbl.to_owned());
                }
                for &child in node.children().iter().rev() {
                    stack.push(child);
                }
            }
            labels
        };

        // Holding `Alt` in the workspace after closing `Surface::Columns` must still reveal
        // workspace keytip badges (e.g., `"M"` on the application menu button).
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::named(NamedKey::Alt, PhysicalKey::Code(KeyCode::AltLeft)),
            modifiers: Modifiers::ALT,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(6);
        zgui::reactive::flush();
        harness.settle(4);
        let workspace_labels = collect_labels(&harness);
        assert!(
            workspace_labels.iter().any(|lbl| lbl == "M"),
            "workspace Alt keytip 'M' must appear after closing Surface::Columns, got {workspace_labels:?}"
        );
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Released,
            event: KeyEvent::named(NamedKey::Alt, PhysicalKey::Code(KeyCode::AltLeft)),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(6);
        zgui::reactive::flush();

        // 3. Select `victim.txt` and press `Shift+Delete` -> `Alt+C` cancels, then `Shift+Delete`
        //    again -> `Alt+A` confirms permanent deletion.
        let victim_idx = browser.read_untracked(|state| {
            state
                .tab()
                .rows
                .iter()
                .position(|row| row.label() == "victim.txt")
                .expect("victim.txt row")
        });
        browser.focus().content.focus();
        Keyboard(&browser).select_row(victim_idx, Modifiers::NONE);
        zgui::reactive::flush();
        harness.settle(6);

        send_key_chord(
            &mut harness,
            KeyEvent::named(NamedKey::Delete, PhysicalKey::Code(KeyCode::Delete)),
            Modifiers::SHIFT,
        );
        assert!(
            matches!(
                browser.prompts().active().get_untracked(),
                Prompt::Confirm { .. }
            ),
            "Shift+Delete must open permanent delete confirmation prompt"
        );
        assert!(
            gds::ui::keytips::has_active_modal_scope(),
            "Prompt::Confirm must activate modal DialogScope"
        );

        // Holding `Alt` inside `Prompt::Confirm` must mount the modal `"A"` and `"C"` keytip
        // badges while suppressing workspace `"M"`.
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::named(NamedKey::Alt, PhysicalKey::Code(KeyCode::AltLeft)),
            modifiers: Modifiers::ALT,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(6);
        zgui::reactive::flush();
        harness.settle(4);
        let modal_labels = collect_labels(&harness);
        assert!(
            modal_labels.iter().any(|lbl| lbl == "A")
                && modal_labels.iter().any(|lbl| lbl == "C")
                && !modal_labels.iter().any(|lbl| lbl == "M"),
            "holding Alt inside Shift+Delete confirmation must show modal 'A'/'C' keytips and suppress workspace 'M', got {modal_labels:?}"
        );
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Released,
            event: KeyEvent::named(NamedKey::Alt, PhysicalKey::Code(KeyCode::AltLeft)),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(6);
        zgui::reactive::flush();

        // Cancel via `Alt+C`.
        send_key_chord(&mut harness, KeyEvent::character("c"), Modifiers::ALT);
        assert!(
            matches!(browser.prompts().active().get_untracked(), Prompt::Closed),
            "Alt+C must cancel the Shift+Delete confirmation dialog"
        );
        assert!(
            !gds::ui::keytips::has_active_modal_scope(),
            "cancelling Prompt::Confirm must release its modal DialogScope"
        );
        assert!(home.join("victim.txt").exists());

        // Re-open with `Shift+Delete` and confirm via `Alt+A`.
        browser.focus().content.focus();
        Keyboard(&browser).select_row(victim_idx, Modifiers::NONE);
        zgui::reactive::flush();
        harness.settle(6);
        send_key_chord(
            &mut harness,
            KeyEvent::named(NamedKey::Delete, PhysicalKey::Code(KeyCode::Delete)),
            Modifiers::SHIFT,
        );
        assert!(matches!(
            browser.prompts().active().get_untracked(),
            Prompt::Confirm { .. }
        ));

        send_key_chord(&mut harness, KeyEvent::character("a"), Modifiers::ALT);
        assert!(
            matches!(browser.prompts().active().get_untracked(), Prompt::Closed),
            "Alt+A must confirm the Shift+Delete permanent deletion dialog"
        );
        wait_until(
            &mut harness,
            Duration::from_secs(3),
            "Alt+A permanent delete to remove victim.txt",
            || !home.join("victim.txt").exists(),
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
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences service");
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
        .expect("context menu, modal scope cleanup, and Shift+Delete Alt mnemonics harness");
}

#[test]
fn typeahead_filename_matching_and_auto_focus_search_switch() {
    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).expect("create home");
    std::fs::create_dir(home.join("My Documents")).expect("create My Documents");
    std::fs::create_dir(home.join("My Pictures")).expect("create My Pictures");
    for name in [
        "Cargo.toml",
        "config.toml",
        "const.rs",
        "Lemur.txt",
        "Leopard.txt",
        "Lion.txt",
        "Llama.txt",
        "notes.txt",
        "zeta.txt",
    ] {
        std::fs::write(home.join(name), b"x\n").expect("write fixture");
    }
    for i in 1..=25 {
        std::fs::write(home.join(format!("item-{i:02}.txt")), b"x\n").expect("write filler");
    }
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
        wait_until(
            &mut harness,
            Duration::from_secs(3),
            "fixture directory to load",
            || browser.read_untracked(|state| state.tab().rows.len() >= 36),
        );
        zgui::reactive::flush();
        harness.settle(8);

        let selected_label = |browser: &Browser| -> Option<String> {
            browser.read_untracked(|state| {
                let tab = state.tab();
                let key = tab.navigation.view().selection.as_slice().first()?;
                let idx = tab.backing.position(key)?;
                tab.rows.get(idx).map(Row::label)
            })
        };

        let send_key_at =
            |harness: &mut Harness<Box<dyn AppHandler>>, event: KeyEvent, at_ms: u64| {
                let stamp = Timestamp::from_origin(Duration::from_millis(at_ms));
                harness.deliver_to_first(SurfaceEvent::Key {
                    state: KeyState::Pressed,
                    event: event.clone(),
                    modifiers: Modifiers::NONE,
                    timestamp: stamp,
                });
                harness.deliver_to_first(SurfaceEvent::Key {
                    state: KeyState::Released,
                    event,
                    modifiers: Modifiers::NONE,
                    timestamp: stamp,
                });
                harness.settle(4);
                zgui::reactive::flush();
            };

        assert!(
            !browser
                .services()
                .preferences
                .snapshot()
                .files
                .auto_focus_search
        );
        browser.focus().content.focus();
        zgui::reactive::flush();
        harness.settle(4);

        // 1. Continuous multi-key prefix matching ("c", "o", "n", "s").
        send_key_at(&mut harness, KeyEvent::character("c"), 100);
        assert_eq!(selected_label(&browser).as_deref(), Some("Cargo.toml"));
        assert!(browser.inputs().filter.get_untracked().is_empty());
        assert!(browser.focus().list_focus_visible.get_untracked());

        send_key_at(&mut harness, KeyEvent::character("o"), 250);
        assert_eq!(selected_label(&browser).as_deref(), Some("config.toml"));

        send_key_at(&mut harness, KeyEvent::character("n"), 400);
        assert_eq!(selected_label(&browser).as_deref(), Some("config.toml"));

        send_key_at(&mut harness, KeyEvent::character("s"), 550);
        assert_eq!(selected_label(&browser).as_deref(), Some("const.rs"));

        // 2. Repeated same character cycles ("l", "l") and distinct key switches to prefix ("a" -> "lla").
        send_key_at(&mut harness, KeyEvent::character("l"), 2000);
        assert_eq!(selected_label(&browser).as_deref(), Some("Lemur.txt"));
        send_key_at(&mut harness, KeyEvent::character("l"), 2150);
        assert_eq!(selected_label(&browser).as_deref(), Some("Leopard.txt"));
        send_key_at(&mut harness, KeyEvent::character("a"), 2300);
        assert_eq!(selected_label(&browser).as_deref(), Some("Llama.txt"));

        // 3. Space mid-query matches filenames with spaces ("my p" -> "My Pictures").
        send_key_at(&mut harness, KeyEvent::character("m"), 4000);
        assert_eq!(selected_label(&browser).as_deref(), Some("My Documents"));
        send_key_at(&mut harness, KeyEvent::character("y"), 4150);
        assert_eq!(selected_label(&browser).as_deref(), Some("My Documents"));
        send_key_at(
            &mut harness,
            KeyEvent::named(NamedKey::Space, PhysicalKey::Code(KeyCode::Space)),
            4300,
        );
        assert_eq!(selected_label(&browser).as_deref(), Some("My Documents"));
        send_key_at(&mut harness, KeyEvent::character("p"), 4450);
        assert_eq!(selected_label(&browser).as_deref(), Some("My Pictures"));

        // 4. Backspace corrects a mistyped character mid-query.
        send_key_at(&mut harness, KeyEvent::character("c"), 6000);
        send_key_at(&mut harness, KeyEvent::character("o"), 6150);
        send_key_at(&mut harness, KeyEvent::character("x"), 6300);
        assert_eq!(selected_label(&browser).as_deref(), Some("config.toml"));
        send_key_at(
            &mut harness,
            KeyEvent::named(NamedKey::Backspace, PhysicalKey::Code(KeyCode::Backspace)),
            6450,
        );
        send_key_at(&mut harness, KeyEvent::character("n"), 6600);
        send_key_at(&mut harness, KeyEvent::character("s"), 6750);
        assert_eq!(selected_label(&browser).as_deref(), Some("const.rs"));

        // 5. Off-screen match scrolls into view.
        send_key_at(&mut harness, KeyEvent::character("z"), 8000);
        assert_eq!(selected_label(&browser).as_deref(), Some("zeta.txt"));
        assert!(
            browser.focus().list.scroll_offset().y.0 > 0.0,
            "matching an off-screen row must scroll the list viewport"
        );

        // 6. Escape resets active type-ahead immediately (no wait for timeout).
        send_key_at(&mut harness, KeyEvent::character("c"), 10_000);
        assert_eq!(selected_label(&browser).as_deref(), Some("Cargo.toml"));
        send_key_at(
            &mut harness,
            KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
            10_100,
        );
        send_key_at(&mut harness, KeyEvent::character("n"), 10_200);
        assert_eq!(selected_label(&browser).as_deref(), Some("notes.txt"));

        // 7. Open menu blocks type-ahead.
        MenuHost(&browser).show_app_menu();
        zgui::reactive::flush();
        harness.settle(6);
        send_key_at(&mut harness, KeyEvent::character("c"), 12_000);
        assert_eq!(selected_label(&browser).as_deref(), Some("notes.txt"));
        send_key_at(
            &mut harness,
            KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
            12_100,
        );

        // 8. Grid mode also supports type-ahead.
        Navigator(&browser).toggle_view();
        zgui::reactive::flush();
        harness.settle(8);
        browser.focus().content.focus();
        zgui::reactive::flush();
        harness.settle(4);
        send_key_at(&mut harness, KeyEvent::character("l"), 14_000);
        send_key_at(&mut harness, KeyEvent::character("i"), 14_150);
        assert_eq!(selected_label(&browser).as_deref(), Some("Lion.txt"));

        // 9. Enabling `auto_focus_search` switches typing to focus the filter field in order.
        browser.edit_preferences(|prefs| prefs.files.auto_focus_search = true);
        zgui::reactive::flush();
        harness.settle(6);
        browser.focus().content.focus();
        zgui::reactive::flush();
        harness.settle(4);
        send_key_at(&mut harness, KeyEvent::character("n"), 16_000);
        send_key_at(&mut harness, KeyEvent::character("o"), 16_150);
        assert_eq!(browser.inputs().filter.get_untracked(), "no");
        assert_eq!(browser.read_untracked(|state| state.tab().rows.len()), 1);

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
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences service");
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
        .expect("typeahead and auto-focus search harness");
}

#[cfg(unix)]
#[test]
fn desktop_entry_launch_prompts_when_untrusted_and_navigates_trusted_link() {
    use std::os::unix::fs::PermissionsExt;

    use crate::pages::workspace::operations::Dispatch;

    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    let docs_dir = home.join("docs");
    std::fs::create_dir_all(&docs_dir).expect("create docs dir");

    let marker = temp.path().join("ran.txt");
    let script = temp.path().join("run.sh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\necho ok > \"{}\"\n", marker.display()),
    )
    .expect("write helper script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("chmod script");

    // Untrusted desktop file (0644) claiming a spoofed Name=.
    let untrusted = home.join("untrusted.desktop");
    std::fs::write(
        &untrusted,
        format!(
            "[Desktop Entry]\nType=Application\nName=Spoofed Name\nExec=\"{}\"\n",
            script.display()
        ),
    )
    .expect("write untrusted desktop entry");
    std::fs::set_permissions(&untrusted, std::fs::Permissions::from_mode(0o644))
        .expect("chmod untrusted");

    // Trusted Link desktop file (0755) pointing to `docs/`.
    let link_entry = home.join("shortcut.desktop");
    let docs_uri = url::Url::from_directory_path(&docs_dir).expect("docs file URI");
    std::fs::write(
        &link_entry,
        format!("[Desktop Entry]\nType=Link\nName=Docs Shortcut\nURL={docs_uri}\n"),
    )
    .expect("write trusted link desktop entry");
    std::fs::set_permissions(&link_entry, std::fs::Permissions::from_mode(0o755))
        .expect("chmod link");

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let start = home;
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let slot_for_driver = Rc::clone(&browser_slot);
    let untrusted_check = untrusted.clone();
    let marker_check = marker.clone();
    let docs_check = docs_dir.clone();

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1280.0),
            DevicePx(800.0),
        )));
        harness.settle(16);
        let browser = slot_for_driver
            .borrow()
            .as_ref()
            .expect("browser mounted")
            .clone();

        // Wait for directory load and background desktop entry enrichment.
        wait_until(
            &mut harness,
            Duration::from_secs(5),
            "desktop entry enrichment",
            || {
                browser.read_untracked(|state| {
                    state.tab().rows.iter().any(|row| {
                        matches!(row, Row::File(e) if e.path == link_entry && e.label() == "Docs Shortcut")
                    })
                })
            },
        );
        harness.settle(6);

        // Untrusted desktop file keeps its real disk filename instead of the spoofed Name=.
        let (untrusted_idx, untrusted_label) = browser.read_untracked(|state| {
            let (idx, row) = state
                .tab()
                .rows
                .iter()
                .enumerate()
                .find(|(_, row)| row.path() == Some(untrusted_check.as_path()))
                .expect("untrusted row");
            (idx, row.label())
        });
        assert_eq!(untrusted_label, "untrusted.desktop");

        // Opening an untrusted desktop file opens a confirmation prompt without executing.
        Dispatch(&browser).open_row(untrusted_idx, false);
        wait_until(
            &mut harness,
            Duration::from_secs(3),
            "untrusted .desktop confirmation dialog",
            || {
                matches!(
                    browser.prompts().active().get_untracked(),
                    Prompt::Confirm { .. }
                )
            },
        );
        harness.settle(6);
        assert!(
            !marker_check.exists(),
            "script must not execute before confirmation"
        );
        let confirm_items = match browser.prompts().active().get_untracked() {
            Prompt::Confirm { options, .. } => options.items,
            _ => panic!("expected active confirmation prompt"),
        };
        assert!(
            confirm_items
                .iter()
                .any(|line| line.contains(&script.display().to_string())),
            "confirmation dialog must display the actual Exec= command, got {confirm_items:?}"
        );

        // Confirming with Alt+A marks the entry executable (+x) and runs it.
        send_key_chord(&mut harness, KeyEvent::character("a"), Modifiers::ALT);
        wait_until(
            &mut harness,
            Duration::from_secs(5),
            "confirmed desktop entry execution",
            || marker_check.exists(),
        );
        let mode = std::fs::metadata(&untrusted_check)
            .expect("metadata after confirm")
            .permissions()
            .mode();
        assert_ne!(
            mode & 0o100,
            0,
            "confirming untrusted desktop file must add user +x bit"
        );

        // Opening the trusted Type=Link desktop file navigates directly into `docs/`.
        let link_idx = browser.read_untracked(|state| {
            state
                .tab()
                .rows
                .iter()
                .position(|row| row.path() == Some(link_entry.as_path()))
                .expect("trusted link row")
        });
        Dispatch(&browser).open_row(link_idx, false);
        wait_until(
            &mut harness,
            Duration::from_secs(3),
            "trusted Type=Link navigation into target directory",
            || {
                let current = browser.read_untracked(|state| {
                    state
                        .tab()
                        .navigation
                        .path()
                        .map(std::path::Path::to_path_buf)
                });
                current.as_deref() == Some(docs_check.as_path())
            },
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
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences service");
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
        .expect("desktop entry GUI test harness");
}

#[test]
fn opening_locked_volume_shows_unlock_prompt_validates_empty_and_cancels_on_escape() {
    use crate::pages::workspace::operations::DeviceOps;

    let temp = tempfile::tempdir().expect("tempdir");
    let locked_id = volumes::VolumeId {
        stable: Some("luks-test-uuid".into()),
        attachment: "sdb1".into(),
    };
    let locked_volume = volumes::Volume {
        id: locked_id.clone(),
        object: "/org/freedesktop/UDisks2/block_devices/sdb1".into(),
        drive: Some("/org/freedesktop/UDisks2/drives/usb0".into()),
        backing_encrypted: None,
        crypto_uuid: None,
        name: "Encrypted Backup".into(),
        size: 64_000_000_000,
        label: String::new(),
        filesystem: "crypto_LUKS".into(),
        read_only: false,
        locked: true,
        mountable: false,
        system_mount: false,
        mount_points: Vec::new(),
        visible: true,
        hint_icon_name: Some("drive-removable-media-usb".into()),
        hint_symbolic_icon_name: None,
    };
    let snapshot = volumes::Snapshot {
        drives: vec![volumes::Drive {
            id: "/org/freedesktop/UDisks2/drives/usb0".into(),
            name: "SanDisk Vault".into(),
            kind: volumes::DeviceKind::Usb,
            can_power_off: true,
            can_eject: false,
            sibling_id: None,
        }],
        volumes: vec![locked_volume],
    };

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let start = temp.path().to_path_buf();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let slot_for_driver = Rc::clone(&browser_slot);
    let open_id = locked_id;

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1280.0),
            DevicePx(800.0),
        )));
        harness.settle(16);
        let browser = slot_for_driver
            .borrow()
            .as_ref()
            .expect("browser mounted")
            .clone();

        // Opening the locked volume opens `Prompt::UnlockVolume`.
        DeviceOps(&browser).open_volume(&open_id, false);
        zgui::reactive::flush();
        harness.settle(8);
        assert!(
            matches!(
                browser.prompts().active().get_untracked(),
                Prompt::UnlockVolume(_)
            ),
            "opening locked volume must present the unlock passphrase dialog"
        );

        // Pressing Enter with an empty passphrase keeps the dialog open with validation error.
        send_key_chord(
            &mut harness,
            KeyEvent::named(NamedKey::Enter, PhysicalKey::Code(KeyCode::Enter)),
            Modifiers::NONE,
        );
        zgui::reactive::flush();
        harness.settle(6);
        assert!(
            matches!(
                browser.prompts().active().get_untracked(),
                Prompt::UnlockVolume(_)
            ),
            "empty passphrase must not dismiss the unlock dialog"
        );

        // Pressing Escape cancels the unlock prompt cleanly.
        send_key_chord(
            &mut harness,
            KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
            Modifiers::NONE,
        );
        zgui::reactive::flush();
        harness.settle(6);
        assert!(
            matches!(browser.prompts().active().get_untracked(), Prompt::Closed),
            "Escape must close the unlock dialog"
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
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences service");
            let browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: start.clone(),
                    home: start.clone(),
                    picker: None,
                },
                volumes::Service::with_snapshot(scope, snapshot.clone()),
                Rc::new(|_| {}),
            );
            *slot_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .expect("locked volume unlock dialog GUI test harness");
}

#[test]
fn directory_row_paints_themed_artwork_and_falls_back_for_a_missing_icon() {
    use crate::{
        entities::file::directory::{Entry, EntryDetails, EntryKind},
        pages::workspace::panes::Inspection,
    };
    use gds::appearance::icon_theme::IconThemeIndex;
    use std::{cell::Cell, sync::Arc};
    use zgui::{
        atlas::{TextureId, TextureKind},
        prelude::Signal,
        render::Renderer,
    };

    let temp = tempfile::tempdir().expect("theme and directory fixture");
    let theme = temp.path().join("fixture");
    std::fs::create_dir_all(theme.join("24x24")).expect("icon directory");
    std::fs::write(
        theme.join("index.theme"),
        "[Icon Theme]\nName=Fixture\nDirectories=24x24\n[24x24]\nSize=24\nType=Fixed\n",
    )
    .expect("theme index");
    image::RgbaImage::from_pixel(24, 24, image::Rgba([0, 255, 0, 255]))
        .save(theme.join("24x24/folder.png"))
        .expect("theme icon");
    let roots = [temp.path().to_owned()];
    let available = Arc::new(IconThemeIndex::load_from_roots("fixture", &roots, &[]));
    let missing = Arc::new(IconThemeIndex::load_from_roots("missing", &roots, &[]));

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    enum Artwork {
        #[default]
        Empty,
        Theme,
        Fallback,
    }
    let paint = Rc::new(Cell::new(Artwork::Empty));
    let capture = Rc::clone(&paint);
    let observe = move |scene: &zgui::scene::Scene, atlas: &zgui::atlas::MemorySink| {
        let themed = scene.primitives.color_sprites.iter().any(|sprite| {
            let tile = sprite.tile;
            let [x, y, w, h] = tile.bounds;
            let texture = TextureId::new(TextureKind::Image, tile.texture & 0xffff);
            tile.texture >> 16 == TextureKind::Image.index() as u32
                && atlas.texel(texture, x + w / 2, y + h / 2) == Some(&[0, 255, 0, 255])
        });
        // This surface contains only the row artwork, so a monochrome icon belongs to that row.
        let fallback =
            !scene.primitives.mono_sprites.is_empty() || !scene.primitives.vectors.is_empty();
        capture.set(if themed {
            Artwork::Theme
        } else if fallback {
            Artwork::Fallback
        } else {
            Artwork::Empty
        });
    };
    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        let mut await_paint = |expected| {
            let deadline = Instant::now() + Duration::from_secs(4);
            while paint.get() != expected {
                assert!(
                    Instant::now() < deadline,
                    "expected {expected:?} row artwork, got {:?}",
                    paint.get()
                );
                harness.advance(Duration::from_millis(16));
                harness.pump();
            }
        };
        await_paint(Artwork::Theme);
        Gds::current()
            .ui()
            .icon_theme()
            .install_index(Arc::clone(&missing));
        await_paint(Artwork::Fallback);
        harness.shut_down();
        Ok(())
    };

    let supervisor = Supervisor::new(false).expect("icon decoding runtime");
    let scope = supervisor.scope();
    let start = temp.path().to_owned();
    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_size(80.0, 80.0)
        .with_renderer(Box::new(move |_, target| {
            let mut renderer = super::NoopRenderer {
                observe: Some(Box::new(observe.clone())),
                ..Default::default()
            };
            renderer.configure(target);
            Ok(Box::new(renderer))
        }))
        .run_on(driver, move || {
            let app = crate::entities::file::directory::MimeCatalog::install_fixture(Gds::install(
                scope.clone(),
            ));
            app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::English).expect("English catalog"));
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences");
            let browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: start.clone(),
                    home: start.clone(),
                    picker: None,
                },
                volumes::Service::with_snapshot(scope.clone(), volumes::Snapshot::default()),
                Rc::new(|_| {}),
            );
            app.ui().icon_theme().install_index(Arc::clone(&available));
            let row = Row::File(Entry::new(
                start.join("Projects"),
                "Projects".into(),
                EntryKind::Directory,
                None,
                None,
                EntryDetails::default(),
            ));
            Inspection(&browser).row_artwork_with_selection(&row, 24.0, Signal::stored_local(0.0))
        })
        .expect("headless file-row artwork");
}

#[test]
fn queued_confirm_survives_exiting_name_prompt_retained_render() {
    use std::cell::Cell;

    use crate::pages::workspace::state::model::ConfirmOptions;

    let temp = tempfile::tempdir().expect("tempdir");
    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let start = temp.path().to_path_buf();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let slot_for_driver = Rc::clone(&browser_slot);
    let accepted = Rc::new(Cell::new(false));
    let accepted_cb = Rc::clone(&accepted);
    let accepted_check = Rc::clone(&accepted);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1280.0),
            DevicePx(800.0),
        )));
        harness.settle(16);
        let browser = slot_for_driver
            .borrow()
            .as_ref()
            .expect("browser mounted")
            .clone();

        // Open `Prompt::Name` and queue `Prompt::Confirm` behind it.
        browser.prompt_name("Rename item".to_owned(), "before.txt".to_owned(), |_| {});
        browser.confirm_with_options(
            "Confirm action".to_owned(),
            "Proceed with queued confirmation?".to_owned(),
            "Proceed".to_owned(),
            ConfirmOptions::default(),
            move || accepted_cb.set(true),
        );
        zgui::reactive::flush();
        harness.settle(6);
        assert!(matches!(
            browser.prompts().active().get_untracked(),
            Prompt::Name { .. }
        ));
        assert_eq!(browser.queued_prompt_count(), 1);

        // Cancel `Prompt::Name`: `Confirm` becomes active and increments `prompt_generation`
        // while `Name`'s outgoing `ModalDialog` renders its `retained_name` exit snapshot.
        // That retained render must NOT overwrite `PromptDecisionSlot` for `Confirm`.
        browser.cancel_prompt();
        zgui::reactive::flush();
        harness.settle(4);
        assert!(matches!(
            browser.prompts().active().get_untracked(),
            Prompt::Confirm { .. }
        ));
        assert_eq!(browser.queued_prompt_count(), 0);

        send_key_chord(&mut harness, KeyEvent::character("a"), Modifiers::ALT);
        zgui::reactive::flush();
        harness.settle(4);
        assert!(
            accepted_check.get(),
            "Alt+A must confirm the queued Confirm dialog instead of being clobbered by the exiting Name modal"
        );
        assert!(matches!(
            browser.prompts().active().get_untracked(),
            Prompt::Closed
        ));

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
            // Keep motion enabled so the outgoing `Name` modal stays mounted during its exit
            // animation while the queued `Confirm` dialog mounts and increments `prompt_generation`.
            app.appearance().motion().set_enabled(true);
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::English).expect("English catalog"));
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences service");
            let browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: start.clone(),
                    home: start.clone(),
                    picker: None,
                },
                volumes::Service::with_snapshot(scope, volumes::Snapshot::default()),
                Rc::new(|_| {}),
            );
            *slot_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .expect("queued prompt transition GUI test harness");
}

fn collect_menu_a11y_rects(
    surface: &zgui_platform_headless::OffscreenSurface,
) -> (
    Vec<(f64, f64, f64, f64)>,
    HashMap<String, (f64, f64, f64, f64)>,
) {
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
    let Some(root_id) = root else {
        return (Vec::new(), HashMap::new());
    };
    let mut stack = vec![(root_id, 0.0_f64, 0.0_f64)];
    let mut seen = HashSet::new();
    let mut menus = Vec::new();
    let mut items = HashMap::new();
    while let Some((id, acc_x, acc_y)) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(node) = nodes.get(&id) else {
            continue;
        };
        let (tx, ty) = node.transform().map_or((0.0, 0.0), |aff| {
            let coeffs = aff.as_coeffs();
            (coeffs[4], coeffs[5])
        });
        let next_x = acc_x + tx;
        let next_y = acc_y + ty;
        if let Some(rect) = node.bounds() {
            let window_rect = (
                next_x + rect.x0,
                next_y + rect.y0,
                next_x + rect.x1,
                next_y + rect.y1,
            );
            if node.role() == Role::Menu {
                menus.push(window_rect);
            } else if node.role() == Role::MenuItem
                && let Some(label) = node.label()
            {
                items.insert(label.to_owned(), window_rect);
            }
        }
        for &child in node.children().iter().rev() {
            stack.push((child, next_x, next_y));
        }
    }
    (menus, items)
}

fn assert_context_menu_exiting_near(
    harness: &mut Harness<Box<dyn AppHandler>>,
    surface: &zgui_platform_headless::OffscreenSurface,
    browser: &Browser,
    step_ms: u64,
    expected: (f64, f64, f64, f64),
) {
    harness.advance(Duration::from_millis(step_ms));
    harness.pump();
    assert!(
        matches!(
            browser.services().menus.surface.get_untracked(),
            Surface::Closed
        ),
        "copying path must keep menu surface Closed rather than opening Application menu"
    );
    let (menus, _) = collect_menu_a11y_rects(surface);
    assert_eq!(
        menus.len(),
        1,
        "closing context menu should still be playing its exit animation"
    );
    let actual = menus[0];
    assert!(
        (actual.0 - expected.0).abs() <= 20.0 && (actual.1 - expected.1).abs() <= 20.0,
        "closing context menu must stay near right-click origin ({:.1}, {:.1}) instead of jumping to top-left ({:.1}, {:.1})",
        expected.0,
        expected.1,
        actual.0,
        actual.1
    );
}

#[test]
fn context_menu_copy_path_retains_position_during_exit_animation() {
    use zgui::view::current_host;

    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).expect("create home");
    std::fs::write(home.join("alpha.txt"), b"hello\n").expect("write alpha.txt");
    clear_view_probes();

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let focus_slot: Rc<
        RefCell<
            Option<
                zgui::reactive::Signal<Option<zgui::view::NodeId>, zgui::reactive::LocalStorage>,
            >,
        >,
    > = Rc::new(RefCell::new(None));
    let focus_for_view = Rc::clone(&focus_slot);
    let start = home;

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
        let host_focus = focus_slot.borrow().expect("host focus signal");
        super::wait_for_ui(&mut harness, "alpha.txt row", |_| {
            browser.read_untracked(|state| !state.tab().rows.is_empty())
        });
        harness.settle(8);

        let row_cell = super::row_cell_node(0, crate::entities::file::columns::Column::Name)
            .expect("recorded row 0 Name cell");
        let row_bounds = row_cell.window_bounds().expect("measured row 0 bounds");
        let scale = row_cell.scale().max(1.0);
        let row_pos = Point::new(
            CssPx((row_bounds.origin.x.0 + row_bounds.size.width.0 * 0.5) / scale),
            CssPx((row_bounds.origin.y.0 + row_bounds.size.height.0 * 0.5) / scale),
        );

        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(row_pos).with_button(PointerButton::Secondary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(100)),
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(row_pos).with_button(PointerButton::Secondary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(140)),
        });
        harness.advance(Duration::from_millis(240));
        harness.settle(16);

        let (open_menus, open_items) = collect_menu_a11y_rects(&offscreen);
        assert_eq!(
            open_menus.len(),
            1,
            "right-clicking file row must open context menu"
        );
        let open_rect = open_menus[0];
        let copy_path_rect = *open_items
            .get("Copy path")
            .expect("Copy path item in file context menu");
        let copy_pos = Point::new(
            CssPx(((copy_path_rect.0 + copy_path_rect.2) * 0.5) as f32),
            CssPx(((copy_path_rect.1 + copy_path_rect.3) * 0.5) as f32),
        );

        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(copy_pos),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(380)),
        });
        harness.advance(Duration::from_millis(16));
        harness.pump();

        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(copy_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(400)),
        });
        harness.pump();

        assert_context_menu_exiting_near(&mut harness, &offscreen, &browser, 16, open_rect);
        assert_context_menu_exiting_near(&mut harness, &offscreen, &browser, 32, open_rect);
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(copy_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(464)),
        });
        assert_context_menu_exiting_near(&mut harness, &offscreen, &browser, 48, open_rect);

        harness.advance(Duration::from_millis(220));
        harness.settle(16);
        let (closed_menus, _) = collect_menu_a11y_rects(&offscreen);
        assert!(
            closed_menus.is_empty(),
            "context menu must unmount after exit animation finishes"
        );
        assert!(matches!(
            browser.services().menus.surface.get_untracked(),
            Surface::Closed
        ));
        assert_eq!(
            host_focus.get_untracked(),
            browser.focus().content.get_untracked(),
            "focus must return to file content rather than the application menu button"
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
            app.appearance().motion().set_enabled(true);
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::English).expect("English catalog"));
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences service");
            *focus_for_view.borrow_mut() = current_host().map(|host| host.focused());
            let browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: start.clone(),
                    home: start.clone(),
                    picker: None,
                },
                volumes::Service::with_snapshot(scope, volumes::Snapshot::default()),
                Rc::new(|_| {}),
            );
            *slot_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .expect("context menu copy path exit animation test harness");
}

#[test]
fn recursive_search_projects_compact_tree_supports_folding_safe_select_all_and_scope_switching() {
    use crate::entities::file::ViewMode;
    use crate::pages::workspace::navigation::Navigator;
    use crate::pages::workspace::state::model::SearchStatus;

    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("workspace");
    let nested = root.join("src/deep");
    let other = root.join("target/debug");
    std::fs::create_dir_all(&nested).expect("create nested");
    std::fs::create_dir_all(&other).expect("create other");
    std::fs::write(root.join("top.txt"), b"top").expect("write top");
    std::fs::write(nested.join("needle_report.txt"), b"deep").expect("write nested needle");
    std::fs::write(other.join("needle_build.txt"), b"other").expect("write other needle");

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let start = root.clone();
    let nested_file = nested.join("needle_report.txt");
    let other_file = other.join("needle_build.txt");
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let slot_for_driver = Rc::clone(&browser_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1280.0),
            DevicePx(800.0),
        )));
        harness.settle(16);
        let browser = slot_for_driver
            .borrow()
            .as_ref()
            .expect("browser mounted")
            .clone();

        wait_until(
            &mut harness,
            Duration::from_secs(5),
            "initial folder load",
            || {
                browser.read_untracked(|state| {
                    state.tab().rows.iter().any(|row| row.label() == "top.txt")
                })
            },
        );
        let initial_rows = browser.read_untracked(|state| state.tab().rows.len());

        // Set Grid view on the folder before searching to verify recursive search forces tree
        // presentation without mutating the saved folder view mode.
        Navigator(&browser).toggle_view();
        harness.settle(4);
        assert_eq!(
            browser.read_untracked(|state| state.tab().mode),
            ViewMode::Grid
        );

        // Ctrl+Shift+F enables recursive search mode; empty query stays idle with 0 rows.
        send_key_chord(
            &mut harness,
            KeyEvent::character("F"),
            Modifiers::CONTROL | Modifiers::SHIFT,
        );
        harness.settle(8);
        assert!(browser.inputs().recursive_search.get_untracked());
        assert_eq!(browser.read_untracked(|state| state.tab().rows.len()), 0);
        // Toggling view mode during recursive search is a no-op so saved Grid mode is untouched.
        Navigator(&browser).toggle_view();
        assert_eq!(
            browser.read_untracked(|state| state.tab().mode),
            ViewMode::Grid
        );

        // Typing a query streams nested hits and projects them into a compact folder tree:
        // [src/deep (container), needle_report.txt, target/debug (container), needle_build.txt]
        Navigator(&browser).filter("needle".to_owned());
        wait_until(
            &mut harness,
            Duration::from_secs(5),
            "recursive search compact tree projection",
            || {
                browser.read_untracked(|state| {
                    state.tab().search.as_ref().is_some_and(|session| {
                        session.status == SearchStatus::Done
                            && session.matched_count == 2
                            && state.tab().rows.len() == 4
                    })
                })
            },
        );
        browser.read_untracked(|state| {
            let tab = state.tab();
            let session = tab.search.as_ref().expect("active search");
            assert_eq!(session.matched_count, 2);
            assert_eq!(session.tree_rows.len(), 4);
            assert_eq!(session.tree_rows[0].container_label(), Some("src/deep"));
            assert_eq!(session.tree_rows[0].depth, 0);
            assert_eq!(session.tree_rows[0].descendant_hits(), 1);
            assert_eq!(tab.rows[1].label(), "needle_report.txt");
            assert_eq!(session.tree_rows[1].depth, 1);
            assert_eq!(session.tree_rows[1].parent_index, Some(0));
            assert_eq!(session.tree_rows[2].container_label(), Some("target/debug"));
            assert_eq!(tab.rows[3].label(), "needle_build.txt");
            assert_eq!(session.relative_parent(&nested_file), Some("src/deep"));
        });

        // Pressing Enter from the search entry selects the first matched item rather than
        // a pure ancestor container shell.
        send_key_chord(
            &mut harness,
            KeyEvent::named(
                zgui::vocab::NamedKey::Enter,
                zgui::vocab::PhysicalKey::Code(zgui::vocab::KeyCode::Enter),
            ),
            Modifiers::NONE,
        );
        harness.settle(4);
        assert_eq!(
            browser.read_untracked(|state| {
                state
                    .tab()
                    .selected()
                    .into_iter()
                    .filter_map(|row| row.path().map(ToOwned::to_owned))
                    .collect::<Vec<_>>()
            }),
            vec![nested_file.clone()]
        );

        // Ctrl+A in recursive search selects only matched items and skips pure container shells.
        browser.focus_content();
        harness.settle(4);
        send_key_chord(&mut harness, KeyEvent::character("a"), Modifiers::CONTROL);
        harness.settle(4);
        let selected_paths = browser.read_untracked(|state| {
            state
                .tab()
                .selected()
                .into_iter()
                .filter_map(|row| row.path().map(ToOwned::to_owned))
                .collect::<Vec<_>>()
        });
        assert_eq!(selected_paths, vec![nested_file.clone(), other_file]);

        // Keyboard tree navigation: ArrowLeft from child jumps to parent container;
        // ArrowLeft on expanded container collapses it; ArrowRight expands it again.
        crate::pages::workspace::shell::keyboard::Keyboard(&browser).select_row(1, Modifiers::NONE);
        browser.focus_content();
        harness.settle(4);
        send_key_chord(
            &mut harness,
            KeyEvent::named(
                zgui::vocab::NamedKey::ArrowLeft,
                zgui::vocab::PhysicalKey::Code(zgui::vocab::KeyCode::ArrowLeft),
            ),
            Modifiers::NONE,
        );
        harness.settle(4);
        assert_eq!(
            browser.read_untracked(|state| state.tab().selected()[0].path().map(ToOwned::to_owned)),
            Some(nested.clone())
        );
        send_key_chord(
            &mut harness,
            KeyEvent::named(
                zgui::vocab::NamedKey::ArrowLeft,
                zgui::vocab::PhysicalKey::Code(zgui::vocab::KeyCode::ArrowLeft),
            ),
            Modifiers::NONE,
        );
        harness.settle(4);
        browser.read_untracked(|state| {
            let tab = state.tab();
            let session = tab.search.as_ref().expect("active search");
            assert_eq!(tab.rows.len(), 3);
            assert!(session.tree_rows[0].collapsed);
            assert_eq!(session.matched_count, 2);
        });
        send_key_chord(
            &mut harness,
            KeyEvent::named(
                zgui::vocab::NamedKey::ArrowRight,
                zgui::vocab::PhysicalKey::Code(zgui::vocab::KeyCode::ArrowRight),
            ),
            Modifiers::NONE,
        );
        harness.settle(4);
        assert_eq!(browser.read_untracked(|state| state.tab().rows.len()), 4);

        // Collapse-all and expand-all operate across every foldable branch.
        Navigator(&browser).collapse_all_search_tree();
        harness.settle(4);
        assert_eq!(browser.read_untracked(|state| state.tab().rows.len()), 2);
        Navigator(&browser).expand_all_search_tree();
        harness.settle(4);
        assert_eq!(browser.read_untracked(|state| state.tab().rows.len()), 4);

        // Switching scope back via Ctrl+F preserves the filter query, restores current-folder scope
        // (and Grid view), AND retains the cached subfolder match count for the same query.
        send_key_chord(&mut harness, KeyEvent::character("f"), Modifiers::CONTROL);
        harness.settle(6);
        assert!(!browser.inputs().recursive_search.get_untracked());
        assert_eq!(browser.inputs().filter.get_untracked(), "needle");
        browser.read_untracked(|state| {
            let tab = state.tab();
            assert!(!tab.is_recursive_search_active());
            assert_eq!(
                tab.search
                    .as_ref()
                    .and_then(|session| session.count_for(&root, "needle")),
                Some(2),
                "cached subfolder hit count must remain available while viewing current-folder scope"
            );
            assert_eq!(tab.mode, ViewMode::Grid);
        });

        // Re-activating recursive search for the same query immediately restores the cached tree.
        send_key_chord(
            &mut harness,
            KeyEvent::character("F"),
            Modifiers::CONTROL | Modifiers::SHIFT,
        );
        harness.settle(6);
        assert!(browser.inputs().recursive_search.get_untracked());
        assert_eq!(browser.read_untracked(|state| state.tab().rows.len()), 4);

        // A single Escape exits recursive search, clears query, blurs filter, and restores rows.
        send_key_chord(
            &mut harness,
            KeyEvent::named(
                zgui::vocab::NamedKey::Escape,
                zgui::vocab::PhysicalKey::Code(zgui::vocab::KeyCode::Escape),
            ),
            Modifiers::NONE,
        );
        harness.settle(8);
        assert!(!browser.inputs().recursive_search.get_untracked());
        assert!(!browser.inputs().filter_focused.get_untracked());
        assert!(browser.inputs().filter.get_untracked().is_empty());
        assert!(browser.read_untracked(|state| state.tab().search.is_none()));
        assert_eq!(
            browser.read_untracked(|state| state.tab().rows.len()),
            initial_rows
        );

        // In current-folder filter mode too, a single Escape clears the filter and exits cleanly.
        send_key_chord(&mut harness, KeyEvent::character("f"), Modifiers::CONTROL);
        harness.settle(4);
        Navigator(&browser).filter("top".to_owned());
        harness.settle(4);
        assert_eq!(browser.read_untracked(|state| state.tab().rows.len()), 1);
        send_key_chord(
            &mut harness,
            KeyEvent::named(
                zgui::vocab::NamedKey::Escape,
                zgui::vocab::PhysicalKey::Code(zgui::vocab::KeyCode::Escape),
            ),
            Modifiers::NONE,
        );
        harness.settle(6);
        assert!(browser.inputs().filter.get_untracked().is_empty());
        assert!(!browser.inputs().filter_focused.get_untracked());
        assert_eq!(
            browser.read_untracked(|state| state.tab().rows.len()),
            initial_rows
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
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences service");
            let browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: start.clone(),
                    home: start.clone(),
                    picker: None,
                },
                volumes::Service::with_snapshot(scope, volumes::Snapshot::default()),
                Rc::new(|_| {}),
            );
            *slot_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .expect("recursive search GUI test harness");
}

#[test]
fn double_clicking_nested_grid_folder_updates_breadcrumbs_without_brush_slot_mismatch() {
    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    let pictures = home.join("Pictures");
    let sucai = pictures.join("素材");
    let nested = sucai.join("小雨");
    std::fs::create_dir_all(&nested).expect("create nested grid folders");
    for idx in 0..8 {
        std::fs::write(pictures.join(format!("pic-{idx:02}.png")), b"x").expect("write pic");
    }
    for idx in 0..16 {
        std::fs::write(sucai.join(format!("素材图-{idx:02}.png")), b"x").expect("write sucai");
    }
    clear_view_probes();

    fn find_a11y_label_center(
        surface: &zgui_platform_headless::OffscreenSurface,
        target: &str,
    ) -> Option<(f64, f64)> {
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
        while let Some((id, acc_x, acc_y)) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            let Some(node) = nodes.get(&id) else {
                continue;
            };
            let (tx, ty) = node.transform().map_or((0.0, 0.0), |aff| {
                let coeffs = aff.as_coeffs();
                (coeffs[4], coeffs[5])
            });
            let next_x = acc_x + tx;
            let next_y = acc_y + ty;
            if node.label() == Some(target)
                && let Some(rect) = node.bounds()
            {
                return Some((
                    next_x + (rect.x0 + rect.x1) * 0.5,
                    next_y + (rect.y0 + rect.y1) * 0.5,
                ));
            }
            for &child in node.children().iter().rev() {
                stack.push((child, next_x, next_y));
            }
        }
        None
    }

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let home_for_view = home.clone();
    let pictures_for_view = pictures.clone();
    let sucai_for_view = sucai.clone();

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
        harness.run_for(Duration::from_millis(200), Duration::from_millis(16));

        let browser = browser_slot.borrow().clone().expect("browser constructed");
        wait_until(
            &mut harness,
            Duration::from_secs(5),
            "home rows to load",
            || {
                browser.read_untracked(|state| {
                    !state.tab().navigation.is_loading() && !state.tab().rows.is_empty()
                })
            },
        );
        harness.run_for(Duration::from_millis(200), Duration::from_millis(16));

        // Open `Pictures` first so its active breadcrumb chip establishes the shared foreground
        // text brush slot, then double-click `素材` mid-selection transition so `Pictures` becomes
        // muted while the newly mounted `素材` chip joins that active cascade result in one batch.
        Navigator(&browser).open(Location::from(pictures.clone()));
        wait_until(
            &mut harness,
            Duration::from_secs(5),
            "pictures rows to load",
            || {
                browser.read_untracked(|state| {
                    !state.tab().navigation.is_loading()
                        && state.tab().navigation.location() == &Location::from(pictures.clone())
                        && !state.tab().rows.is_empty()
                })
            },
        );
        harness.run_for(Duration::from_millis(300), Duration::from_millis(16));

        let (cx, cy) = find_a11y_label_center(&offscreen, "素材").expect("素材 a11y center");
        let pos = Point::new(CssPx(cx as f32), CssPx(cy as f32));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(pos),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(500)),
        });
        harness.run_for(Duration::from_millis(48), Duration::from_millis(16));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(550)),
        });
        harness.advance(Duration::from_millis(16));
        harness.pump();
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(566)),
        });
        harness.run_for(Duration::from_millis(64), Duration::from_millis(16));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(630)),
        });
        harness.advance(Duration::from_millis(16));
        harness.pump();
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(646)),
        });
        harness.run_for(Duration::from_millis(300), Duration::from_millis(16));

        wait_until(
            &mut harness,
            Duration::from_secs(5),
            "素材 rows to load",
            || {
                browser.read_untracked(|state| {
                    !state.tab().navigation.is_loading()
                        && state.tab().navigation.location() == &Location::from(sucai.clone())
                        && state.tab().rows.len() == 17
                })
            },
        );
        harness.run_for(Duration::from_millis(300), Duration::from_millis(16));

        assert_eq!(
            browser.read_untracked(|state| state.tab().navigation.location().clone()),
            Location::from(sucai),
            "double-clicking nested grid folder must land in target directory cleanly"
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
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::Chinese).expect("Chinese catalog"));
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences service");
            let mut places = Places::default();
            places.set_view_mode(&home_for_view, crate::entities::file::ViewMode::Grid);
            places.set_view_mode(&pictures_for_view, crate::entities::file::ViewMode::Grid);
            places.set_view_mode(&sucai_for_view, crate::entities::file::ViewMode::Grid);
            let browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(places),
                    start: home_for_view.clone(),
                    home: home_for_view.clone(),
                    picker: None,
                },
                volumes::Service::with_snapshot(scope, volumes::Snapshot::default()),
                Rc::new(|_| {}),
            );
            *slot_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .expect("nested grid folder navigation harness");
}
