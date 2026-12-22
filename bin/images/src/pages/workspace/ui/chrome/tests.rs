use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use gds::{
    app::Gds,
    i18n::{Catalog, Language},
    service::{
        image::source::{MemoryOrigin, Origin},
        task_manager::Supervisor,
    },
    ui::file_inspection::Cache,
};
use zgui::{
    app::Fonts,
    atlas::{SinkError, TextureFormat, TextureId, TextureSink},
    geom::{CssPx, Device, DevicePx, Point, Rect, Size},
    platform::{AppHandler, PlatformError, Surface, SurfaceEvent},
    prelude::*,
    reactive::{Owner, flush},
    render::{
        ExternalTexture, FrameOutcome, FrameStats, MemoryReport, RenderCapabilities, RenderTarget,
        Renderer, TextureHandle,
    },
    runtime::AppError,
    view,
    vocab::{
        KeyCode, KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, PointerAction,
        PointerButton, PointerEvent, Role, Timestamp,
    },
};
use zgui_platform_headless::{Harness, OffscreenSurface};

use super::{DropTarget, WorkspaceViewProps, select_drop_target};
use crate::{
    entities::preferences,
    pages::workspace::{
        CaptureWorkflow,
        ui::{InlineEdit, Page, Workspace, commands::Command},
    },
    shared::{geometry::Size2, i18n},
};

struct NoopSink;

impl TextureSink for NoopSink {
    fn create_texture(
        &mut self,
        _: TextureId,
        _: Size<i32, Device>,
        _: TextureFormat,
    ) -> Result<(), SinkError> {
        Ok(())
    }

    fn write_texture(
        &mut self,
        _: TextureId,
        _: Rect<i32, Device>,
        _: TextureFormat,
        _: &[u8],
    ) -> Result<(), SinkError> {
        Ok(())
    }

    fn destroy_texture(&mut self, _: TextureId) {}
}

struct NoopRenderer {
    target: Option<RenderTarget>,
    sink: NoopSink,
}

impl Renderer for NoopRenderer {
    fn capabilities(&self) -> RenderCapabilities {
        RenderCapabilities::MINIMAL
    }

    fn configure(&mut self, target: RenderTarget) {
        self.target = Some(target);
    }

    fn target(&self) -> Option<RenderTarget> {
        self.target
    }

    fn draw(&mut self, _: &zgui::scene::Scene, _: &zgui::bits::DamageSet) -> FrameOutcome {
        FrameOutcome::Presented(FrameStats::default())
    }

    fn register_external(&mut self, _: ExternalTexture) -> TextureHandle {
        TextureHandle(1)
    }

    fn release_external(&mut self, _: TextureHandle) {}

    fn memory(&self) -> MemoryReport {
        MemoryReport::ZERO
    }

    fn texture_sink(&mut self) -> &mut dyn TextureSink {
        &mut self.sink
    }
}

fn noop_renderer(
    _: &Arc<dyn Surface>,
    target: RenderTarget,
) -> Result<Box<dyn Renderer>, AppError> {
    Ok(Box::new(NoopRenderer {
        target: Some(target),
        sink: NoopSink,
    }))
}

#[derive(Clone, Debug)]
struct LiveNode {
    role: Role,
    label: String,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

impl LiveNode {
    fn center_x(&self) -> f32 {
        ((self.x0 + self.x1) * 0.5) as f32
    }

    fn center_y(&self) -> f32 {
        ((self.y0 + self.y1) * 0.5) as f32
    }
}

fn compose_affine(outer: [f64; 6], inner: [f64; 6]) -> [f64; 6] {
    [
        outer[0] * inner[0] + outer[2] * inner[1],
        outer[1] * inner[0] + outer[3] * inner[1],
        outer[0] * inner[2] + outer[2] * inner[3],
        outer[1] * inner[2] + outer[3] * inner[3],
        outer[0] * inner[4] + outer[2] * inner[5] + outer[4],
        outer[1] * inner[4] + outer[3] * inner[5] + outer[5],
    ]
}

fn transform_rect(m: [f64; 6], r: (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
    let corners = [(r.0, r.1), (r.2, r.1), (r.2, r.3), (r.0, r.3)];
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for (x, y) in corners {
        let tx = m[0] * x + m[2] * y + m[4];
        let ty = m[1] * x + m[3] * y + m[5];
        min_x = min_x.min(tx);
        max_x = max_x.max(tx);
        min_y = min_y.min(ty);
        max_y = max_y.max(ty);
    }
    (min_x, min_y, max_x, max_y)
}

fn collect_live_nodes(surface: &OffscreenSurface) -> Vec<LiveNode> {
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
    let mut stack = vec![(root_id, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0])];
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    while let Some((id, world)) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(node) = nodes.get(&id) else {
            continue;
        };
        if node.is_hidden() {
            continue;
        }
        let next_world = match node.transform() {
            Some(t) => compose_affine(world, t.as_coeffs()),
            None => world,
        };
        if let Some(rect) = node.bounds() {
            let (x0, y0, x1, y1) = transform_rect(next_world, (rect.x0, rect.y0, rect.x1, rect.y1));
            out.push(LiveNode {
                role: node.role(),
                label: node.label().unwrap_or_default().to_owned(),
                x0,
                y0,
                x1,
                y1,
            });
        }
        for &child in node.children().iter().rev() {
            stack.push((child, next_world));
        }
    }
    out
}

fn pointer_click(harness: &mut Harness<Box<dyn AppHandler>>, x: f32, y: f32, ms: u64) {
    let pos = Point::new(CssPx(x), CssPx(y));
    harness.deliver_to_first(SurfaceEvent::Pointer {
        action: PointerAction::Moved,
        event: PointerEvent::mouse(pos),
        modifiers: Modifiers::NONE,
        timestamp: Timestamp::from_origin(Duration::from_millis(ms)),
    });
    harness.deliver_to_first(SurfaceEvent::Pointer {
        action: PointerAction::Pressed,
        event: PointerEvent::mouse(pos).with_button(PointerButton::Primary),
        modifiers: Modifiers::NONE,
        timestamp: Timestamp::from_origin(Duration::from_millis(ms)),
    });
    harness.settle(6);
    harness.deliver_to_first(SurfaceEvent::Pointer {
        action: PointerAction::Released,
        event: PointerEvent::mouse(pos).with_button(PointerButton::Primary),
        modifiers: Modifiers::NONE,
        timestamp: Timestamp::from_origin(Duration::from_millis(ms + 40)),
    });
    harness.settle(12);
}

fn pointer_drag(
    harness: &mut Harness<Box<dyn AppHandler>>,
    x: f32,
    y: f32,
    dx: f32,
    dy: f32,
    ms: u64,
) {
    let start = Point::new(CssPx(x), CssPx(y));
    let end = Point::new(CssPx(x + dx), CssPx(y + dy));
    harness.deliver_to_first(SurfaceEvent::Pointer {
        action: PointerAction::Moved,
        event: PointerEvent::mouse(start),
        modifiers: Modifiers::NONE,
        timestamp: Timestamp::from_origin(Duration::from_millis(ms)),
    });
    harness.deliver_to_first(SurfaceEvent::Pointer {
        action: PointerAction::Pressed,
        event: PointerEvent::mouse(start).with_button(PointerButton::Primary),
        modifiers: Modifiers::NONE,
        timestamp: Timestamp::from_origin(Duration::from_millis(ms)),
    });
    harness.settle(6);
    harness.deliver_to_first(SurfaceEvent::Pointer {
        action: PointerAction::Moved,
        event: PointerEvent::mouse(end),
        modifiers: Modifiers::NONE,
        timestamp: Timestamp::from_origin(Duration::from_millis(ms + 20)),
    });
    harness.settle(6);
    harness.deliver_to_first(SurfaceEvent::Pointer {
        action: PointerAction::Released,
        event: PointerEvent::mouse(end).with_button(PointerButton::Primary),
        modifiers: Modifiers::NONE,
        timestamp: Timestamp::from_origin(Duration::from_millis(ms + 40)),
    });
    harness.settle(12);
}

