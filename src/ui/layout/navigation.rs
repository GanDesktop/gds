//! Navigation list items and hover/corner action slots.

mod action;

pub use action::{
    CornerAction, CornerActionProps, CornerButton, CornerButtonProps, HoverAction, HoverActionProps,
};

use std::cell::Cell;
use std::rc::Rc;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, UnsyncCallback, provide_local_context, use_local_context};
use zgui::view::CustomPropertyName;
use zgui::vocab::PointerButton;
use zgui::{component, include_css, view};

use crate::appearance::tokens::{COLLAPSED_SIDEBAR_WIDTH, ICON_BUTTON_SIZE};
use crate::ui::sidebar::{SidebarContext, SidebarPresentation};
use crate::ui::support::slot_component;
use crate::ui::tooltip::HintTooltipProps;

const ITEM_GAP: f32 = 8.0;

#[derive(Clone, Copy)]
pub(crate) struct NavItemContext {
    pub(crate) trailing_reserve: f32,
}

impl NavItemContext {
    pub(crate) fn current() -> Option<Self> {
        zgui::reactive::is_ui_thread()
            .then(use_local_context::<Self>)
            .flatten()
    }
}

const NAVIGATION_SHEET: &str = "gds-ui-navigation";

const NAVIGATION_CSS: &str = include_css!("navigation.css");

pub(super) fn install_navigation_stylesheets() {
    crate::ui::styles::install_ui_stylesheets();
    zgui::view::install_stylesheet(NAVIGATION_SHEET, NAVIGATION_CSS);
}

/// Interactive borderless navigation pill supporting continuous `SidebarPresentation` width
/// interpolation (`x = 28px` dead-center collapsed rail alignment and stable `36px`/`44px` row
/// heights), trailing overlay actions, shortcuts, tooltips, and middle-click handling.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn NavItem(
    #[prop(into, default = Signal::stored_local(false))] selected: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] drop_target: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, optional)] presentation: Option<Signal<SidebarPresentation, LocalStorage>>,
    #[prop(optional)] icon: Option<AnyView>,
    #[prop(optional)] label: Option<AnyView>,
    #[prop(optional)] details: Option<AnyView>,
    #[prop(optional)] trailing: Option<AnyView>,
    #[prop(optional)] reserve_trailing_keytip: Option<f32>,
    #[prop(into, optional)] tooltip: Option<Signal<String, LocalStorage>>,
    #[prop(default = true)] tooltip_enabled: bool,
    #[prop(optional)] on_click: Option<UnsyncCallback<()>>,
    #[prop(optional)] on_middle_click: Option<UnsyncCallback<()>>,
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    install_navigation_stylesheets();

    let sidebar_ctx = SidebarContext::current();
    let in_sidebar = sidebar_ctx.is_some();
    let effective_presentation = presentation
        .or_else(|| sidebar_ctx.map(|ctx| ctx.presentation))
        .unwrap_or_else(|| Signal::stored_local(SidebarPresentation::default()));

    let has_trailing = trailing.is_some();
    let trailing_reserve = (if has_trailing { ICON_BUTTON_SIZE } else { 0.0 })
        + reserve_trailing_keytip.unwrap_or(0.0);

    provide_local_context(NavItemContext { trailing_reserve });

    let standalone_attrs = if in_sidebar {
        Attrs::new()
    } else {
        SidebarPresentation::attrs(effective_presentation, COLLAPSED_SIDEBAR_WIDTH, ITEM_GAP)
    };
    let resolved_ref = node_ref.unwrap_or_default();

    let middle_armed = Rc::new(Cell::new(false));
    let middle_down = Rc::clone(&middle_armed);
    let middle_up = Rc::clone(&middle_armed);
    let middle_leave = Rc::clone(&middle_armed);

    let structured_body = if icon.is_some() || label.is_some() || details.is_some() {
        let label_view = label.map(|lbl| AnyView::new(view! { NavItemLabel {{lbl}} }));
        let details_view = details.map(|det| AnyView::new(view! { NavItemDetails {{det}} }));
        Some(AnyView::new(view! {
            NavItemContent {
                NavItemHeader {
                    {icon}
                    {label_view}
                }
                {details_view}
            }
        }))
    } else {
        None
    };

    let trailing_overlay = trailing.map(|trail| {
        AnyView::new(view! {
            NavItemActions {{trail}}
        })
    });

    let row_view = AnyView::new(view! {
        row(
            class = "gds-nav-item",
            node_ref = resolved_ref,
            tabindex = Focus::Sequential,
            {..standalone_attrs},
            attr:data-selected = move || selected.get().then(|| "true".to_owned()),
            attr:data-drop-target = move || drop_target.get().then(|| "true".to_owned()),
            attr:data-disabled = move || disabled.get().then(|| "true".to_owned()),
            a11y:role = Role::Button,
            a11y:selected = move || selected.get(),
            a11y:disabled = move || disabled.get(),
            on:pointer_down = move |ev: &mut zgui::view::EventCx<'_, zgui::view::events::PointerDown>| {
                if on_middle_click.is_some()
                    && !disabled.get_untracked()
                    && ev.button == Some(PointerButton::Middle)
                {
                    middle_down.set(true);
                    ev.stop_propagation();
                }
            },
            on:pointer_up = move |ev: &mut zgui::view::EventCx<'_, zgui::view::events::PointerUp>| {
                if middle_up.replace(false)
                    && !disabled.get_untracked()
                    && ev.button == Some(PointerButton::Middle)
                    && let Some(ref cb) = on_middle_click
                {
                    ev.stop_propagation();
                    cb.run(());
                }
            },
            on:pointer_leave = move |_| {
                middle_leave.set(false);
            },
            on:click = move |_| {
                if !disabled.get_untracked()
                    && let Some(ref cb) = on_click
                {
                    cb.run(());
                }
            },
            class = class,
            {..attrs}
        ) {
            {structured_body}
            {children.map(Children::into_view_once)}
            {trailing_overlay}
        }
    });

    if tooltip_enabled && let Some(tip_sig) = tooltip {
        AnyView::new(view! {
            HintTooltip(text = tip_sig) {
                {row_view}
            }
        })
    } else {
        row_view
    }
}

