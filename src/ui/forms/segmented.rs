//! Calm segmented radio switcher (`Role::RadioGroup`) aligned to GDS toolbar (`32px`) and standard
//! (`36px`) control heights.

use std::rc::Rc;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal};
use zgui::view::{AttrName, ShowProps, current_host, events};
use zgui::vocab::{Key, NamedKey, PointerButton, Role};
use zgui::{component, include_css, view};

use crate::ui::icon::{IconName, IconProps};
use crate::ui::shortcut::{Shortcut, wrap_shortcut_tooltip};

const SEGMENTED_SHEET: &str = "gds-ui-segmented";

/// Control height tier for [`SegmentedControl`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SegmentedSize {
    /// `32px` height — aligns flush inside the `48px` top toolbar and compact bars.
    #[default]
    Sm,
    /// `36px` height — aligns with standard GDS buttons and inputs.
    Md,
}

impl SegmentedSize {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sm => "sm",
            Self::Md => "md",
        }
    }
}

/// One selectable option in a [`SegmentedControl`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SegmentedOption {
    pub value: String,
    pub label: String,
    pub a11y_label: Option<String>,
    pub badge: Option<String>,
    pub badge_muted: bool,
    pub icon: Option<IconName>,
    pub icon_only: bool,
    pub shortcut: Option<Shortcut>,
}

impl SegmentedOption {
    #[must_use]
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            a11y_label: None,
            badge: None,
            badge_muted: false,
            icon: None,
            icon_only: false,
            shortcut: None,
        }
    }

    /// Override the accessible label announced for this segment while keeping [`Self::label`] visible.
    #[must_use]
    pub fn a11y_label(mut self, label: impl Into<String>) -> Self {
        self.a11y_label = Some(label.into());
        self
    }

    #[must_use]
    pub fn badge(mut self, badge: impl Into<String>) -> Self {
        self.badge = Some(badge.into());
        self.badge_muted = false;
        self
    }

    /// Show a muted placeholder in the badge slot (no pill background) to preserve stable item width.
    #[must_use]
    pub fn badge_muted(mut self, badge: impl Into<String>) -> Self {
        self.badge = Some(badge.into());
        self.badge_muted = true;
        self
    }

    #[must_use]
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Hide the visible text label while keeping [`Self::label`] for accessibility and tooltips.
    #[must_use]
    pub const fn icon_only(mut self) -> Self {
        self.icon_only = true;
        self
    }

    /// Attach a keyboard shortcut badge to the item's hover/focus tooltip.
    #[must_use]
    pub fn shortcut(mut self, shortcut: Shortcut) -> Self {
        self.shortcut = Some(shortcut);
        self
    }
}

const SEGMENTED_CSS: &str = include_css!("segmented.css");

fn install_segmented_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(SEGMENTED_SHEET, SEGMENTED_CSS);
    }
}