#[test]
fn dragging_across_images_top_bar_controls_suppresses_clicks_while_rename_input_stays_editable() {
    let temp = tempfile::tempdir().expect("tempdir");
    let img_path = temp.path().join("sample.png");
    let config_path = temp.path().join("settings.toml");
    image::RgbaImage::from_pixel(4, 4, image::Rgba([20, 120, 220, 255]))
        .save(&img_path)
        .expect("write fixture png");

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let tasks = supervisor.scope();
    let page_slot: Rc<RefCell<Option<Page>>> = Rc::new(RefCell::new(None));
    let page_view = Rc::clone(&page_slot);
    let page_driver = Rc::clone(&page_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        let surface = harness.platform().offscreens()[0].clone();
        surface.set_a11y_listener(true);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1200.0),
            DevicePx(760.0),
        )));
        harness.settle(16);

        let page = page_driver.borrow().expect("page constructed");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while page.read(|s| s.doc.is_none()) {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out loading fixture image"
            );
            harness.advance(Duration::from_millis(20));
            harness.pump();
            flush();
            harness.settle(4);
            std::thread::yield_now();
        }
        harness.settle(12);

        let nodes = collect_live_nodes(&surface);
        let filmstrip_label = Command::Filmstrip.label();
        let rename_label = Command::Rename.label();
        let filmstrip_btn = nodes
            .iter()
            .find(|n| n.role == Role::Button && n.y0 < 56.0 && n.label == filmstrip_label)
            .expect("filmstrip toolbar button")
            .clone();
        let rename_btn = nodes
            .iter()
            .find(|n| n.role == Role::Button && n.y0 < 56.0 && n.label == rename_label)
            .expect("rename toolbar button")
            .clone();
        let filename_x = (rename_btn.x0 - 80.0) as f32;
        let filename_y = rename_btn.center_y();

        // 1. Dragging on the filename pill must NOT open inline rename.
        pointer_drag(&mut harness, filename_x, filename_y, 18.0, 0.0, 100);
        assert!(
            matches!(page.window().inline_edit.get_untracked(), InlineEdit::None),
            "dragging filename pill must move window instead of starting rename"
        );

        // 2. Dragging on the Rename toolbar button must NOT open inline rename.
        pointer_drag(
            &mut harness,
            rename_btn.center_x(),
            rename_btn.center_y(),
            0.0,
            24.0,
            200,
        );
        assert!(
            matches!(page.window().inline_edit.get_untracked(), InlineEdit::None),
            "dragging from rename button must suppress button click"
        );

        // 3. Dragging on the Filmstrip toggle button must NOT toggle filmstrip state.
        let initial_filmstrip = page.window().prefs.snapshot().filmstrip_open;
        pointer_drag(
            &mut harness,
            filmstrip_btn.center_x(),
            filmstrip_btn.center_y(),
            0.0,
            24.0,
            300,
        );
        assert_eq!(
            page.window().prefs.snapshot().filmstrip_open,
            initial_filmstrip,
            "dragging from filmstrip button must not toggle filmstrip"
        );

        // 4. Clicking the filename pill still opens inline rename, and dragging inside the
        //    rename input preserves inline edit mode without triggering window drag.
        pointer_click(&mut harness, filename_x, filename_y, 500);
        assert!(
            matches!(
                page.window().inline_edit.get_untracked(),
                InlineEdit::Rename { .. }
            ),
            "clicking filename pill must still start inline rename"
        );
        pointer_drag(&mut harness, filename_x, filename_y, 32.0, 0.0, 700);
        assert!(
            matches!(
                page.window().inline_edit.get_untracked(),
                InlineEdit::Rename { .. }
            ),
            "dragging inside rename input must keep rename input open for text selection"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(1200.0, 760.0)
        .run_on(driver, move || {
            let app = Gds::install(tasks.clone());
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            let catalog = Catalog::new(Language::English, &[i18n::resource_for(Language::English)])
                .expect("English catalog");
            app.i18n().install_catalog(catalog);
            let startup = preferences::read_startup_from(config_path.clone());
            let prefs = preferences::Service::install(startup, &tasks);
            let scope = app.tasks().owner_scope("Images drag test");
            let cache = Cache::with_scope(scope.clone(), Default::default());
            let page = Page(StoredValue::new_local(Rc::new(Workspace::new(
                Owner::current().expect("window owner"),
                scope.clone(),
                cache,
                CaptureWorkflow {
                    output: None,
                    copy_on_save: false,
                    early_exit: false,
                },
                prefs,
                Size2::new(1200.0, 760.0),
                Vec::new(),
            ))));
            page.load(Origin::LocalFile {
                path: img_path.clone(),
                stamp: None,
            });
            *page_view.borrow_mut() = Some(page);
            view! { WorkspaceView(page = page) }
        })
        .expect("headless images top-bar drag test ran");
}

fn wait_until(
    harness: &mut Harness<Box<dyn AppHandler>>,
    mut predicate: impl FnMut() -> bool,
    message: &str,
) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !predicate() {
        assert!(std::time::Instant::now() < deadline, "{message}");
        harness.advance(Duration::from_millis(20));
        harness.pump();
        flush();
        std::thread::yield_now();
    }
    for _ in 0..4 {
        harness.pump();
        flush();
    }
}