slot_component!(
    NavItemContent,
    column,
    "gds-nav-item__content",
    install_navigation_stylesheets
);
slot_component!(
    NavItemLabel,
    text,
    "gds-nav-item__label",
    install_navigation_stylesheets
);
slot_component!(
    NavItemDetails,
    text,
    "gds-nav-item__details",
    install_navigation_stylesheets
);

#[component]
pub fn NavItemHeader(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_navigation_stylesheets();
    let reserve_attrs = NavItemContext::current()
        .filter(|c| c.trailing_reserve > 0.0)
        .map_or_else(Attrs::new, |c| {
            Attrs::new().custom_property(
                CustomPropertyName::new("gds-nav-header-reserve"),
                format!("{:.2}px", c.trailing_reserve),
            )
        });
    view! {
        row(
            class = "gds-nav-item__header",
            {..reserve_attrs},
            class = class,
            {..attrs}
        ) {
            {children.into_view_once()}
        }
    }
}

#[component]
pub fn NavItemActions(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_navigation_stylesheets();
    let no_drag = zgui::prelude::try_use_window().map(|w| w.no_drag_handler());
    view! {
        row(
            class = "gds-nav-item__actions",
            class = class,
            on:pointer_down = move |ev: &mut zgui::view::EventCx<'_, zgui::view::events::PointerDown>| {
                ev.stop_propagation();
                if let Some(ref handler) = no_drag {
                    handler(ev);
                }
            },
            on:click = |ev: &mut zgui::view::EventCx<'_, zgui::view::events::Click>| {
                ev.stop_propagation();
            },
            {..attrs}
        ) {
            {children.into_view_once()}
        }
    }
}

#[cfg(test)]
mod tests;
