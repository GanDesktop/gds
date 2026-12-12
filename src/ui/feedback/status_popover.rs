//! Unified `24px` footer status trigger paired with an upward-anchored opaque `--gds-panel`
//! popover (`360px` wide, `max-height: 420px`) registered as a transient overlay.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal};
use zgui::view::{AttrName, current_host, events};
use zgui::vocab::{Key, NamedKey, Role};
use zgui::{component, include_css, view};
use zgui_ui::PopoverContentProps;
use zgui_ui::overlay::OverlayState;
use zgui_ui_primitives::{Align, Binding, Placement, Side};

use crate::ui::dialog::register_transient_overlay;
use crate::ui::icon::{IconName, IconProps};
use crate::ui::spinner::SpinnerProps;
use crate::ui::tooltip::HintTooltipProps;

const STATUS_POPOVER_SHEET: &str = "gds-ui-footer-status-popover";

/// Visual state of the `24px` footer status trigger capsule.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FooterStatusTone {
    #[default]
    Idle,
    Active,
    Offline,
    Attention,
}

impl FooterStatusTone {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Active => "active",
            Self::Offline => "offline",
            Self::Attention => "attention",
        }
    }

    #[must_use]
    pub const fn icon(self) -> IconName {
        match self {
            Self::Idle | Self::Active => IconName::RefreshCw,
            Self::Offline => IconName::Unplug,
            Self::Attention => IconName::TriangleAlert,
        }
    }
}

const STATUS_POPOVER_CSS: &str = include_css!("status_popover.css");

fn install_status_popover_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(STATUS_POPOVER_SHEET, STATUS_POPOVER_CSS);
    }
}

/// Renders a canonical `24px` footer status capsule with an upward-anchored `360px` popover.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn FooterStatusPopover(
    #[prop(into)] open: Binding<bool>,
    #[prop(into, default = Signal::stored_local(FooterStatusTone::Idle))] tone: Signal<
        FooterStatusTone,
        LocalStorage,
    >,
    #[prop(into)] label: Signal<String, LocalStorage>,
    #[prop(into, optional)] tooltip: Option<Signal<String, LocalStorage>>,
    #[prop(into, default = Signal::stored_local(None))] badge: Signal<Option<String>, LocalStorage>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: ChildrenFn,
) -> impl IntoView {
    install_status_popover_stylesheet();
    let children = StoredValue::new_local(children);
    let anchor = NodeRef::new();
    let overlay = OverlayState::new(open, false, None)
        .anchored_to(anchor)
        .provide();
    register_transient_overlay(overlay);

    let tip = tooltip.unwrap_or(label);
    let trigger_a11y = A11yBinding::new(Role::Button)
        .label(move || label.get())
        .expanded(move || open.get().unwrap_or(false));
    let trigger_attrs = Attrs::new()
        .attribute(AttrName::new("data-tone"), move || {
            Some(tone.get().as_str().to_owned())
        })
        .attribute(AttrName::new("data-open"), move || {
            open.get().unwrap_or(false).then(|| "true".to_owned())
        })
        .a11y_from(trigger_a11y);

    view! {
        box(class = "gds-footer-status-anchor") {
            HintTooltip(text = tip) {
                control(
                    node_ref = anchor,
                    class = "gds-footer-status-trigger",
                    tabindex = Focus::Sequential,
                    {..trigger_attrs},
                    class = class,
                    {..attrs},
                    on:click = move |ev: &mut EventCx<'_, events::Click>| {
                        ev.stop_propagation();
                        open.write(!open.get_untracked().unwrap_or(false));
                    },
                    on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                        if matches!(ev.key, Key::Named(NamedKey::Enter | NamedKey::Space)) {
                            ev.prevent_default();
                            ev.stop_propagation();
                            open.write(!open.get_untracked().unwrap_or(false));
                        }
                    }
                ) {
                    {move || match tone.get() {
                        FooterStatusTone::Active => AnyView::new(view! { Spinner(size = 14.0) }),
                        other => AnyView::new(view! { Icon(name = other.icon(), size = 14.0) }),
                    }}
                    text {{move || label.get()}}
                    {move || badge.get().map(|text_val| view! {
                        text(class = "gds-footer-status-trigger__badge") {{text_val}}
                    }.into_view())}
                }
            }
            PopoverContent(
                placement = Placement::new(Side::Top, Align::End),
                class = "gds-footer-status-popover",
            ) {
                {children.with_value(ChildrenFn::view)}
            }
        }
    }
}