#[test]
fn empty_workspace_collapses_sidebars_omits_footer_copy_and_opens_folder_as_gallery() {
    let temp = tempfile::tempdir().expect("tempdir");
    let gallery = temp.path().join("gallery");
    let empty_dir = temp.path().join("empty");
    std::fs::create_dir_all(&gallery).expect("create gallery");
    std::fs::create_dir_all(&empty_dir).expect("create empty dir");
    let photo2 = gallery.join("photo2.png");
    let photo10 = gallery.join("photo10.png");
    let config_path = temp.path().join("settings.toml");
    image::RgbaImage::from_pixel(4, 4, image::Rgba([20, 120, 220, 255]))
        .save(&photo2)
        .expect("write photo2");
    image::RgbaImage::from_pixel(6, 4, image::Rgba([220, 120, 20, 255]))
        .save(&photo10)
        .expect("write photo10");

    assert!(matches!(
        select_drop_target(vec![temp.path().join("notes.txt"), gallery.clone()]),
        Some(DropTarget::Directory(path)) if path == gallery
    ));
    assert!(matches!(
        select_drop_target(vec![temp.path().join("notes.txt"), photo2.clone()]),
        Some(DropTarget::File(path)) if path == photo2
    ));
    assert!(select_drop_target(vec![temp.path().join("notes.txt")]).is_none());

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let tasks = supervisor.scope();
    let page_slot: Rc<RefCell<Option<Page>>> = Rc::new(RefCell::new(None));
    let page_view = Rc::clone(&page_slot);
    let page_driver = Rc::clone(&page_slot);
    let gallery_for_driver = gallery.clone();
    let empty_for_driver = empty_dir.clone();

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        let surface = harness.platform().offscreens()[0].clone();
        surface.set_a11y_listener(true);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1200.0),
            DevicePx(760.0),
        )));
        harness.settle(16);

        let page = page_driver.borrow().expect("page constructed");
        let empty_nodes = collect_live_nodes(&surface);
        let filmstrip_label = Command::Filmstrip.label();
        let filmstrip_btn = empty_nodes
            .iter()
            .find(|n| n.role == Role::Button && n.y0 < 56.0 && n.label == filmstrip_label)
            .expect("filmstrip button");
        assert!(
            filmstrip_btn.x0 < 100.0,
            "left sidebar must auto-collapse to rail in empty state (filmstrip x0={})",
            filmstrip_btn.x0
        );
        assert!(
            !empty_nodes
                .iter()
                .any(|n| n.role == Role::Heading && n.label == "Properties"),
            "right inspector must auto-collapse in empty state"
        );
        assert!(
            empty_nodes
                .iter()
                .any(|n| n.role == Role::Button && n.label == Command::Open.label()),
            "empty state must show Open File button"
        );
        assert!(
            empty_nodes
                .iter()
                .any(|n| n.role == Role::Button && n.label == Command::OpenFolder.label()),
            "empty state must show Open Folder button"
        );
        assert!(
            empty_nodes
                .iter()
                .any(|n| n.role == Role::Button && n.label == Command::Paste.label()),
            "empty state must show Open from Clipboard button"
        );
        assert!(
            !empty_nodes
                .iter()
                .any(|n| n.y0 > 700.0 && n.label.contains("Open an image")),
            "empty footer must not repeat empty state subtitle"
        );
        assert!(page.window().prefs.snapshot().filmstrip_open);
        assert!(page.window().prefs.snapshot().inspector_open);

        // Opening Settings from empty state expands the left sidebar for settings navigation,
        // then returns to the collapsed rail when closed.
        page.action(Command::Settings);
        harness.settle(16);
        let settings_nodes = collect_live_nodes(&surface);
        let settings_filmstrip = settings_nodes
            .iter()
            .find(|n| n.role == Role::Button && n.y0 < 56.0 && n.label == filmstrip_label)
            .expect("settings filmstrip button");
        assert!(
            settings_filmstrip.x0 >= 220.0,
            "settings view must restore expanded sidebar width (x0={})",
            settings_filmstrip.x0
        );
        page.escape();
        harness.settle(16);

        // Opening an empty folder keeps the empty state and collapsed sidebars intact.
        page.open_directory(empty_for_driver.clone());
        wait_until(
            &mut harness,
            || !page.is_loading_untracked(),
            "empty folder scan completes",
        );
        assert!(page.read(|s| s.doc.is_none()));
        let after_empty_nodes = collect_live_nodes(&surface);
        assert!(
            after_empty_nodes
                .iter()
                .any(|n| n.label.contains("no supported images")),
            "opening an empty folder must notify the user"
        );
        gds::ui::notifications::close_all();
        harness.settle(16);

        // Opening a non-empty folder opens its first naturally sorted image and restores sidebars.
        page.open_directory(gallery_for_driver.clone());
        wait_until(
            &mut harness,
            || page.read(|s| s.doc.is_some()),
            "folder first image loads",
        );
        harness.settle(16);
        assert_eq!(page.path(), Some(gallery_for_driver.join("photo2.png")));
        assert_eq!(page.read(|s| s.catalog.entries.len()), 2);
        let loaded_nodes = collect_live_nodes(&surface);
        let loaded_filmstrip = loaded_nodes
            .iter()
            .find(|n| n.role == Role::Button && n.y0 < 56.0 && n.label == filmstrip_label)
            .expect("loaded filmstrip button");
        assert!(
            loaded_filmstrip.x0 >= 220.0,
            "left sidebar must restore saved expanded width after opening image (x0={})",
            loaded_filmstrip.x0
        );
        assert!(
            loaded_nodes
                .iter()
                .any(|n| n.role == Role::Heading && n.label == "Properties"),
            "right inspector must restore saved expanded state after opening image"
        );
        assert!(
            loaded_nodes
                .iter()
                .any(|n| n.role == Role::Button && n.label == Command::Prev.label())
                && loaded_nodes
                    .iter()
                    .any(|n| n.role == Role::Button && n.label == Command::Next.label()),
            "multi-image gallery must show Previous and Next navigation buttons"
        );

        let press_named =
            |harness: &mut Harness<Box<dyn AppHandler>>, key: NamedKey, code: KeyCode| {
                harness.deliver_to_first(SurfaceEvent::Key {
                    state: KeyState::Pressed,
                    event: KeyEvent::named(key, PhysicalKey::Code(code)),
                    modifiers: Modifiers::NONE,
                    timestamp: Timestamp::ORIGIN,
                });
                harness.deliver_to_first(SurfaceEvent::Key {
                    state: KeyState::Released,
                    event: KeyEvent::named(key, PhysicalKey::Code(code)),
                    modifiers: Modifiers::NONE,
                    timestamp: Timestamp::ORIGIN,
                });
            };
        press_named(&mut harness, NamedKey::ArrowDown, KeyCode::ArrowDown);
        wait_until(
            &mut harness,
            || page.path() == Some(gallery_for_driver.join("photo10.png")),
            "ArrowDown steps to next gallery image",
        );
        press_named(&mut harness, NamedKey::ArrowUp, KeyCode::ArrowUp);
        wait_until(
            &mut harness,
            || page.path() == Some(gallery_for_driver.join("photo2.png")),
            "ArrowUp steps back to previous gallery image",
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(1200.0, 760.0)
        .run_on(driver, move || {
            let app = Gds::install(tasks.clone());
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            let catalog = Catalog::new(Language::English, &[i18n::resource_for(Language::English)])
                .expect("English catalog");
            app.i18n().install_catalog(catalog);
            let startup = preferences::read_startup_from(config_path.clone());
            let prefs = preferences::Service::install(startup, &tasks);
            let scope = app.tasks().owner_scope("Images empty state test");
            let cache = Cache::with_scope(scope.clone(), Default::default());
            let page = Page(StoredValue::new_local(Rc::new(Workspace::new(
                Owner::current().expect("window owner"),
                scope.clone(),
                cache,
                CaptureWorkflow {
                    output: None,
                    copy_on_save: false,
                    early_exit: false,
                },
                prefs,
                Size2::new(1200.0, 760.0),
                Vec::new(),
            ))));
            *page_view.borrow_mut() = Some(page);
            view! { WorkspaceView(page = page) }
        })
        .expect("headless images empty state test ran");
}

#[test]
fn memory_image_auto_collapses_left_sidebar_expands_on_save_and_hides_single_item_arrows() {
    let temp = tempfile::tempdir().expect("tempdir");
    let config_path = temp.path().join("settings.toml");
    let save_dir = temp.path().join("saved");
    std::fs::create_dir_all(&save_dir).expect("create save dir");
    let save_path = save_dir.join("clip.png");

    let mut png_bytes = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(12, 8, image::Rgba([40, 180, 120, 255]))
        .write_to(&mut png_bytes, image::ImageFormat::Png)
        .expect("encode fixture png");
    let bytes: Arc<[u8]> = Arc::from(png_bytes.into_inner());

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let tasks = supervisor.scope();
    let page_slot: Rc<RefCell<Option<Page>>> = Rc::new(RefCell::new(None));
    let page_view = Rc::clone(&page_slot);
    let page_driver = Rc::clone(&page_slot);
    let save_path_driver = save_path.clone();

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        let surface = harness.platform().offscreens()[0].clone();
        surface.set_a11y_listener(true);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1200.0),
            DevicePx(760.0),
        )));
        harness.settle(16);

        let page = page_driver.borrow().expect("page constructed");
        wait_until(
            &mut harness,
            || page.read(|s| s.doc.is_some()),
            "memory clipboard image loads",
        );
        harness.settle(16);

        let filmstrip_label = Command::Filmstrip.label();
        let mem_nodes = collect_live_nodes(&surface);
        let mem_filmstrip = mem_nodes
            .iter()
            .find(|n| n.role == Role::Button && n.y0 < 56.0 && n.label == filmstrip_label)
            .expect("filmstrip button");
        assert!(
            mem_filmstrip.x0 < 100.0,
            "pure memory image must keep left sidebar auto-collapsed (x0={})",
            mem_filmstrip.x0
        );
        assert!(!page.enabled(Command::Filmstrip));
        assert!(page.enabled(Command::Inspector));
        assert!(
            mem_nodes
                .iter()
                .any(|n| n.role == Role::Heading && n.label == "Properties"),
            "right inspector must stay open for clipboard image editing"
        );
        assert!(
            !mem_nodes
                .iter()
                .any(|n| n.role == Role::Button && n.label == Command::Prev.label()),
            "memory image must not show Previous navigation button"
        );

        // Settings expands the left sidebar even while editing a memory image, then re-collapses.
        page.action(Command::Settings);
        harness.settle(16);
        let settings_nodes = collect_live_nodes(&surface);
        let settings_filmstrip = settings_nodes
            .iter()
            .find(|n| n.role == Role::Button && n.y0 < 56.0 && n.label == filmstrip_label)
            .expect("settings filmstrip button");
        assert!(settings_filmstrip.x0 >= 220.0);
        page.escape();
        harness.settle(16);
        let after_settings = collect_live_nodes(&surface);
        let collapsed_again = after_settings
            .iter()
            .find(|n| n.role == Role::Button && n.y0 < 56.0 && n.label == filmstrip_label)
            .expect("collapsed filmstrip button");
        assert!(collapsed_again.x0 < 100.0);

        // Saving to disk turns the memory image into a local file, expands the left sidebar,
        // and keeps Prev/Next arrows hidden when the folder holds only one image.
        page.action(Command::Save);
        wait_until(
            &mut harness,
            || {
                page.path().as_ref() == Some(&save_path_driver)
                    && !page.read(|s| s.catalog.entries.is_empty())
            },
            "saved memory image becomes local catalog entry",
        );
        gds::ui::notifications::close_all();
        harness.settle(16);

        let saved_nodes = collect_live_nodes(&surface);
        let saved_filmstrip = saved_nodes
            .iter()
            .find(|n| n.role == Role::Button && n.y0 < 56.0 && n.label == filmstrip_label)
            .expect("saved filmstrip button");
        assert!(
            saved_filmstrip.x0 >= 220.0,
            "saving a memory image to disk must expand left sidebar per preference (x0={})",
            saved_filmstrip.x0
        );
        assert!(page.enabled(Command::Filmstrip));
        assert!(
            !saved_nodes
                .iter()
                .any(|n| n.role == Role::Button && n.label == Command::Prev.label())
                && !saved_nodes
                    .iter()
                    .any(|n| n.role == Role::Button && n.label == Command::Next.label()),
            "single-image directory must hide Previous and Next buttons"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(1200.0, 760.0)
        .run_on(driver, move || {
            let app = Gds::install(tasks.clone());
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            let catalog = Catalog::new(Language::English, &[i18n::resource_for(Language::English)])
                .expect("English catalog");
            app.i18n().install_catalog(catalog);
            let startup = preferences::read_startup_from(config_path.clone());
            let prefs = preferences::Service::install(startup, &tasks);
            let scope = app.tasks().owner_scope("Images memory sidebar test");
            let cache = Cache::with_scope(scope.clone(), Default::default());
            let page = Page(StoredValue::new_local(Rc::new(Workspace::new(
                Owner::current().expect("window owner"),
                scope.clone(),
                cache,
                CaptureWorkflow {
                    output: Some(save_path.clone()),
                    copy_on_save: false,
                    early_exit: false,
                },
                prefs,
                Size2::new(1200.0, 760.0),
                Vec::new(),
            ))));
            page.load(Origin::Memory {
                kind: MemoryOrigin::Clipboard,
                bytes: Arc::clone(&bytes),
                format_hint: None,
            });
            *page_view.borrow_mut() = Some(page);
            view! { WorkspaceView(page = page) }
        })
        .expect("headless images memory sidebar test ran");
}

