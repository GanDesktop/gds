//! Delayed hover preview card over `zgui_ui::HoverCard` with GDS panel tokens and transient registration.

use core::time::Duration;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, UnsyncCallback};
use zgui::view::current_host;
use zgui::{component, include_css, view};
use zgui_ui::overlay::HoverIntent;
use zgui_ui::{
    HoverCardContentProps as ZuiHoverCardContentProps, HoverCardProps as ZuiHoverCardProps,
    HoverCardStyle, HoverCardTriggerProps as ZuiHoverCardTriggerProps, OverlayStyle,
};
use zgui_ui_primitives::{Align, Binding, Placement, Side};

use crate::app::ui::register_transient_overlay;

const ZUI_OVERLAY_SHEET: &str = "zui-overlay";
const ZUI_HOVER_CARD_SHEET: &str = "zui-hover-card";
const HOVER_CARD_SHEET: &str = "gds-ui-hover-card";
const HOVER_CARD_CSS: &str = include_css!("hover_card.css");

fn install_hover_card_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(ZUI_OVERLAY_SHEET, OverlayStyle::CSS);
        zgui::view::install_stylesheet(ZUI_HOVER_CARD_SHEET, HoverCardStyle::CSS);
        zgui::view::install_stylesheet(HOVER_CARD_SHEET, HOVER_CARD_CSS);
    }
}

/// Root container pairing a [`HoverCardTrigger`] with a delayed preview [`HoverCardContent`].
#[component]
pub fn HoverCard(
    #[prop(into, optional)] open: Binding<bool>,
    #[prop(default = false)] default_open: bool,
    #[prop(optional)] on_open_change: Option<UnsyncCallback<bool>>,
    #[prop(default = Duration::from_millis(320))] delay: Duration,
    #[prop(default = Duration::from_millis(200))] close_delay: Duration,
    children: Children,
) -> impl IntoView {
    install_hover_card_stylesheet();
    view! {
        ZuiHoverCard(
            open = open,
            default_open = default_open,
            on_open_change = on_open_change,
            delay = delay,
            close_delay = close_delay,
        ) {
            {children.into_view_once()}
        }
    }
}

/// Interactive element whose hover/focus opens the enclosing [`HoverCard`].
#[component]
pub fn HoverCardTrigger(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_hover_card_stylesheet();
    if let Some(intent) = HoverIntent::current() {
        register_transient_overlay(intent.state());
    }
    view! {
        ZuiHoverCardTrigger(class = "gds-hover-card__trigger", class = class, {..attrs}) {
            {children.into_view_once()}
        }
    }
}

/// Elevated GDS preview surface displayed beside [`HoverCardTrigger`].
#[component]
pub fn HoverCardContent(
    #[prop(into, default = Signal::stored_local(Placement::new(Side::Bottom, Align::Start)))]
    placement: Signal<Placement, LocalStorage>,
    #[prop(default = 6.0)] offset: f32,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: ChildrenFn,
) -> impl IntoView {
    install_hover_card_stylesheet();
    view! {
        ZuiHoverCardContent(
            placement = placement,
            offset = offset,
            class = "gds-hover-card__content",
            class = class,
            {..attrs}
        ) {
            {children.view()}
        }
    }
}