fn render_segment_item(
    index: usize,
    options: Signal<Vec<SegmentedOption>, LocalStorage>,
    value: Signal<String, LocalStorage>,
    preserve_focus: bool,
    on_select: Rc<UnsyncCallback<String>>,
) -> AnyView {
    let active = Signal::derive_local(move || {
        let current = value.get();
        options.with(|items| items.get(index).is_some_and(|item| item.value == current))
    });
    let label_sig = Signal::derive_local(move || {
        options.with(|items| {
            items
                .get(index)
                .map(|item| item.label.clone())
                .unwrap_or_default()
        })
    });
    let icon_only_sig = Signal::derive_local(move || {
        options.with(|items| items.get(index).is_some_and(|item| item.icon_only))
    });
    let shortcut_sig = Signal::derive_local(move || {
        options.with(|items| items.get(index).and_then(|item| item.shortcut.clone()))
    });
    let has_tooltip = options.with_untracked(|items| {
        items
            .get(index)
            .is_some_and(|item| item.icon_only || item.shortcut.is_some())
    });
    let a11y_label_sig = Signal::derive_local(move || {
        options.with(|items| {
            items
                .get(index)
                .map(|item| {
                    item.a11y_label
                        .clone()
                        .unwrap_or_else(|| item.label.clone())
                })
                .unwrap_or_default()
        })
    });
    let item_a11y = A11yBinding::new(Role::RadioButton)
        .label(move || a11y_label_sig.get())
        .toggled(move || {
            if active.get() {
                zgui::vocab::Toggled::True
            } else {
                zgui::vocab::Toggled::False
            }
        });
    let item_attrs = Attrs::new()
        .attribute(AttrName::new("data-active"), move || {
            active.get().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-icon-only"), move || {
            icon_only_sig.get().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("tabindex"), move || {
            Some(if active.get() { "0" } else { "-1" }.to_owned())
        })
        .a11y_from(item_a11y);
    let item_icon = Signal::derive_local(move || {
        options.with(|items| items.get(index).and_then(|item| item.icon))
    });
    let has_badge = Signal::derive_local(move || {
        options.with(|items| {
            items
                .get(index)
                .and_then(|item| item.badge.as_deref())
                .is_some_and(|badge| !badge.is_empty())
        })
    });
    let badge_text = Signal::derive_local(move || {
        options.with(|items| {
            items
                .get(index)
                .and_then(|item| item.badge.clone())
                .unwrap_or_default()
        })
    });
    let badge_muted = Signal::derive_local(move || {
        options.with(|items| items.get(index).is_some_and(|item| item.badge_muted))
    });
    let button = AnyView::new(view! {
        control(
            class = "gds-segmented__item",
            {..item_attrs},
            on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                if preserve_focus && ev.button == Some(PointerButton::Primary) {
                    ev.prevent_default();
                }
            },
            on:click = move |ev: &mut EventCx<'_, events::Click>| {
                ev.stop_propagation();
                if let Some(val) = options.with_untracked(|items| {
                    items.get(index).map(|item| item.value.clone())
                }) {
                    on_select.run(val);
                }
            }
        ) {
            {move || item_icon.get().map(|icon| view! { Icon(name = icon, size = 15.0) }.into_view())}
            Show(when = move || !icon_only_sig.get()) {
                text {{move || label_sig.get()}}
            }
            Show(when = move || has_badge.get()) {
                box(
                    class = "gds-segmented__badge",
                    attr:data-muted = move || badge_muted.get().then(|| "true".to_owned()),
                ) {
                    text(class = "gds-segmented__badge-text") {{move || badge_text.get()}}
                }
            }
        }
    });
    if has_tooltip {
        wrap_shortcut_tooltip(button, Some(label_sig), shortcut_sig)
    } else {
        button
    }
}