fn build_test_animated_gif(frames: &[([u8; 4], u32)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        encoder
            .set_repeat(image::codecs::gif::Repeat::Infinite)
            .expect("gif repeat");
        for &(color, delay_ms) in frames {
            let rgba = image::RgbaImage::from_pixel(8, 8, image::Rgba(color));
            let frame = image::Frame::from_parts(
                rgba,
                0,
                0,
                image::Delay::from_numer_denom_ms(delay_ms, 1),
            );
            encoder.encode_frame(frame).expect("encode gif frame");
        }
    }
    bytes
}

fn build_test_apng(frames: &[([u8; 4], u16, u16)]) -> Vec<u8> {
    use image::ImageEncoder as _;

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    fn chunk(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(12 + payload.len());
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out.extend_from_slice(&crc32(&out[4..]).to_be_bytes());
        out
    }

    fn extract(png: &[u8], target: &[u8; 4]) -> Vec<u8> {
        let mut pos = 8usize;
        let mut out = Vec::new();
        while pos + 12 <= png.len() {
            let len =
                u32::from_be_bytes([png[pos], png[pos + 1], png[pos + 2], png[pos + 3]]) as usize;
            if &png[pos + 4..pos + 8] == target {
                out.extend_from_slice(&png[pos + 8..pos + 8 + len]);
            }
            pos += 12 + len;
        }
        out
    }

    let encoded: Vec<Vec<u8>> = frames
        .iter()
        .map(|&(color, _, _)| {
            let rgba = image::RgbaImage::from_pixel(8, 8, image::Rgba(color));
            let mut buf = Vec::new();
            image::codecs::png::PngEncoder::new(&mut buf)
                .write_image(rgba.as_raw(), 8, 8, image::ExtendedColorType::Rgba8)
                .expect("encode png frame");
            buf
        })
        .collect();
    let ihdr = extract(&encoded[0], b"IHDR");

    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    out.extend_from_slice(&chunk(b"IHDR", &ihdr));
    let mut actl = Vec::new();
    actl.extend_from_slice(&(frames.len() as u32).to_be_bytes());
    actl.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&chunk(b"acTL", &actl));

    let mut seq = 0u32;
    for (idx, (&(_, num, den), png)) in frames.iter().zip(&encoded).enumerate() {
        let idat = extract(png, b"IDAT");
        let mut fctl = Vec::new();
        fctl.extend_from_slice(&seq.to_be_bytes());
        seq += 1;
        fctl.extend_from_slice(&8u32.to_be_bytes());
        fctl.extend_from_slice(&8u32.to_be_bytes());
        fctl.extend_from_slice(&0u32.to_be_bytes());
        fctl.extend_from_slice(&0u32.to_be_bytes());
        fctl.extend_from_slice(&num.to_be_bytes());
        fctl.extend_from_slice(&den.to_be_bytes());
        fctl.push(0);
        fctl.push(0);
        out.extend_from_slice(&chunk(b"fcTL", &fctl));
        if idx == 0 {
            out.extend_from_slice(&chunk(b"IDAT", &idat));
        } else {
            let mut fdat = Vec::with_capacity(4 + idat.len());
            fdat.extend_from_slice(&seq.to_be_bytes());
            seq += 1;
            fdat.extend_from_slice(&idat);
            out.extend_from_slice(&chunk(b"fdAT", &fdat));
        }
    }
    out.extend_from_slice(&chunk(b"IEND", &[]));
    out
}

