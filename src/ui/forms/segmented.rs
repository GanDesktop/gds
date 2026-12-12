//! Calm segmented radio switcher (`Role::RadioGroup`) aligned to GDS toolbar (`32px`) and standard
//! (`36px`) control heights.

use std::rc::Rc;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal};
use zgui::view::{AttrName, current_host, events};
use zgui::vocab::{Key, NamedKey, Role};
use zgui::{component, include_css, view};

use crate::ui::icon::{IconName, IconProps};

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
    pub badge: Option<String>,
    pub icon: Option<IconName>,
}

impl SegmentedOption {
    #[must_use]
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            badge: None,
            icon: None,
        }
    }

    #[must_use]
    pub fn badge(mut self, badge: impl Into<String>) -> Self {
        self.badge = Some(badge.into());
        self
    }

    #[must_use]
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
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
    on_select: Rc<UnsyncCallback<String>>,
) -> AnyView {
    let active = Signal::derive_local(move || {
        let current = value.get();
        options.with(|items| items.get(index).is_some_and(|item| item.value == current))
    });
    let item_a11y = A11yBinding::new(Role::RadioButton)
        .label(move || {
            options.with(|items| {
                items
                    .get(index)
                    .map(|item| item.label.clone())
                    .unwrap_or_default()
            })
        })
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
        .attribute(AttrName::new("tabindex"), move || {
            Some(if active.get() { "0" } else { "-1" }.to_owned())
        })
        .a11y_from(item_a11y);
    let item_icon = Signal::derive_local(move || {
        options.with(|items| items.get(index).and_then(|item| item.icon))
    });
    let item_badge = Signal::derive_local(move || {
        options.with(|items| items.get(index).and_then(|item| item.badge.clone()))
    });
    AnyView::new(view! {
        control(
            class = "gds-segmented__item",
            {..item_attrs},
            on:click = move |ev: &mut EventCx<'_, events::Click>| {
                ev.stop_propagation();
                if let Some(val) = options.with_untracked(|items| {
                    items.get(index).map(|item| item.value.clone())
                }) {
                    on_select.run(val);
                }
            }
        ) {
            {move || item_icon.get().map(|icon| view! { Icon(name = icon, size = 14.0) }.into_view())}
            text {{move || {
                options.with(|items| {
                    items.get(index).map(|item| item.label.clone()).unwrap_or_default()
                })
            }}}
            {move || item_badge.get().map(|badge| view! {
                text(class = "gds-segmented__badge") {{badge}}
            }.into_view())}
        }
    })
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
                {render_segment_item(index, options, value, on_change.clone())}
            }
        }
    }
}
