use zgui::prelude::*;
use zgui::reactive::{Mounted, RwSignal, install};
use zgui::view;
use zgui::vocab::{Role, SemanticFlags, Toggled};

use super::{
    ApplicationMenuButtonProps, ButtonProps, IconButtonProps, apply_toggled, button_attrs,
};
use crate::ui::Shortcut;
use crate::ui::icon::IconName;
use crate::ui::keytips::KeytipHostProps;

#[test]
fn untoggled_buttons_omit_a11y_toggled_while_toggled_buttons_set_it() {
    install().ok();
    let scope = Mounted::new();
    scope.with(|| {
        let push = apply_toggled(Attrs::new().a11y_from(A11yBinding::new(Role::Button)), None);
        assert_eq!(
            push.a11y().map(|a| {
                let lowered = a.lower();
                (lowered.role, lowered.toggled)
            }),
            Some((Role::Button, None))
        );

        let toggled_on = apply_toggled(
            Attrs::new().a11y_from(A11yBinding::new(Role::Button)),
            Some(Signal::stored_local(true)),
        );
        assert_eq!(
            toggled_on.a11y().map(|a| {
                let lowered = a.lower();
                (lowered.role, lowered.toggled)
            }),
            Some((Role::Button, Some(Toggled::True)))
        );

        let _push_view = view! { Button { "Cancel" } };
        let _toggle_view = view! { Button(toggled = true) { "Mute" } };
        let _icon_push = view! { IconButton(icon = IconName::Menu, label = "Menu") };
        let _icon_toggle =
            view! { IconButton(icon = IconName::Pin, label = "Pin", toggled = false) };
    });
    scope.unmount();
}

#[test]
fn button_attrs_expose_loading_busy_and_keyboard_shortcut() {
    install().ok();
    let scope = Mounted::new();
    scope.with(|| {
        let loading = RwSignal::new_local(false);
        let active = RwSignal::new_local(true);
        let shortcut_enabled = RwSignal::new_local(true);
        let shortcut = Shortcut::parse("Ctrl+S").expect("valid Ctrl+S shortcut");

        let attrs = button_attrs(
            Attrs::new().a11y_from(A11yBinding::new(Role::Button)),
            None,
            loading.into(),
            active.into(),
            Some(&shortcut),
            shortcut_enabled.into(),
        );

        let initial = attrs
            .a11y()
            .expect("button_attrs sets accessibility binding")
            .lower();
        assert_eq!(initial.role, Role::Button);
        assert_eq!(initial.toggled, None);
        assert!(!initial.flags.contains(SemanticFlags::BUSY));
        assert_eq!(initial.keyboard_shortcut.as_deref(), Some("Ctrl+S"));

        loading.set(true);
        shortcut_enabled.set(false);
        let busy = attrs
            .a11y()
            .expect("button_attrs updates accessibility binding")
            .lower();
        assert!(busy.flags.contains(SemanticFlags::BUSY));
        assert_eq!(busy.keyboard_shortcut, None);

        shortcut_enabled.set(true);
        let restored = attrs
            .a11y()
            .expect("button_attrs restores keyboard shortcut")
            .lower();
        assert_eq!(restored.keyboard_shortcut.as_deref(), Some("Ctrl+S"));
    });
    scope.unmount();
}