#[test]
fn animated_images_show_playback_controls_and_disable_editing_and_annotations() {
    use crate::features::edit_canvas::ToolMode;

    let temp = tempfile::tempdir().expect("tempdir");
    let config_path = temp.path().join("settings.toml");
    let gif_path = temp.path().join("anim.gif");
    let apng_path = temp.path().join("anim.apng");
    let static_path = temp.path().join("still.png");
    std::fs::write(
        &gif_path,
        build_test_animated_gif(&[
            ([255, 0, 0, 255], 500),
            ([0, 255, 0, 255], 500),
            ([0, 0, 255, 255], 500),
        ]),
    )
    .expect("write gif");
    std::fs::write(
        &apng_path,
        build_test_apng(&[
            ([200, 40, 40, 255], 500, 1000),
            ([40, 40, 200, 255], 500, 1000),
        ]),
    )
    .expect("write apng");
    image::RgbaImage::from_pixel(8, 8, image::Rgba([20, 120, 220, 255]))
        .save(&static_path)
        .expect("write static png");

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let tasks = supervisor.scope();
    let page_slot: Rc<RefCell<Option<Page>>> = Rc::new(RefCell::new(None));
    let page_view = Rc::clone(&page_slot);
    let page_driver = Rc::clone(&page_slot);
    let gif_open = gif_path.clone();
    let apng_open = apng_path.clone();
    let static_open = static_path.clone();

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        let surface = harness.platform().offscreens()[0].clone();
        surface.set_a11y_listener(true);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1200.0),
            DevicePx(760.0),
        )));
        harness.settle(16);

        let page = page_driver.borrow().expect("page constructed");
        wait_until(
            &mut harness,
            || page.window().playback.status.get_untracked().frame_count() == 3,
            "animated GIF decodes all 3 frames",
        );
        harness.settle(16);

        // Autoplay begins active and footer displays transport controls.
        assert!(page.window().playback.playing.get_untracked());
        assert!(page.enabled(Command::TogglePlay));
        assert!(page.enabled(Command::PrevFrame));
        assert!(page.enabled(Command::NextFrame));
        let nodes = collect_live_nodes(&surface);
        let pause_btn = nodes
            .iter()
            .find(|n| n.role == Role::Button && n.label == "Pause")
            .expect("inspector should show Pause button while playing");
        assert!(
            pause_btn.x0 >= 950.0 && pause_btn.y0 < 650.0,
            "playback controls should be mounted inside the right inspector (pos=({}, {}))",
            pause_btn.x0,
            pause_btn.y0
        );
        assert!(
            nodes
                .iter()
                .any(|n| n.role == Role::Button && n.label == Command::PrevFrame.label()),
            "inspector should show Previous Frame button"
        );
        assert!(
            nodes
                .iter()
                .any(|n| n.role == Role::Button && n.label == Command::NextFrame.label()),
            "inspector should show Next Frame button"
        );
        assert!(
            nodes
                .iter()
                .any(|n| n.role == Role::Heading && n.label == "Playback"),
            "inspector should display Playback section heading"
        );
        let frame2_btn = nodes
            .iter()
            .find(|n| n.role == Role::Button && n.label == "Frame 2")
            .expect("inspector frame selector should render Frame 2 button")
            .clone();
        let speed_2x_btn = nodes
            .iter()
            .find(|n| n.role == Role::RadioButton && n.label == "2×")
            .expect("inspector should render 2× playback speed toggle")
            .clone();
        assert!(
            nodes
                .iter()
                .any(|n| n.role == Role::Label && n.label == "Frames"),
            "inspector should display Frames field for animated image"
        );
        assert!(
            !nodes
                .iter()
                .any(|n| n.role == Role::Button && n.label == "Rectangle"),
            "editing tool buttons must be replaced by frame selector on animated images"
        );

        // Background per-frame thumbnails register cleanly for all 3 frames.
        wait_until(
            &mut harness,
            || page.frame_thumbnail_url(2).is_some(),
            "per-frame thumbnails generate for all 3 frames",
        );
        for idx in 0..3 {
            let url = page
                .frame_thumbnail_url(idx)
                .expect("frame thumbnail url registered");
            assert!(url.starts_with("zgui-bytes:"));
        }

        // Clicking 2× updates playback speed while keeping animation playing.
        pointer_click(
            &mut harness,
            speed_2x_btn.center_x(),
            speed_2x_btn.center_y(),
            120,
        );
        assert_eq!(
            page.window().playback.speed.get_untracked(),
            crate::pages::workspace::ui::playback::PlaybackSpeed::Double
        );
        assert!(page.window().playback.playing.get_untracked());

        // Space toggles play/pause.
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::named(NamedKey::Space, PhysicalKey::Code(KeyCode::Space)),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Released,
            event: KeyEvent::named(NamedKey::Space, PhysicalKey::Code(KeyCode::Space)),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(12);
        assert!(!page.window().playback.playing.get_untracked());

        // Stepping forward advances frame index and updates active frame pixels.
        page.action(Command::NextFrame);
        harness.settle(12);
        assert_eq!(page.window().playback.frame_index.get_untracked(), 1);
        assert_eq!(
            page.read(|s| *s
                .doc
                .as_ref()
                .expect("doc")
                .active_frame_rgba()
                .get_pixel(0, 0)),
            image::Rgba([0, 255, 0, 255])
        );

        // Stepping backward wraps cleanly from 0 -> 2.
        page.action(Command::PrevFrame);
        page.action(Command::PrevFrame);
        harness.settle(12);
        assert_eq!(page.window().playback.frame_index.get_untracked(), 2);
        assert_eq!(
            page.read(|s| *s
                .doc
                .as_ref()
                .expect("doc")
                .active_frame_rgba()
                .get_pixel(0, 0)),
            image::Rgba([0, 0, 255, 255])
        );

        // Clicking Frame 2 in the inspector jumps straight to index 1 and stays paused.
        pointer_click(
            &mut harness,
            frame2_btn.center_x(),
            frame2_btn.center_y(),
            200,
        );
        assert!(!page.window().playback.playing.get_untracked());
        assert_eq!(page.window().playback.frame_index.get_untracked(), 1);
        assert_eq!(
            page.read(|s| *s
                .doc
                .as_ref()
                .expect("doc")
                .active_frame_rgba()
                .get_pixel(0, 0)),
            image::Rgba([0, 255, 0, 255])
        );

        // Editing, eyedropper, and annotation commands/tools must all be disabled on animated
        // images, leaving Pan, Copy, Export, and playback enabled.
        assert_eq!(page.read(|s| s.tool.tool), ToolMode::Pan);
        assert!(page.tool_enabled(ToolMode::Pan));
        for mode in [
            ToolMode::Pointer,
            ToolMode::Eyedropper,
            ToolMode::Crop,
            ToolMode::Rect,
            ToolMode::Ellipse,
            ToolMode::Arrow,
            ToolMode::Line,
            ToolMode::Brush,
            ToolMode::Highlighter,
            ToolMode::Text,
            ToolMode::Number,
            ToolMode::Mosaic,
            ToolMode::Blur,
            ToolMode::Spotlight,
        ] {
            assert!(
                !page.tool_enabled(mode),
                "tool {mode:?} must be disabled on animated GIF"
            );
        }
        for cmd in [
            Command::Cw,
            Command::Ccw,
            Command::FlipH,
            Command::FlipV,
            Command::Resize,
            Command::Undo,
            Command::Redo,
            Command::Crop,
            Command::Delete,
            Command::Duplicate,
            Command::Forward,
            Command::Backward,
            Command::Front,
            Command::Back,
        ] {
            assert!(
                !page.enabled(cmd),
                "command {cmd:?} must be disabled on animated GIF"
            );
        }

        // Selecting a disabled annotation tool or invoking Rotate is a no-op and does not dirty doc.
        page.action(Command::TogglePlay);
        harness.settle(8);
        assert!(page.window().playback.playing.get_untracked());
        page.select_tool(ToolMode::Rect);
        page.action(Command::Cw);
        harness.settle(8);
        assert_eq!(page.read(|s| s.tool.tool), ToolMode::Pan);
        assert!(!page.dirty());
        assert!(
            page.window().playback.playing.get_untracked(),
            "disabled edit command must not interrupt playback"
        );

        // APNG likewise disables editing/annotations while supporting multi-frame playback.
        page.load(Origin::LocalFile {
            path: apng_open.clone(),
            stamp: None,
        });
        wait_until(
            &mut harness,
            || {
                page.path().as_ref() == Some(&apng_open)
                    && page.window().playback.status.get_untracked().frame_count() == 2
            },
            "APNG loads and attaches 2 animation frames",
        );
        harness.settle(12);
        assert!(!page.enabled(Command::Cw));
        assert!(!page.tool_enabled(ToolMode::Rect));
        assert!(page.enabled(Command::TogglePlay));

        // Switching to a static PNG re-enables editing & annotation tools and hides playback UI.
        page.load(Origin::LocalFile {
            path: static_open.clone(),
            stamp: None,
        });
        wait_until(
            &mut harness,
            || {
                page.path().as_ref() == Some(&static_open)
                    && page.window().playback.status.get_untracked().frame_count() == 1
            },
            "static PNG loads and clears animation state",
        );
        harness.settle(12);
        assert!(page.enabled(Command::Cw));
        assert!(page.enabled(Command::Resize));
        assert!(page.tool_enabled(ToolMode::Pointer));
        assert!(page.tool_enabled(ToolMode::Eyedropper));
        assert!(page.tool_enabled(ToolMode::Rect));
        assert!(!page.enabled(Command::TogglePlay));

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(1200.0, 760.0)
        .run_on(driver, move || {
            let app = Gds::install(tasks.clone());
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            let catalog = Catalog::new(Language::English, &[i18n::resource_for(Language::English)])
                .expect("English catalog");
            app.i18n().install_catalog(catalog);
            let startup = preferences::read_startup_from(config_path.clone());
            let prefs = preferences::Service::install(startup, &tasks);
            let scope = app.tasks().owner_scope("Images playback test");
            let cache = Cache::with_scope(scope.clone(), Default::default());
            let page = Page(StoredValue::new_local(Rc::new(Workspace::new(
                Owner::current().expect("window owner"),
                scope.clone(),
                cache,
                CaptureWorkflow {
                    output: None,
                    copy_on_save: false,
                    early_exit: false,
                },
                prefs,
                Size2::new(1200.0, 760.0),
                Vec::new(),
            ))));
            page.load(Origin::LocalFile {
                path: gif_open.clone(),
                stamp: None,
            });
            *page_view.borrow_mut() = Some(page);
            view! { WorkspaceView(page = page) }
        })
        .expect("headless images playback test ran");
}

#[test]
fn dialog_dimension_math_enforces_byte_budget_and_preserves_aspect_on_clamp() {
    use super::dialogs::{
        apply_percent_to_dims, max_scale_percent_for, parse_positive_dimension,
        parse_scale_percent, scale_dimension_preserving_aspect,
    };
    use gds::service::image::ops::{MAX_RESIZE_EDGE_PX, validate_resize_dimensions};

    assert_eq!(parse_positive_dimension("0"), None);
    assert_eq!(parse_positive_dimension(" 1920 "), Some(1920));
    assert_eq!(
        parse_positive_dimension(&(MAX_RESIZE_EDGE_PX + 1).to_string()),
        None
    );

    // Small images can validly scale beyond 1000% (e.g. 100x100 -> 1500x1500) without flagging invalid.
    assert!(max_scale_percent_for((100, 100)) > 1500.0);
    assert_eq!(parse_scale_percent("1500%", (100, 100)), Some(1500.0));
    assert_eq!(parse_scale_percent("abc", (100, 100)), None);
    assert_eq!(parse_scale_percent("0", (100, 100)), None);

    // Proportional clamping preserves 2:1 aspect ratio and stays within the 1 GiB RGBA budget.
    let (clamped_w, clamped_h) = scale_dimension_preserving_aspect(30_000, 2000, 1000);
    assert!(validate_resize_dimensions(clamped_w, clamped_h).is_ok());
    let ratio = f64::from(clamped_w) / f64::from(clamped_h);
    assert!(
        (ratio - 2.0).abs() < 0.02,
        "expected ~2.0 ratio, got {ratio}"
    );

    let (pct_w, pct_h) = apply_percent_to_dims((4000, 2000), 1000.0);
    assert!(validate_resize_dimensions(pct_w, pct_h).is_ok());
    let pct_ratio = f64::from(pct_w) / f64::from(pct_h);
    assert!(
        (pct_ratio - 2.0).abs() < 0.02,
        "expected ~2.0 ratio after percent clamp, got {pct_ratio}"
    );
}

