use std::sync::{Arc, Mutex};

use gds::app::Gds;
use gds::appearance::{theme, tokens};
use gds::service::task_manager::Scope;
use gds::ui::frame::{FrameProps, WorkspaceFrameProps};
use gds::ui::keytips::KeytipHostProps;
use gds::ui::sidebar::SidebarPresentation;
use zgui::app::Fonts;
use zgui::atlas::{SinkError, TextureFormat, TextureId, TextureSink};
use zgui::geom::{CssPx, Device, DevicePx, Edges, Point, Rect, Size};
use zgui::platform::{AppHandler, Decorations, PlatformError, Surface, SurfaceEvent};
use zgui::prelude::*;
use zgui::reactive::{RwSignal, flush};
use zgui::render::{
    ExternalTexture, FrameOutcome, FrameStats, MemoryReport, RenderCapabilities, RenderTarget,
    Renderer, TextureHandle,
};
use zgui::runtime::AppError;
use zgui::view;
use zgui::vocab::{Modifiers, PointerAction, PointerButton, PointerEvent, Role, Timestamp};
use zgui_platform_headless::Harness;

use super::{Page, Preferences, View, opacity_matches_default};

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

#[test]
fn opacity_equivalence_and_page_cycling_match_gpui_contracts() {
    assert!(opacity_matches_default(0.85, 0.85));
    assert!(opacity_matches_default(0.853, 0.85));
    assert!(opacity_matches_default(0.996, 1.0));
    assert!(!opacity_matches_default(0.84, 0.85));

    assert_eq!(View::adjacent(Page::General, false), Page::Appearance);
    assert_eq!(View::adjacent(Page::General, true), Page::Performance);
    assert_eq!(View::adjacent(Page::Performance, false), Page::General);
    use gds::ui::{Shortcut, settings::category_shortcut};
    assert_eq!(category_shortcut(0, 1, 6), Shortcut::parse("Ctrl+Tab"));
    assert_eq!(
        category_shortcut(0, 5, 6),
        Shortcut::parse("Ctrl+Shift+Tab")
    );
    assert_eq!(category_shortcut(0, 2, 6), None);
}