#[test]
fn headless_buttons_verify_36px_32px_inline_keytip_and_push_vs_toggle_roles() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::Duration;

    use zgui::geom::Point;
    use zgui::platform::{AppHandler, PlatformError, Surface, SurfaceEvent};
    use zgui::runtime::AppError;
    use zgui::vocab::{
        KeyCode, KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, PointerAction,
        PointerButton, PointerEvent, Timestamp,
    };
    use zgui_platform_headless::Harness;

    #[derive(Debug, Default)]
    struct HeadlessSink {
        atlas: zgui::atlas::MemorySink,
        target: Option<zgui::render::RenderTarget>,
    }

    impl zgui::render::Renderer for HeadlessSink {
        fn capabilities(&self) -> zgui::render::RenderCapabilities {
            zgui::render::RenderCapabilities::MINIMAL
        }

        fn configure(&mut self, target: zgui::render::RenderTarget) {
            self.target = Some(target);
        }

        fn target(&self) -> Option<zgui::render::RenderTarget> {
            self.target
        }

        fn register_external(
            &mut self,
            _texture: zgui::render::ExternalTexture,
        ) -> zgui::render::TextureHandle {
            zgui::render::TextureHandle(0)
        }

        fn release_external(&mut self, _handle: zgui::render::TextureHandle) {}

        fn memory(&self) -> zgui::render::MemoryReport {
            zgui::render::MemoryReport::default()
        }

        fn draw(
            &mut self,
            _scene: &zgui::scene::Scene,
            _damage: &zgui::bits::DamageSet,
        ) -> zgui::render::FrameOutcome {
            zgui::render::FrameOutcome::Presented(zgui::render::FrameStats::default())
        }

        fn texture_sink(&mut self) -> &mut dyn zgui::atlas::TextureSink {
            &mut self.atlas
        }
    }

    let push_clicks = Rc::new(Cell::new(0usize));
    let loading_clicks = Rc::new(Cell::new(0usize));
    let push_ref_slot: Rc<RefCell<Option<NodeRef>>> = Rc::new(RefCell::new(None));
    let loading_ref_slot: Rc<RefCell<Option<NodeRef>>> = Rc::new(RefCell::new(None));
    let icon_ref_slot: Rc<RefCell<Option<NodeRef>>> = Rc::new(RefCell::new(None));

    let push_clicks_view = Rc::clone(&push_clicks);
    let loading_clicks_view = Rc::clone(&loading_clicks);
    let push_slot_view = Rc::clone(&push_ref_slot);
    let loading_slot_view = Rc::clone(&loading_ref_slot);
    let icon_slot_view = Rc::clone(&icon_ref_slot);

    let push_clicks_check = Rc::clone(&push_clicks);
    let loading_clicks_check = Rc::clone(&loading_clicks);
    let push_slot_check = Rc::clone(&push_ref_slot);
    let loading_slot_check = Rc::clone(&loading_ref_slot);
    let icon_slot_check = Rc::clone(&icon_ref_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.pump();
        if let Some(surface) = harness.platform().offscreens().first() {
            surface.set_a11y_listener(true);
        }
        harness.settle(4);

        // Verify 36px standard Button height and 32x32px IconButton target size.
        let push_node = push_slot_check.borrow().expect("push node");
        let push_bounds = push_node.window_bounds().expect("push bounds");
        let scale = push_node.scale().max(1.0);
        assert_eq!(
            (push_bounds.size.height.0 / scale).round(),
            36.0,
            "standard ButtonSize::Md height must be 36px"
        );
        let initial_width = push_bounds.size.width.0 / scale;

        let icon_node = icon_slot_check.borrow().expect("icon node");
        let icon_bounds = icon_node.window_bounds().expect("icon bounds");
        assert_eq!(
            (icon_bounds.size.width.0 / scale).round(),
            32.0,
            "IconButton width must be 32px"
        );
        assert_eq!(
            (icon_bounds.size.height.0 / scale).round(),
            32.0,
            "IconButton height must be 32px"
        );

        // Holding Ctrl animates the inline keytip suffix wider over 140ms, and releasing Ctrl
        // returns width back to `initial_width`.
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::named(NamedKey::Control, PhysicalKey::Code(KeyCode::ControlLeft)),
            modifiers: Modifiers::CONTROL,
            timestamp: Timestamp::ORIGIN,
        });
        harness.run_for(Duration::from_millis(160), Duration::from_millis(16));
        let expanded_width = push_node
            .window_bounds()
            .expect("expanded bounds")
            .size
            .width
            .0
            / scale;
        assert!(
            expanded_width > initial_width,
            "holding Ctrl must expand inline button keytip suffix ({expanded_width} > {initial_width})"
        );

        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Released,
            event: KeyEvent::named(NamedKey::Control, PhysicalKey::Code(KeyCode::ControlLeft)),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(160)),
        });
        harness.run_for(Duration::from_millis(160), Duration::from_millis(16));
        let restored_width = push_node
            .window_bounds()
            .expect("restored bounds")
            .size
            .width
            .0
            / scale;
        assert!(
            (restored_width - initial_width).abs() <= 0.5,
            "releasing Ctrl must collapse inline suffix back to initial width ({restored_width} vs {initial_width})"
        );

        let click_node = |harness: &mut Harness<Box<dyn AppHandler>>,
                          slot: &RefCell<Option<NodeRef>>| {
            let node = slot.borrow().expect("node ref populated");
            let bounds = node.window_bounds().expect("laid-out bounds");
            let scale = node.scale().max(1.0);
            let cx = (bounds.origin.x.0 + bounds.size.width.0 * 0.5) / scale;
            let cy = (bounds.origin.y.0 + bounds.size.height.0 * 0.5) / scale;
            let at = Point::new(zgui::geom::CssPx(cx), zgui::geom::CssPx(cy));
            for (action, event) in [
                (PointerAction::Moved, PointerEvent::mouse(at)),
                (
                    PointerAction::Pressed,
                    PointerEvent::mouse(at).with_button(PointerButton::Primary),
                ),
                (
                    PointerAction::Released,
                    PointerEvent::mouse(at).with_button(PointerButton::Primary),
                ),
            ] {
                harness.deliver_to_first(SurfaceEvent::Pointer {
                    action,
                    event,
                    modifiers: Modifiers::NONE,
                    timestamp: Timestamp::ORIGIN,
                });
            }
            harness.settle(4);
        };

        click_node(&mut harness, &push_slot_check);
        assert_eq!(push_clicks_check.get(), 1);

        click_node(&mut harness, &loading_slot_check);
        assert_eq!(
            loading_clicks_check.get(),
            0,
            "loading button must block clicks"
        );

        let offscreen = harness.platform().offscreens()[0].clone();
        let log = offscreen.a11y_log();
        assert!(!log.is_empty(), "accessibility updates emitted");
        let a11y_nodes: Vec<(Option<String>, String, Option<String>, bool, bool)> = log
            .iter()
            .flat_map(|update| update.nodes.iter())
            .map(|(_, node)| {
                (
                    node.label().map(str::to_owned),
                    format!("{:?}", node.role()),
                    node.toggled().map(|t| format!("{t:?}")),
                    node.is_disabled(),
                    node.is_busy(),
                )
            })
            .collect();
        assert!(
            a11y_nodes.iter().any(|(label, role, toggled, _, _)| {
                label.as_deref() == Some("Run") && role == "Button" && toggled.is_none()
            }),
            "expected Run push button with toggled == None in {a11y_nodes:?}"
        );
        assert!(
            a11y_nodes.iter().any(|(label, role, toggled, _, _)| {
                label.as_deref() == Some("Menu") && role == "Button" && toggled.is_none()
            }),
            "expected ApplicationMenuButton push button with toggled == None in {a11y_nodes:?}"
        );
        assert!(
            a11y_nodes.iter().any(|(label, role, _, disabled, busy)| {
                label.as_deref() == Some("Saving") && role == "Button" && *disabled && *busy
            }),
            "expected Saving loading button to expose disabled+busy in {a11y_nodes:?}"
        );
        assert!(
            a11y_nodes.iter().any(|(label, role, toggled, _, _)| {
                label.as_deref() == Some("Toggle pin")
                    && role == "Button"
                    && toggled.as_deref() == Some("True")
            }),
            "expected Toggle pin to set toggled == True in {a11y_nodes:?}"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_title("ui-controls-button-test")
        .with_size(480.0, 320.0)
        .with_renderer(Box::new(|_surface: &Arc<dyn Surface>, target| {
            let mut renderer = HeadlessSink::default();
            zgui::render::Renderer::configure(&mut renderer, target);
            Ok::<_, AppError>(Box::new(renderer) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let push_ref = NodeRef::new();
            let loading_ref = NodeRef::new();
            let icon_ref = NodeRef::new();
            *push_slot_view.borrow_mut() = Some(push_ref);
            *loading_slot_view.borrow_mut() = Some(loading_ref);
            *icon_slot_view.borrow_mut() = Some(icon_ref);
            let on_push_clicks = Rc::clone(&push_clicks_view);
            let on_loading_clicks = Rc::clone(&loading_clicks_view);

            view! {
                KeytipHost {
                    column(style:align-items = "flex-start") {
                        Button(
                            node_ref = push_ref,
                            shortcut = Shortcut::parse("Ctrl+R").expect("Ctrl+R"),
                            on:click = move |_| on_push_clicks.set(on_push_clicks.get() + 1),
                        ) { "Run" }
                        Button(
                            node_ref = loading_ref,
                            loading = true,
                            on:click = move |_| on_loading_clicks.set(on_loading_clicks.get() + 1),
                        ) { "Saving" }
                        IconButton(
                            node_ref = icon_ref,
                            icon = IconName::Pin,
                            label = "Toggle pin",
                            toggled = true,
                        )
                        ApplicationMenuButton(label = "Menu")
                    }
                }
            }
        })
        .expect("headless button harness ran");
}

#[test]
fn headless_button_a11y_keyboard_shortcuts_react_to_disabled_loading_and_enabled_signals() {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;
    use std::sync::Arc;

    use zgui::platform::{AppHandler, PlatformError, Surface};
    use zgui::reactive::flush;
    use zgui::runtime::AppError;
    use zgui_platform_headless::{Harness, OffscreenSurface};

    #[derive(Debug, Default)]
    struct HeadlessSink {
        atlas: zgui::atlas::MemorySink,
        target: Option<zgui::render::RenderTarget>,
    }

    impl zgui::render::Renderer for HeadlessSink {
        fn capabilities(&self) -> zgui::render::RenderCapabilities {
            zgui::render::RenderCapabilities::MINIMAL
        }
        fn configure(&mut self, target: zgui::render::RenderTarget) {
            self.target = Some(target);
        }
        fn target(&self) -> Option<zgui::render::RenderTarget> {
            self.target
        }
        fn register_external(
            &mut self,
            _texture: zgui::render::ExternalTexture,
        ) -> zgui::render::TextureHandle {
            zgui::render::TextureHandle(0)
        }
        fn release_external(&mut self, _handle: zgui::render::TextureHandle) {}
        fn memory(&self) -> zgui::render::MemoryReport {
            zgui::render::MemoryReport::default()
        }
        fn draw(
            &mut self,
            _scene: &zgui::scene::Scene,
            _damage: &zgui::bits::DamageSet,
        ) -> zgui::render::FrameOutcome {
            zgui::render::FrameOutcome::Presented(zgui::render::FrameStats::default())
        }
        fn texture_sink(&mut self) -> &mut dyn zgui::atlas::TextureSink {
            &mut self.atlas
        }
    }

    fn shortcut_for_label(surface: &OffscreenSurface, label: &str) -> Option<String> {
        let mut nodes = HashMap::new();
        for update in surface.a11y_log() {
            for (id, node) in update.nodes {
                nodes.insert(id, node);
            }
        }
        nodes.values().find_map(|node| {
            (node.role() == Role::Button && node.label() == Some(label))
                .then(|| node.keyboard_shortcut().map(str::to_owned))
                .flatten()
        })
    }

    let btn_loading_slot: Rc<RefCell<Option<RwSignal<bool, LocalStorage>>>> =
        Rc::new(RefCell::new(None));
    let icon_disabled_slot: Rc<RefCell<Option<RwSignal<bool, LocalStorage>>>> =
        Rc::new(RefCell::new(None));
    let menu_enabled_slot: Rc<RefCell<Option<RwSignal<bool, LocalStorage>>>> =
        Rc::new(RefCell::new(None));

    let btn_loading_view = Rc::clone(&btn_loading_slot);
    let icon_disabled_view = Rc::clone(&icon_disabled_slot);
    let menu_enabled_view = Rc::clone(&menu_enabled_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.pump();
        let offscreen = harness.platform().offscreens()[0].clone();
        offscreen.set_a11y_listener(true);
        harness.settle(4);

        let btn_loading = btn_loading_slot.borrow().expect("btn loading signal");
        let icon_disabled = icon_disabled_slot.borrow().expect("icon disabled signal");
        let menu_enabled = menu_enabled_slot.borrow().expect("menu enabled signal");

        // Initial state: Button and IconButton advertise shortcuts; ApplicationMenuButton starts disabled.
        assert_eq!(
            shortcut_for_label(&offscreen, "Save").as_deref(),
            Some("Ctrl+S")
        );
        assert_eq!(
            shortcut_for_label(&offscreen, "Reload").as_deref(),
            Some("Ctrl+R")
        );
        assert_eq!(shortcut_for_label(&offscreen, "Main menu"), None);

        // Flip loading/disabled/shortcut_enabled dynamically.
        btn_loading.set(true);
        icon_disabled.set(true);
        menu_enabled.set(true);
        flush();
        harness.settle(4);

        assert_eq!(
            shortcut_for_label(&offscreen, "Save"),
            None,
            "loading Button must clear accessible keyboard shortcut"
        );
        assert_eq!(
            shortcut_for_label(&offscreen, "Reload"),
            None,
            "disabled IconButton must clear accessible keyboard shortcut"
        );
        assert_eq!(
            shortcut_for_label(&offscreen, "Main menu").as_deref(),
            Some("Alt+M"),
            "ApplicationMenuButton must advertise shortcut once shortcut_enabled becomes true"
        );

        // Restore Button and IconButton, disable ApplicationMenuButton shortcut again.
        btn_loading.set(false);
        icon_disabled.set(false);
        menu_enabled.set(false);
        flush();
        harness.settle(4);

        assert_eq!(
            shortcut_for_label(&offscreen, "Save").as_deref(),
            Some("Ctrl+S")
        );
        assert_eq!(
            shortcut_for_label(&offscreen, "Reload").as_deref(),
            Some("Ctrl+R")
        );
        assert_eq!(shortcut_for_label(&offscreen, "Main menu"), None);

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_title("ui-controls-button-a11y-shortcuts")
        .with_size(400.0, 240.0)
        .with_renderer(Box::new(|_surface: &Arc<dyn Surface>, target| {
            let mut renderer = HeadlessSink::default();
            zgui::render::Renderer::configure(&mut renderer, target);
            Ok::<_, AppError>(Box::new(renderer) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let btn_loading = RwSignal::new_local(false);
            let icon_disabled = RwSignal::new_local(false);
            let menu_enabled = RwSignal::new_local(false);
            *btn_loading_view.borrow_mut() = Some(btn_loading);
            *icon_disabled_view.borrow_mut() = Some(icon_disabled);
            *menu_enabled_view.borrow_mut() = Some(menu_enabled);

            view! {
                column {
                    Button(
                        loading = btn_loading,
                        shortcut = Shortcut::parse("Ctrl+S").expect("Ctrl+S"),
                    ) { "Save" }
                    IconButton(
                        icon = IconName::RefreshCw,
                        label = "Reload",
                        disabled = icon_disabled,
                        shortcut = Shortcut::parse("Ctrl+R").expect("Ctrl+R"),
                    )
                    ApplicationMenuButton(
                        label = "Main menu",
                        shortcut = Shortcut::parse("Alt+M").expect("Alt+M"),
                        shortcut_enabled = menu_enabled,
                    )
                }
            }
        })
        .expect("headless button reactive a11y shortcut test ran");
}