#[test]
fn directory_watch_banner_click_and_cached_export_workflows() {
    use super::super::{CachedExport, ExternalFileNotice};
    use crate::entities::document::{AnnotationItem, AnnotationKind, RgbaColor, ShapeFillMode};
    use crate::features::export::{self, ExportOptions};
    use crate::shared::geometry::Rect2;
    use gds::service::image::ops::StrokeStyle;
    use gds::service::image::source::Format;

    let tmp = tempfile::tempdir().expect("tempdir");
    let config_path = tmp.path().join("images.toml");
    let gallery = tmp.path().join("gallery");
    std::fs::create_dir_all(&gallery).expect("gallery dir");
    let photo1 = gallery.join("photo1.png");
    let photo2 = gallery.join("photo2.png");
    let photo3 = gallery.join("photo3.png");
    let mem_saved = tmp.path().join("clipboard-saved.png");

    let encode_solid = |w: u32, h: u32, px: [u8; 4]| -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba(px));
        let mut cursor = std::io::Cursor::new(Vec::new());
        img.write_to(&mut cursor, image::ImageFormat::Png)
            .expect("encode fixture png");
        cursor.into_inner()
    };

    let initial_bytes = encode_solid(48, 32, [20, 40, 200, 255]);
    let updated_bytes = encode_solid(64, 48, [220, 40, 20, 255]);
    let extra_bytes = encode_solid(24, 24, [40, 180, 60, 255]);
    std::fs::write(&photo1, &initial_bytes).expect("write photo1");

    let supervisor = Supervisor::new(true).expect("supervisor");
    let tasks = supervisor.scope();
    let page_cell: Rc<RefCell<Option<Page>>> = Rc::new(RefCell::new(None));
    let page_view = Rc::clone(&page_cell);
    let photo1_driver = photo1.clone();
    let photo2_driver = photo2.clone();
    let photo3_driver = photo3.clone();
    let mem_saved_driver = mem_saved.clone();
    let updated_for_driver = updated_bytes.clone();

    let click_node = |harness: &mut Harness<Box<dyn AppHandler>>, node: &LiveNode, ms: u64| {
        let pos = Point::new(
            CssPx(((node.x0 + node.x1) * 0.5) as f32),
            CssPx(((node.y0 + node.y1) * 0.5) as f32),
        );
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(pos),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(ms)),
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(ms)),
        });
        harness.settle(6);
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(ms + 20)),
        });
        harness.settle(16);
    };

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        let surface = harness.platform().offscreens()[0].clone();
        surface.set_a11y_listener(true);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1200.0),
            DevicePx(760.0),
        )));
        harness.settle(16);
        let page = page_cell.borrow().expect("page mounted");

        wait_until(
            &mut harness,
            || {
                page.path().as_ref() == Some(&photo1_driver)
                    && page
                        .window()
                        .directory_watch
                        .borrow()
                        .as_ref()
                        .is_some_and(|active| {
                            let tasks = active.owner.snapshot().tasks;
                            tasks.iter().any(|t| t.name == "Watch image directory")
                                && !tasks
                                    .iter()
                                    .any(|t| t.name == "Start image directory watch")
                        })
            },
            "initial image and directory watcher active",
        );
        // Ensure watcher owner stayed alive (not immediately cancelled on return).
        {
            let win = page.window();
            let guard = win.directory_watch.borrow();
            let active = guard.as_ref().expect("active directory watch");
            assert!(
                !active.owner.token().is_cancelled(),
                "directory watch Owner must stay alive after sync_directory_watch returns"
            );
        }

        // The OS directory watch is now bound; add photo2.png and modify photo1.png
        // with a deterministically advanced mtime so FileStamp always changes.
        std::fs::write(&photo2_driver, &extra_bytes).expect("write photo2");
        std::fs::write(&photo1_driver, &updated_for_driver).expect("modify photo1");
        std::fs::OpenOptions::new()
            .write(true)
            .open(&photo1_driver)
            .expect("open photo1 to advance mtime")
            .set_modified(std::time::SystemTime::now() + Duration::from_secs(2))
            .expect("advance photo1 mtime");

        wait_until(
            &mut harness,
            || {
                page.read(|s| s.catalog.entries.len() == 2)
                    && matches!(
                        page.window().external_notice.get_untracked(),
                        ExternalFileNotice::Modified { .. }
                    )
            },
            "watcher detects new sibling and external modification",
        );
        harness.settle(16);

        // Clicking Reload inside external_file_banner must work by mouse (not stolen by canvas capture).
        let reload_label = gds::i18n::text_untracked("external-banner-reload");
        let nodes = collect_live_nodes(&surface);
        let reload_btn = nodes
            .iter()
            .find(|n| n.role == Role::Button && n.label == reload_label)
            .expect("Reload button visible in external file banner");
        click_node(&mut harness, reload_btn, 100);

        wait_until(
            &mut harness,
            || {
                !page.is_loading_untracked()
                    && page.read(|s| {
                        s.doc
                            .as_ref()
                            .is_some_and(|d| d.output_dimensions() == (64, 48))
                    })
                    && page.window().external_notice.get_untracked() == ExternalFileNotice::None
            },
            "clicking Reload loads updated 64x48 image and clears external banner",
        );

        // Cached Export overwrite of the active file must bake annotations & clear history/dirty.
        page.change(|s| {
            let doc = s.doc.as_mut().expect("doc");
            let item = AnnotationItem {
                id: doc.allocate_annotation_id(),
                kind: AnnotationKind::Rect {
                    rect: Rect2::new(4.0, 4.0, 20.0, 16.0),
                    stroke: RgbaColor::rgb(255, 0, 0),
                    stroke_width: 2.0,
                    corner_radius: 0.0,
                    fill_mode: ShapeFillMode::Outline,
                    stroke_style: StrokeStyle::Solid,
                },
            };
            s.history.apply(
                crate::features::edit_canvas::EditCommand::AddAnnotations(Arc::from([item])),
                doc,
            );
        });
        assert!(page.dirty());
        let opts = ExportOptions {
            format: Format::Png,
            jpeg_quality: 92,
            resize: None,
            strip_exif: false,
        };
        let cached = page.read(|s| {
            let doc = s.doc.as_ref().expect("doc");
            let meta = s.metadata.as_ref().expect("meta");
            let rgba = export::PixelSource::from_document(doc)
                .materialize_blocking()
                .expect("materialize");
            let edits = meta.pending_edits();
            let bytes = export::encode_export_bytes_blocking(
                &rgba,
                &opts,
                doc.decoded.metadata.raw_exif.as_deref(),
                edits.as_ref(),
                meta.strip_privacy_on_save,
            )
            .expect("encode");
            CachedExport {
                epoch: page.window().epoch.get(),
                edit_revision: doc.edit_revision,
                strip_privacy_on_save: meta.strip_privacy_on_save,
                edits,
                options: opts,
                bytes: Arc::from(bytes),
                rgba,
            }
        });
        page.write_export_to(photo1_driver.clone(), opts, Some(cached), false);
        wait_until(
            &mut harness,
            || !page.window().busy.get_untracked() && !page.dirty(),
            "cached export overwrite bakes pixels and clears dirty state",
        );
        page.read(|s| {
            let doc = s.doc.as_ref().expect("doc");
            assert!(
                !doc.has_unbaked_ops(),
                "annotations must be baked on overwrite"
            );
            assert!(
                !s.history.can_undo(),
                "history must be cleared after baking"
            );
        });

        // External deletion banner stays dismissed even after another file event in the same folder.
        std::fs::remove_file(&photo1_driver).expect("delete photo1");
        wait_until(
            &mut harness,
            || page.window().external_notice.get_untracked() == ExternalFileNotice::Deleted,
            "watcher detects external deletion",
        );
        page.dismiss_external_notice();
        assert_eq!(
            page.window().external_notice.get_untracked(),
            ExternalFileNotice::None
        );
        std::fs::write(&photo3_driver, &extra_bytes).expect("write photo3");
        wait_until(
            &mut harness,
            || page.read(|s| s.catalog.entries.iter().any(|e| e.path == photo3_driver)),
            "watcher picks up photo3",
        );
        assert_eq!(
            page.window().external_notice.get_untracked(),
            ExternalFileNotice::None,
            "dismissed Deleted notice must not resurface on unrelated directory events"
        );

        // Saving a Memory image through write_export_to (Ctrl+S -> Export path) attaches origin & clears dirty.
        page.load(Origin::Memory {
            kind: MemoryOrigin::Clipboard,
            bytes: Arc::from(initial_bytes.clone()),
            format_hint: None,
        });
        wait_until(
            &mut harness,
            || {
                !page.is_loading_untracked()
                    && page.read(|s| {
                        s.doc
                            .as_ref()
                            .is_some_and(|d| matches!(d.decoded.origin, Origin::Memory { .. }))
                    })
            },
            "memory image loaded",
        );
        // Edit the memory image so it is dirty, then save through write_export_to
        // (Ctrl+S -> Export path) and verify it attaches the local file, bakes edits, and clears dirty.
        page.action(Command::Cw);
        assert!(page.dirty());
        page.write_export_to(mem_saved_driver.clone(), opts, None, true);
        wait_until(
            &mut harness,
            || {
                !page.window().busy.get_untracked()
                    && page.path().as_ref() == Some(&mem_saved_driver)
                    && !page.dirty()
            },
            "memory image save via export attaches local file and clears dirty state",
        );
        page.read(|s| {
            let doc = s.doc.as_ref().expect("saved doc");
            assert!(!doc.has_unbaked_ops(), "memory edits must be baked on save");
            assert_eq!(doc.output_dimensions(), (32, 48));
        });

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(1200.0, 760.0)
        .run_on(driver, move || {
            let app = Gds::install(tasks.clone());
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            let catalog = Catalog::new(Language::English, &[i18n::resource_for(Language::English)])
                .expect("English catalog");
            app.i18n().install_catalog(catalog);
            let startup = preferences::read_startup_from(config_path.clone());
            let prefs = preferences::Service::install(startup, &tasks);
            let scope = app.tasks().owner_scope("Images watch and export test");
            let cache = Cache::with_scope(scope.clone(), Default::default());
            let page = Page(StoredValue::new_local(Rc::new(Workspace::new(
                Owner::current().expect("window owner"),
                scope.clone(),
                cache,
                CaptureWorkflow {
                    output: None,
                    copy_on_save: false,
                    early_exit: false,
                },
                prefs,
                Size2::new(1200.0, 760.0),
                Vec::new(),
            ))));
            page.load(Origin::LocalFile {
                path: photo1.clone(),
                stamp: None,
            });
            *page_view.borrow_mut() = Some(page);
            view! { WorkspaceView(page = page) }
        })
        .expect("headless images watch and export test ran");
}