/// Renders a calm horizontal segmented switcher with roving keyboard navigation (`←`/`→`/`Home`/`End`).
#[allow(clippy::too_many_arguments)]
#[component]
pub fn SegmentedControl(
    #[prop(into)] options: Signal<Vec<SegmentedOption>, LocalStorage>,
    #[prop(into)] value: Signal<String, LocalStorage>,
    on_change: UnsyncCallback<String>,
    #[prop(into, default = Signal::stored_local(SegmentedSize::Sm))] size: Signal<
        SegmentedSize,
        LocalStorage,
    >,
    #[prop(default = false)] preserve_focus: bool,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_segmented_stylesheet();
    let on_change = Rc::new(on_change);
    let count = Signal::derive_local(move || options.with(Vec::len));
    let group_a11y = A11yBinding::new(Role::RadioGroup).step(move |a11y| match label {
        Some(text) => a11y.label(text.get()),
        None => a11y,
    });
    let own = Attrs::new()
        .attribute(AttrName::new("data-size"), move || {
            Some(size.get().as_str().to_owned())
        })
        .a11y_from(group_a11y);

    let on_key_change = on_change.clone();
    view! {
        row(
            class = "gds-segmented",
            {..own},
            class = class,
            {..attrs},
            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                let items = options.get_untracked();
                if items.is_empty() {
                    return;
                }
                let current = value.get_untracked();
                let current_idx = items.iter().position(|item| item.value == current).unwrap_or(0);
                let next_idx = match ev.key {
                    Key::Named(NamedKey::ArrowRight) => Some((current_idx + 1) % items.len()),
                    Key::Named(NamedKey::ArrowLeft) => {
                        Some((current_idx + items.len() - 1) % items.len())
                    }
                    Key::Named(NamedKey::Home) => Some(0),
                    Key::Named(NamedKey::End) => Some(items.len() - 1),
                    _ => None,
                };
                if let Some(idx) = next_idx {
                    ev.prevent_default();
                    ev.stop_propagation();
                    on_key_change.run(items[idx].value.clone());
                }
            }
        ) {
            for index in move || 0..count.get(), key = |index: &usize| *index {
                {render_segment_item(index, options, value, preserve_focus, on_change.clone())}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::Duration;

    use zgui::atlas::{MemorySink, TextureSink};
    use zgui::bits::DamageSet;
    use zgui::platform::{AppHandler, PlatformError, Surface, SurfaceEvent};
    use zgui::prelude::*;
    use zgui::reactive::RwSignal;
    use zgui::render::{
        ExternalTexture, FrameOutcome, FrameStats, MemoryReport, RenderCapabilities, RenderTarget,
        Renderer, TextureHandle,
    };
    use zgui::scene::Scene;
    use zgui::view;
    use zgui_platform_headless::Harness;

    use super::{SegmentedControlProps, SegmentedOption, SegmentedSize};
    use crate::app::Gds;
    use crate::ui::icon::IconName;

    struct CaptureRenderer {
        atlas: MemorySink,
        target: Option<RenderTarget>,
        on_scene: Rc<dyn Fn(&Scene)>,
    }

    impl Renderer for CaptureRenderer {
        fn capabilities(&self) -> RenderCapabilities {
            RenderCapabilities::MINIMAL
        }
        fn configure(&mut self, target: RenderTarget) {
            self.target = Some(target);
        }
        fn target(&self) -> Option<RenderTarget> {
            self.target
        }
        fn register_external(&mut self, _: ExternalTexture) -> TextureHandle {
            TextureHandle(0)
        }
        fn release_external(&mut self, _: TextureHandle) {}
        fn memory(&self) -> MemoryReport {
            MemoryReport::default()
        }
        fn draw(&mut self, scene: &Scene, _: &DamageSet) -> FrameOutcome {
            (self.on_scene)(scene);
            FrameOutcome::Presented(FrameStats::default())
        }
        fn texture_sink(&mut self) -> &mut dyn TextureSink {
            &mut self.atlas
        }
    }

    #[test]
    fn inactive_icon_only_badge_retains_glyphs_after_scope_switch() {
        let supervisor = crate::service::task_manager::Supervisor::new(false).expect("supervisor");
        let scope = supervisor.scope();
        let last_scene: Rc<RefCell<(Vec<[f32; 4]>, Vec<[f32; 4]>)>> =
            Rc::new(RefCell::new((Vec::new(), Vec::new())));
        let last_scene_cb = Rc::clone(&last_scene);
        let value_sig_slot: Rc<RefCell<Option<RwSignal<String, LocalStorage>>>> =
            Rc::new(RefCell::new(None));
        let value_sig_view = Rc::clone(&value_sig_slot);
        let opts_sig_slot: Rc<RefCell<Option<RwSignal<Vec<SegmentedOption>, LocalStorage>>>> =
            Rc::new(RefCell::new(None));
        let opts_sig_view = Rc::clone(&opts_sig_slot);

        let renderer_factory = Box::new(move |_: &Arc<dyn Surface>, target: RenderTarget| {
            let on_scene = Rc::clone(&last_scene_cb);
            let mut r = CaptureRenderer {
                atlas: MemorySink::default(),
                target: None,
                on_scene: Rc::new(move |scene: &Scene| {
                    let mono: Vec<_> = scene
                        .primitives
                        .mono_sprites
                        .iter()
                        .map(|s| s.bounds)
                        .collect();
                    let quads: Vec<_> = scene.primitives.quads.iter().map(|q| q.bounds).collect();
                    *on_scene.borrow_mut() = (mono, quads);
                }),
            };
            r.configure(target);
            Ok(Box::new(r) as Box<dyn Renderer>)
        });

        let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
            let mut harness = Harness::new(handler);
            harness.deliver_to_first(SurfaceEvent::Resized(zgui::geom::Size::new(
                zgui::geom::DevicePx(400.0),
                zgui::geom::DevicePx(200.0),
            )));
            harness.settle(8);
            value_sig_slot
                .borrow()
                .expect("value sig")
                .set("recursive".to_owned());
            for matched in [10, 45, 93] {
                opts_sig_slot.borrow().expect("opts sig").set(vec![
                    SegmentedOption::new("current", "This folder only")
                        .icon(IconName::Folder)
                        .icon_only()
                        .badge("0"),
                    SegmentedOption::new("recursive", "Include subfolders")
                        .icon(IconName::FolderTree)
                        .icon_only()
                        .badge(matched.to_string()),
                ]);
                harness.advance(Duration::from_millis(40));
                harness.pump();
            }
            for _ in 0..8 {
                harness.advance(Duration::from_millis(30));
                harness.pump();
            }
            let (mono, quads) = last_scene.borrow().clone();
            let mut badge_quads: Vec<[f32; 4]> = quads
                .into_iter()
                .filter(|q| (q[3] - 16.0).abs() < 1.0 && q[2] >= 16.0 && q[2] <= 40.0)
                .collect();
            badge_quads.sort_by(|a, b| a[0].total_cmp(&b[0]));
            assert_eq!(
                badge_quads.len(),
                2,
                "expected two badge quads, got {badge_quads:?}"
            );
            let left_badge = badge_quads[0];
            let right_badge = badge_quads[1];
            let inside = |g: &[f32; 4], b: [f32; 4]| {
                g[0] >= b[0] - 1.0
                    && g[0] + g[2] <= b[0] + b[2] + 1.0
                    && g[1] >= b[1] - 1.0
                    && g[1] + g[3] <= b[1] + b[3] + 1.0
            };
            let left_glyphs: Vec<_> = mono.iter().filter(|g| inside(g, left_badge)).collect();
            let right_glyphs: Vec<_> = mono.iter().filter(|g| inside(g, right_badge)).collect();
            assert!(
                !left_glyphs.is_empty(),
                "left inactive badge must retain its '0' glyph after transition; left_badge={left_badge:?}, mono={mono:?}"
            );
            assert!(
                right_glyphs.len() >= 2,
                "right active badge must render '93' glyphs; right_badge={right_badge:?}, mono={mono:?}"
            );
            harness.shut_down();
            Ok(())
        };

        zgui::app()
            .with_renderer(renderer_factory)
            .with_size(400.0, 200.0)
            .run_on(driver, move || {
                let app = Gds::install(scope.clone());
                let _ = app.appearance().install_window_sheet();
                let value = RwSignal::new_local("current".to_owned());
                let options = RwSignal::new_local(vec![
                    SegmentedOption::new("current", "This folder only")
                        .icon(IconName::Folder)
                        .icon_only()
                        .badge("0"),
                    SegmentedOption::new("recursive", "Include subfolders")
                        .icon(IconName::FolderTree)
                        .icon_only(),
                ]);
                *value_sig_view.borrow_mut() = Some(value);
                *opts_sig_view.borrow_mut() = Some(options);
                AnyView::new(view! {
                    box(style:padding = "16px") {
                        SegmentedControl(
                            options = options,
                            value = value,
                            size = SegmentedSize::Sm,
                            preserve_focus = true,
                            on_change = UnsyncCallback::new(move |next| value.set(next)),
                        )
                    }
                })
            })
            .expect("segmented badge test");
    }
}