#[test]
fn settings_sidebar_fits_column_preserves_clicked_nav_focus_and_centers_collapsed_icons() {
    let content_focus_slot: Arc<Mutex<Option<NodeRef>>> = Arc::new(Mutex::new(None));
    let nav_refs_slot: Arc<Mutex<Option<[NodeRef; Page::ALL.len()]>>> = Arc::new(Mutex::new(None));
    let page_slot: Arc<Mutex<Option<RwSignal<Page, zgui::reactive::LocalStorage>>>> =
        Arc::new(Mutex::new(None));
    let width_slot: Arc<Mutex<Option<RwSignal<f32, zgui::reactive::LocalStorage>>>> =
        Arc::new(Mutex::new(None));
    let focused_slot: Arc<
        Mutex<Option<Signal<Option<zgui::view::NodeId>, zgui::reactive::LocalStorage>>>,
    > = Arc::new(Mutex::new(None));

    let content_driver = Arc::clone(&content_focus_slot);
    let nav_driver = Arc::clone(&nav_refs_slot);
    let page_driver = Arc::clone(&page_slot);
    let width_driver = Arc::clone(&width_slot);
    let focused_driver = Arc::clone(&focused_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1280.0),
            DevicePx(800.0),
        )));
        harness.settle(32);

        let surface = harness
            .platform()
            .offscreens()
            .first()
            .cloned()
            .expect("headless surface");
        harness
            .platform()
            .set_surface_tiled(surface.id(), Edges::ALL);
        harness.settle(16);

        // 1. Regression check for #94: `.gds-settings-sidebar` fits 224px and leaves >1000px for content!
        let content_node = content_driver.lock().expect("lock").expect("content ref");
        let content_bounds = content_node.window_bounds().expect("content bounds");
        let scale = content_node.scale().max(1.0);
        let content_x = content_bounds.origin.x.0 / scale;
        let content_w = content_bounds.size.width.0 / scale;
        assert!(
            (content_x - tokens::SIDEBAR_WIDTH).abs() < 2.0,
            "settings content must start at sidebar boundary (~224px), got x={content_x}"
        );
        assert!(
            content_w > 1000.0,
            "settings content must fill remaining 1280px width (>1000px), got w={content_w}"
        );

        // 2. Click the Appearance NavItem -> switches page WITHOUT yanking focus to `page_focus`!
        let appearance_pos = Point::new(CssPx(80.0), CssPx(72.0));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(appearance_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(appearance_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(16);

        let current_page = page_driver
            .lock()
            .expect("lock")
            .expect("page sig")
            .get_untracked();
        assert_eq!(current_page, Page::Appearance);

        let focused_after_click = focused_driver
            .lock()
            .expect("lock")
            .expect("focused signal")
            .get_untracked();
        assert!(
            focused_after_click.is_some(),
            "clicked category NavItem must retain focus"
        );
        let nav_refs = nav_driver.lock().expect("lock").expect("nav refs");
        assert_eq!(
            focused_after_click,
            nav_refs[Page::Appearance.index()].get_untracked(),
            "clicked Appearance NavItem must retain direct focus (not yanked to page_focus)"
        );
        assert_ne!(
            focused_after_click,
            content_node.get_untracked(),
            "clicking a category NavItem must NOT yank focus onto page_focus"
        );

        let a11y_nodes: Vec<_> = surface
            .a11y_log()
            .into_iter()
            .flat_map(|update| update.nodes)
            .map(|(_, node)| {
                (
                    node.role(),
                    node.label().map(str::to_owned),
                    node.bounds()
                        .map(|rect| (rect.x1 - rect.x0, rect.y1 - rect.y0)),
                )
            })
            .collect();
        for expected_select in [
            "Theme source",
            "Built-in palette",
            "Color mode",
            "Icon theme",
        ] {
            let select_size = a11y_nodes
                .iter()
                .rev()
                .find_map(|(role, label, size)| {
                    (*role == Role::ComboBox && label.as_deref() == Some(expected_select))
                        .then_some(*size)
                        .flatten()
                })
                .unwrap_or_else(|| {
                    panic!("{expected_select} must expose Role::ComboBox SelectTrigger bounds")
                });
            let width_css = select_size.0 / f64::from(scale);
            let height_css = select_size.1 / f64::from(scale);
            assert!(
                (width_css - f64::from(gds::ui::settings::CONTROL_WIDTH)).abs() < 1.0,
                "{expected_select} SelectTrigger must fill CONTROL_WIDTH (260px), got {width_css}"
            );
            assert!(
                (height_css - 36.0).abs() < 1.0,
                "{expected_select} SelectTrigger must match 36px control height, got {height_css}"
            );
        }
        let switch_sizes: Vec<(f64, f64)> = a11y_nodes
            .iter()
            .filter_map(|(role, _, size)| (*role == Role::Switch).then_some(*size).flatten())
            .collect();
        assert!(
            switch_sizes.len() >= 2,
            "Appearance page must render Rounded corners and Interface animations ToggleSwitch controls"
        );
        for (sw_w, sw_h) in switch_sizes {
            let width_css = sw_w / f64::from(scale);
            let height_css = sw_h / f64::from(scale);
            assert!(
                (width_css - 44.0).abs() < 1.0 && (height_css - 24.0).abs() < 1.0,
                "Settings ToggleSwitch must lay out at 44x24px alongside 36px controls, got {width_css}x{height_css}"
            );
        }
        assert!(
            a11y_nodes
                .iter()
                .any(|(role, label, _)| *role == Role::Button
                    && label.as_deref() == Some("Reset to default")),
            "modified Theme source row must render Reset to default IconButton"
        );

        // 3. Collapse sidebar width to 56px -> content shifts cleanly to x=56px and category rail centers at x=28px!
        let width_sig = width_driver.lock().expect("lock").expect("width sig");
        width_sig.set(tokens::COLLAPSED_SIDEBAR_WIDTH);
        flush();
        harness.settle(24);

        let collapsed_content_bounds = content_node.window_bounds().expect("collapsed content");
        let collapsed_content_x = collapsed_content_bounds.origin.x.0 / scale;
        assert!(
            (collapsed_content_x - tokens::COLLAPSED_SIDEBAR_WIDTH).abs() < 2.0,
            "collapsed settings content must start at ~56px, got x={collapsed_content_x}"
        );

        let collapsed_nav_centers: Vec<f32> = nav_refs
            .into_iter()
            .map(|node| {
                let b = node.window_bounds().expect("collapsed nav item bounds");
                (b.origin.x.0 + b.size.width.0 * 0.5) / scale
            })
            .collect();
        assert_eq!(collapsed_nav_centers.len(), Page::ALL.len());
        assert!(
            collapsed_nav_centers
                .iter()
                .all(|cx| (cx - tokens::COLLAPSED_SIDEBAR_WIDTH * 0.5).abs() < 0.5)
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_decorations(Decorations::None)
        .with_size(1280.0, 800.0)
        .run_on(driver, move || {
            let gds = Gds::install(Scope::default());
            let catalog = crate::shared::i18n::prepare(gds::i18n::Language::English)
                .expect("English catalog");
            gds.i18n().install_catalog(catalog);

            let mut initial = Preferences::default();
            initial.appearance.source = theme::Source::Builtin;
            let prefs = RwSignal::new_local(initial);
            let apply_prefs = prefs;
            let view = View::new(prefs.read_only(), move |next| apply_prefs.set(next));

            let sidebar_w = RwSignal::new_local(tokens::SIDEBAR_WIDTH);
            *width_slot.lock().expect("lock") = Some(sidebar_w);
            *content_focus_slot.lock().expect("lock") = Some(view.page_focus);
            *nav_refs_slot.lock().expect("lock") = Some(view.nav_refs);
            *page_slot.lock().expect("lock") = Some(view.page);
            *focused_slot.lock().expect("lock") = Some(zgui::view::focused_node());

            let sidebar_view = view.sidebar(SidebarPresentation::default());
            let content_view = view.content();

            view! {
                KeytipHost {
                    Frame(sidebar_width = Signal::from(sidebar_w)) {
                        WorkspaceFrame(
                            sidebar = sidebar_view,
                            content = content_view,
                            paint_content_surface = true,
                        )
                    }
                }
            }
        })
        .expect("headless settings layout test succeeds");
}

#[test]
fn terminal_page_subform_stays_mounted_across_nested_preference_edits() {
    let prefs_slot: Arc<Mutex<Option<RwSignal<Preferences, zgui::reactive::LocalStorage>>>> =
        Arc::new(Mutex::new(None));
    let page_slot: Arc<Mutex<Option<RwSignal<Page, zgui::reactive::LocalStorage>>>> =
        Arc::new(Mutex::new(None));

    let prefs_driver = Arc::clone(&prefs_slot);
    let page_driver = Arc::clone(&page_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1280.0),
            DevicePx(800.0),
        )));
        let surface = harness
            .platform()
            .offscreens()
            .first()
            .cloned()
            .expect("headless surface");
        surface.set_a11y_listener(true);
        harness.settle(24);

        let page = page_driver.lock().expect("lock").expect("page sig");
        page.set(Page::Terminal);
        flush();
        harness.settle(24);

        let collect_switch_ids = || -> Vec<zgui::vocab::NodeId> {
            let mut ids = Vec::new();
            for update in surface.a11y_log() {
                for (id, node) in update.nodes {
                    if node.role() == Role::Switch && !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
            ids
        };

        let before_ids = collect_switch_ids();
        assert!(
            before_ids.len() >= 2,
            "Terminal page must mount enable toggle plus subform toggles, got {}",
            before_ids.len()
        );

        // Mutating a nested terminal boolean must NOT tear down & recreate subform Switch nodes!
        let prefs = prefs_driver.lock().expect("lock").expect("prefs sig");
        prefs.update(|p| p.terminal.login_shell = !p.terminal.login_shell);
        flush();
        harness.settle(16);

        let after_ids = collect_switch_ids();
        assert_eq!(
            before_ids, after_ids,
            "editing nested terminal preferences must preserve mounted subform ToggleSwitch nodes without remounting"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_decorations(Decorations::None)
        .with_size(1280.0, 800.0)
        .run_on(driver, move || {
            let gds = Gds::install(Scope::default());
            let catalog = crate::shared::i18n::prepare(gds::i18n::Language::English)
                .expect("English catalog");
            gds.i18n().install_catalog(catalog);

            let initial = Preferences {
                terminal_enabled: Some(true),
                ..Default::default()
            };
            let prefs = RwSignal::new_local(initial);
            let apply_prefs = prefs;
            let view = View::new(prefs.read_only(), move |next| apply_prefs.set(next));

            *prefs_slot.lock().expect("lock") = Some(prefs);
            *page_slot.lock().expect("lock") = Some(view.page);

            view.content()
        })
        .expect("terminal subform Show stability test succeeds");
}