#[test]
fn clipboard_discard_on_exit_follows_preference_while_local_files_always_prompt() {
    use super::super::Pending;

    let tmp = tempfile::tempdir().expect("tempdir");
    let config_path = tmp.path().join("settings.toml");
    let local_path = tmp.path().join("local.png");
    let png_bytes = {
        let img = image::RgbaImage::from_pixel(32, 24, image::Rgba([120, 180, 220, 255]));
        let mut cursor = std::io::Cursor::new(Vec::new());
        img.write_to(&mut cursor, image::ImageFormat::Png)
            .expect("encode fixture png");
        Arc::<[u8]>::from(cursor.into_inner())
    };
    std::fs::write(&local_path, &*png_bytes).expect("write local png");

    let supervisor = Supervisor::new(false).expect("supervisor");
    let tasks = supervisor.scope();
    let page_slot: Rc<RefCell<Option<Page>>> = Rc::new(RefCell::new(None));
    let page_driver = Rc::clone(&page_slot);
    let page_view = Rc::clone(&page_slot);
    let bytes_for_driver = Arc::clone(&png_bytes);
    let local_for_driver = local_path.clone();

    let driver = move |app: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(app);
        harness.redraw_on_configure(true);
        harness.pump();
        let page = (*page_driver.borrow()).expect("page mounted");

        // 1. Dirty clipboard image: default preference (`false`) does NOT prompt on exit.
        wait_until(
            &mut harness,
            || !page.is_loading_untracked() && page.is_clipboard_document(),
            "clipboard image loaded",
        );
        page.action(Command::Cw);
        assert!(page.dirty());
        assert!(
            !page.should_confirm_quit(),
            "dirty clipboard image should not prompt on exit by default"
        );
        assert!(
            !page.window().confirm.is_open_untracked(),
            "confirm dialog must stay closed initially"
        );

        // 2. Enabling the preference makes exit prompt with ConfirmKind::Discard.
        page.window()
            .prefs
            .edit(|prefs| prefs.confirm_discard_clipboard_on_exit = true)
            .expect("enable confirm_discard_clipboard_on_exit");
        assert!(
            page.should_confirm_quit(),
            "dirty clipboard image must prompt on exit when preference is enabled"
        );
        page.request(Pending::Quit);
        assert!(
            page.window().confirm.is_open_untracked(),
            "request(Pending::Quit) must open discard confirm dialog when enabled"
        );
        let _ = page.window().confirm.take_pending();
        page.window().confirm.open_signal().set(false);

        // 3. Disabling the preference again skips exit prompt on clipboard image...
        page.window()
            .prefs
            .edit(|prefs| prefs.confirm_discard_clipboard_on_exit = false)
            .expect("disable confirm_discard_clipboard_on_exit");
        assert!(!page.should_confirm_quit());

        // ...while switching to another image still prompts for unsaved clipboard edits.
        page.request(Pending::Open {
            origin: Origin::LocalFile {
                path: local_for_driver.clone(),
                stamp: None,
            },
            catalog: None,
        });
        assert!(
            page.window().confirm.is_open_untracked(),
            "switching images must still confirm unsaved clipboard edits"
        );
        let _ = page.window().confirm.take_pending();
        page.window().confirm.open_signal().set(false);

        // 4. Stdin and local file documents still prompt on exit even when the clipboard option is off.
        page.load(Origin::Memory {
            kind: MemoryOrigin::Stdin,
            bytes: Arc::clone(&bytes_for_driver),
            format_hint: None,
        });
        wait_until(
            &mut harness,
            || !page.is_loading_untracked() && !page.is_clipboard_document(),
            "stdin image loaded",
        );
        page.action(Command::Cw);
        assert!(page.dirty());
        assert!(
            page.should_confirm_quit(),
            "dirty stdin image must still prompt on exit"
        );

        page.load(Origin::LocalFile {
            path: local_for_driver,
            stamp: None,
        });
        wait_until(
            &mut harness,
            || !page.is_loading_untracked() && page.path().is_some(),
            "local image loaded",
        );
        page.action(Command::Cw);
        assert!(page.dirty());
        assert!(
            page.should_confirm_quit(),
            "dirty local file must still prompt on exit"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(1200.0, 760.0)
        .run_on(driver, move || {
            let app = Gds::install(tasks.clone());
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            let catalog = Catalog::new(Language::English, &[i18n::resource_for(Language::English)])
                .expect("English catalog");
            app.i18n().install_catalog(catalog);
            let startup = preferences::read_startup_from(config_path.clone());
            let prefs = preferences::Service::install(startup, &tasks);
            let scope = app
                .tasks()
                .owner_scope("Images clipboard quit confirm test");
            let cache = Cache::with_scope(scope.clone(), Default::default());
            let page = Page(StoredValue::new_local(Rc::new(Workspace::new(
                Owner::current().expect("window owner"),
                scope.clone(),
                cache,
                CaptureWorkflow {
                    output: None,
                    copy_on_save: false,
                    early_exit: false,
                },
                prefs,
                Size2::new(1200.0, 760.0),
                Vec::new(),
            ))));
            page.load(Origin::Memory {
                kind: MemoryOrigin::Clipboard,
                bytes: Arc::clone(&png_bytes),
                format_hint: None,
            });
            *page_view.borrow_mut() = Some(page);
            view! { WorkspaceView(page = page) }
        })
        .expect("headless images clipboard quit confirm test ran");
}

#[test]
fn metadata_dialog_help_fullscreen_quit_copy_and_animation_fallback_workflows() {
    use super::super::{
        ConfirmKind, Pending, Subpage,
        playback::{AnimationLoadStatus, AnimationUnavailableReason},
    };
    use zgui::platform::PlatformCx as _;

    let dir = tempfile::tempdir().expect("tempdir");
    let config_path = dir.path().join("config.toml");
    let img1 = dir.path().join("photo1.png");
    let img2 = dir.path().join("photo2.png");
    let write_png = |path: &std::path::Path, w: u32, h: u32, rgba: [u8; 4]| {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba(rgba));
        img.save(path).expect("save sample png");
    };
    write_png(&img1, 48, 32, [40, 120, 200, 255]);
    write_png(&img2, 32, 48, [200, 80, 40, 255]);

    let supervisor = Supervisor::new(false).expect("supervisor");
    let tasks = supervisor.scope();
    let page_slot: Rc<RefCell<Option<Page>>> = Rc::new(RefCell::new(None));
    let page_driver = Rc::clone(&page_slot);
    let page_view = Rc::clone(&page_slot);
    let img1_driver = img1.clone();
    let img2_driver = img2.clone();

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.redraw_on_configure(true);
        let surface = harness.platform().offscreens()[0].clone();
        surface.set_a11y_listener(true);
        harness.pump();

        let page = (*page_driver.borrow()).expect("page mounted");
        wait_until(
            &mut harness,
            || {
                !page.is_loading_untracked()
                    && page.path().as_deref() == Some(img1_driver.as_path())
            },
            "initial image loaded",
        );

        // 1. `F1` opens Help subpage; `Esc` closes back to workspace.
        page.action(Command::Help);
        harness.pump();
        assert_eq!(page.window().subpage.get_untracked(), Subpage::Help);
        assert!(
            collect_live_nodes(&surface)
                .iter()
                .any(|node| node.label == "Keyboard Shortcuts"),
            "F1 must mount the shared HelpPage and subpage title"
        );
        page.escape();
        harness.pump();
        assert_eq!(page.window().subpage.get_untracked(), Subpage::None);

        // 2. `F11` toggles borderless fullscreen on WindowHandle; `Esc` exits fullscreen when idle.
        let win = page
            .window()
            .window_handle
            .clone()
            .expect("headless window handle");
        assert_eq!(win.fullscreen().get_untracked(), None);
        page.action(Command::Fullscreen);
        harness
            .platform()
            .waker()
            .wake(zgui::platform::WakeReason::SurfaceStateChanged(
                surface.id(),
            ));
        harness.settle(8);
        assert_eq!(
            win.fullscreen().get_untracked(),
            Some(FullscreenMode::Borderless)
        );
        page.escape();
        harness
            .platform()
            .waker()
            .wake(zgui::platform::WakeReason::SurfaceStateChanged(
                surface.id(),
            ));
        harness.settle(8);
        assert_eq!(win.fullscreen().get_untracked(), None);

        // 3. `EditMetadata` opens modal, applying edits dirties draft, and `Ctrl+S` writes EXIF losslessly.
        page.action(Command::EditMetadata);
        harness.settle(12);
        assert!(page.window().metadata_dialog.is_open_untracked());
        let meta_nodes = collect_live_nodes(&surface);
        assert!(
            meta_nodes
                .iter()
                .any(|n| n.role == Role::RadioButton && n.label == "No rating"),
            "metadata rating segmented control must preserve No rating a11y label"
        );
        assert!(
            meta_nodes
                .iter()
                .any(|n| n.role == Role::RadioButton && n.label == "1 star"),
            "metadata rating segmented control must preserve 1 star a11y label"
        );
        let four_stars = meta_nodes
            .iter()
            .find(|n| n.role == Role::RadioButton && n.label == "4 stars")
            .expect("metadata rating 4 stars option")
            .clone();
        pointer_click(
            &mut harness,
            four_stars.center_x(),
            four_stars.center_y(),
            100,
        );
        let tags_input = meta_nodes
            .iter()
            .find(|n| n.role == Role::TextInput && n.label == "Tags")
            .expect("metadata tags input field")
            .clone();
        pointer_click(
            &mut harness,
            tags_input.center_x(),
            tags_input.center_y(),
            160,
        );
        for ch in ["s", "u", "n"] {
            harness.deliver_to_first(SurfaceEvent::Key {
                state: KeyState::Pressed,
                event: KeyEvent::character(ch),
                modifiers: Modifiers::NONE,
                timestamp: Timestamp::ORIGIN,
            });
            harness.deliver_to_first(SurfaceEvent::Key {
                state: KeyState::Released,
                event: KeyEvent::character(ch),
                modifiers: Modifiers::NONE,
                timestamp: Timestamp::ORIGIN,
            });
        }
        harness.settle(8);
        // Submit via Alt+A without pressing Enter first; uncommitted tag draft must flush cleanly.
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::character("a"),
            modifiers: Modifiers::ALT,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Released,
            event: KeyEvent::character("a"),
            modifiers: Modifiers::ALT,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(12);
        assert!(
            !page.window().metadata_dialog.is_open_untracked(),
            "Alt+A must confirm and close metadata dialog"
        );
        assert_eq!(
            page.read(|s| s
                .metadata
                .as_ref()
                .map(|m| (m.draft.rating, m.tags.clone()))),
            Some((Some(4), vec!["sun".to_owned()])),
            "Alt+A must commit rating and flush uncommitted tag draft"
        );
        page.apply_metadata_edit(
            gds::service::image::metadata::EditableFields {
                title: Some("Harbor Light".to_owned()),
                artist: Some("QA Tester".to_owned()),
                rating: Some(5),
                captured_at: Some("2026:12:15 09:30:00".to_owned()),
                gps: Some(gds::service::image::metadata::GpsCoords {
                    latitude: 31.2304,
                    longitude: 121.4737,
                }),
                ..Default::default()
            },
            Vec::new(),
        );
        harness.pump();
        assert!(page.dirty());

        // 4. Quit vs Switch confirmation kinds and copy are distinct while document is dirty.
        page.request(Pending::Quit);
        harness.pump();
        assert_eq!(
            page.window().confirm.kind_signal().get_untracked(),
            ConfirmKind::DiscardQuit
        );
        assert!(
            collect_live_nodes(&surface)
                .iter()
                .any(|node| node.label == "Discard unsaved changes and close?"),
            "quit confirmation must display close copy"
        );
        page.window().confirm.open_signal().set(false);
        let _ = page.window().confirm.take_pending();
        harness.pump();

        page.request(Pending::Open {
            origin: Origin::LocalFile {
                path: img2_driver.clone(),
                stamp: None,
            },
            catalog: None,
        });
        harness.pump();
        assert_eq!(
            page.window().confirm.kind_signal().get_untracked(),
            ConfirmKind::DiscardSwitch
        );
        assert!(
            collect_live_nodes(&surface)
                .iter()
                .any(|node| node.label == "Discard unsaved changes and switch image?"),
            "switch confirmation must display switch-image copy"
        );
        page.window().confirm.open_signal().set(false);
        let _ = page.window().confirm.take_pending();
        harness.pump();

        // Save metadata edits losslessly and verify EXIF persisted on disk.
        page.action(Command::Save);
        wait_until(
            &mut harness,
            || !page.window().busy.get_untracked() && !page.dirty(),
            "metadata lossless save finished",
        );
        let saved_bytes = std::fs::read(&img1_driver).expect("read saved png");
        let saved_meta = gds::service::image::metadata::inspect_bytes(
            &saved_bytes,
            gds::service::image::source::Format::Png,
            Some(saved_bytes.len() as u64),
        )
        .expect("inspect saved png");
        assert_eq!(saved_meta.editable.title.as_deref(), Some("Harbor Light"));
        assert_eq!(saved_meta.editable.artist.as_deref(), Some("QA Tester"));
        assert_eq!(saved_meta.editable.rating, Some(5));
        assert_eq!(
            saved_meta.editable.captured_at.as_deref(),
            Some("2026:12:15 09:30:00")
        );
        assert!(saved_meta.editable.gps.is_some());

        // 5. Multi-frame media whose format cannot play animation transitions to Unavailable
        // immediately instead of stalling on Decoding.
        page.change(|s| {
            let doc = s.doc.as_mut().expect("doc");
            doc.decoded.format = gds::service::image::source::Format::Jxl;
            doc.decoded.metadata.technical.frame_count = Some(4);
        });
        page.decode_animation_for_current(page.window().epoch.get());
        harness.pump();
        assert_eq!(
            page.window().playback.status.get_untracked(),
            AnimationLoadStatus::Unavailable(AnimationUnavailableReason::UnsupportedFormat)
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(1200.0, 760.0)
        .run_on(driver, move || {
            let app = Gds::install(tasks.clone());
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            let catalog = Catalog::new(Language::English, &[i18n::resource_for(Language::English)])
                .expect("English catalog");
            app.i18n().install_catalog(catalog);
            let startup = preferences::read_startup_from(config_path.clone());
            let prefs = preferences::Service::install(startup, &tasks);
            let scope = app.tasks().owner_scope("Images v0.0.9 workflows test");
            let cache = Cache::with_scope(scope.clone(), Default::default());
            let page = Page(StoredValue::new_local(Rc::new(Workspace::new(
                Owner::current().expect("window owner"),
                scope.clone(),
                cache,
                CaptureWorkflow {
                    output: None,
                    copy_on_save: false,
                    early_exit: false,
                },
                prefs,
                Size2::new(1200.0, 760.0),
                Vec::new(),
            ))));
            page.load(Origin::LocalFile {
                path: img1.clone(),
                stamp: None,
            });
            *page_view.borrow_mut() = Some(page);
            view! { WorkspaceView(page = page) }
        })
        .expect("headless images v0.0.9 workflows test ran");
}
