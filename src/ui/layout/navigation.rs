//! Navigation list items, pinned badges, and hover/corner action slots.

mod action;
mod actions;
mod content;
mod details;
mod header;
mod icon;
mod label;

pub use action::{
    CornerAction, CornerActionProps, CornerButton, CornerButtonProps, HoverAction,
    HoverActionProps, corner_action, corner_button, hover_action,
};
pub use actions::{NavItemActions, NavItemActionsProps};
pub use content::{NavItemContent, NavItemContentProps};
pub use details::{NavItemDetails, NavItemDetailsProps};
pub use header::{NavItemHeader, NavItemHeaderProps};
pub use icon::{PinnedIcon, PinnedIconProps, WithPin, WithPinProps, pinned_icon, with_pin};
pub use label::{NavItemLabel, NavItemLabelProps};

use std::cell::Cell;
use std::rc::Rc;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, UnsyncCallback, provide_local_context, use_local_context};
use zgui::view::{AttrName, CustomPropertyName};
use zgui::vocab::PointerButton;
use zgui::{component, css, view};

use crate::appearance::tokens::{
    COLLAPSED_SIDEBAR_WIDTH, ICON_BUTTON_SIZE, SIDEBAR_ICON_SIZE, SIDEBAR_PADDING,
};
use crate::ui::actions::Command;
use crate::ui::shortcut::{Shortcut, ShortcutHintProps};
use crate::ui::sidebar::{SidebarContext, SidebarPresentation};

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

const NAVIGATION_CSS: &str = css!(
    ".gds-nav-item {
        position: relative;
        flex-shrink: 0;
        width: 100%;
        max-width: 100%;
        min-width: 0px;
        min-height: var(--gds-sidebar-item-height, 36px);
        padding-left: var(--gds-nav-item-pad-left, 8px);
        padding-right: var(--gds-nav-item-pad-right, 8px);
        gap: var(--gds-nav-item-gap, 8px);
        box-sizing: border-box;
        overflow: hidden;
        border: none;
        border-radius: var(--gds-radius-control, 6px);
        user-select: none;
        --gds-nav-label-ink: var(--gds-foreground);
        transition:
            background-color var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, cubic-bezier(0, 0, 0.2, 1)),
            color var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, cubic-bezier(0, 0, 0.2, 1));
    }
    .gds-sidebar .gds-nav-item {
        --gds-nav-label-ink: var(--gds-sidebar-foreground);
    }
    .gds-nav-item[data-selected=\"true\"] {
        --gds-nav-label-ink: var(--gds-selection-foreground);
    }
    .gds-nav-item[data-compact=\"true\"] {
        min-height: 32px;
    }
    .gds-nav-item[data-disabled=\"true\"] {
        opacity: 0.5;
        pointer-events: none;
        cursor: default;
    }
    .gds-nav-item:active {
        background-color: var(--gds-pressed);
    }
    .gds-nav-item[data-selected=\"true\"]:hover,
    .gds-nav-item[data-selected=\"true\"]:active {
        background-color: var(--gds-selection);
        color: var(--gds-selection-foreground);
    }
    .gds-nav-item[data-drop-target=\"true\"] {
        background-color: var(--gds-drag-target);
        outline: 1px solid var(--gds-primary);
        outline-offset: -1px;
    }
    .gds-nav-item:focus:not(:focus-visible) {
        outline: none;
    }
    .gds-nav-item:focus-visible {
        outline: 1px solid var(--gds-primary);
        outline-offset: -1px;
    }
    .gds-nav-item__content {
        display: flex;
        flex-direction: column;
        flex: 1 1 0px;
        min-width: 0px;
        overflow: hidden;
        padding: 4px 0px;
        gap: 2px;
        box-sizing: border-box;
    }
    .gds-nav-item__header {
        display: flex;
        flex-direction: row;
        align-items: center;
        flex: 0 0 auto;
        min-width: 0px;
        height: 18px;
        min-height: 18px;
        overflow: hidden;
        gap: var(--gds-nav-item-gap, 8px);
        padding-right: calc(var(--gds-nav-header-reserve, 0px) * var(--gds-sidebar-progress, 1));
        box-sizing: border-box;
    }
    .gds-nav-item__label {
        display: block;
        flex: 0 0 auto;
        min-width: 0px;
        height: 18px;
        min-height: 18px;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        font-size: var(--gds-text-sm, 14px);
        line-height: 18px;
        color: color-mix(
            in srgb,
            var(--gds-nav-label-ink, var(--gds-foreground)) var(--gds-sidebar-label-pct, 100%),
            transparent
        );
    }
    .gds-nav-item > .gds-nav-item__label,
    .gds-nav-item__header > .gds-nav-item__label {
        flex: 1 1 0px;
    }
    .gds-nav-item__details {
        display: block;
        flex: 0 0 auto;
        min-width: 0px;
        height: 16px;
        min-height: 16px;
        line-height: 16px;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        font-size: var(--gds-text-xs, 12px);
        color: color-mix(
            in srgb,
            var(--gds-muted-foreground) var(--gds-sidebar-label-pct, 100%),
            transparent
        );
        box-sizing: border-box;
    }
    .gds-nav-item[data-selected=\"true\"] .gds-nav-item__details {
        color: color-mix(
            in srgb,
            var(--gds-selection-foreground) var(--gds-sidebar-selected-details-pct, 85%),
            transparent
        );
    }
    .gds-nav-item__actions {
        position: absolute;
        right: 0px;
        top: 2px;
        display: flex;
        flex-direction: row;
        align-items: center;
        flex-shrink: 0;
        gap: 2px;
        z-index: 1;
        opacity: var(--gds-sidebar-actions-opacity, 1);
        pointer-events: auto;
        visibility: visible;
    }
    .gds-sidebar:not([data-actions-visible=\"true\"]) .gds-nav-item__actions,
    .gds-nav-item[data-actions-visible=\"false\"] .gds-nav-item__actions {
        pointer-events: none;
        visibility: hidden;
    }
    .gds-hover-slot__status {
        display: flex;
        align-items: center;
        justify-content: center;
        width: 100%;
        height: 100%;
        transition: opacity var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, cubic-bezier(0, 0, 0.2, 1));
    }
    .gds-hover-slot__action {
        opacity: 0;
        pointer-events: none;
        transition: opacity var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, cubic-bezier(0, 0, 0.2, 1));
    }
    .gds-hover-slot[data-has-action=\"true\"]:hover .gds-hover-slot__action,
    .gds-hover-slot[data-has-action=\"true\"][data-revealed=\"true\"] .gds-hover-slot__action,
    .gds-nav-item:not([data-collapsed=\"true\"]):hover .gds-hover-slot[data-has-action=\"true\"] .gds-hover-slot__action,
    .gds-nav-item:not([data-collapsed=\"true\"]):focus-within .gds-hover-slot[data-has-action=\"true\"] .gds-hover-slot__action {
        opacity: 1;
        pointer-events: auto;
    }
    .gds-hover-slot:not([data-has-action=\"true\"]):hover .gds-hover-slot__status,
    .gds-hover-slot:not([data-has-action=\"true\"])[data-revealed=\"true\"] .gds-hover-slot__status,
    .gds-nav-item:not([data-collapsed=\"true\"]):hover .gds-hover-slot:not([data-has-action=\"true\"]) .gds-hover-slot__status {
        opacity: 1;
    }
    .gds-sidebar[data-collapsed=\"true\"] .gds-nav-item .gds-hover-slot,
    .gds-sidebar[data-collapsed=\"true\"] .gds-nav-item .gds-hover-slot .gds-hover-slot__action,
    .gds-nav-item[data-collapsed=\"true\"] .gds-hover-slot,
    .gds-nav-item[data-collapsed=\"true\"] .gds-hover-slot .gds-hover-slot__action {
        opacity: 0;
        pointer-events: none;
    }
    .gds-corner-action {
        position: absolute;
        top: 1px;
        right: 1px;
        opacity: 0;
        pointer-events: none;
        visibility: hidden;
        z-index: 2;
        transition: opacity var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, cubic-bezier(0, 0, 0.2, 1));
    }
    .gds-sidebar[data-collapsed=\"true\"] .gds-corner-action,
    .gds-nav-item[data-collapsed=\"true\"] .gds-corner-action {
        visibility: visible;
    }
    .gds-sidebar[data-collapsed=\"true\"] .gds-corner-action[data-revealed=\"true\"],
    .gds-sidebar[data-collapsed=\"true\"] .gds-nav-item:hover .gds-corner-action,
    .gds-sidebar[data-collapsed=\"true\"] .gds-nav-item:focus-within .gds-corner-action,
    .gds-nav-item[data-collapsed=\"true\"] .gds-corner-action[data-revealed=\"true\"],
    .gds-nav-item[data-collapsed=\"true\"]:hover .gds-corner-action,
    .gds-nav-item[data-collapsed=\"true\"]:focus-within .gds-corner-action {
        opacity: 1;
        pointer-events: auto;
        visibility: visible;
    }
    .gds-sidebar[data-expanded=\"true\"] .gds-corner-action,
    .gds-nav-item[data-expanded=\"true\"] .gds-corner-action {
        opacity: 0;
        pointer-events: none;
        visibility: hidden;
    }
    .gds-corner-button {
        width: 16px;
        height: 16px;
        min-width: 16px;
        min-height: 16px;
        padding: 0px;
    }
    .gds-corner-button .gds-icon {
        width: 11px;
        height: 11px;
    }"
);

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
    #[prop(into, default = Signal::stored_local(false))] compact: Signal<bool, LocalStorage>,
    #[prop(into, optional)] presentation: Option<Signal<SidebarPresentation, LocalStorage>>,
    #[prop(optional)] icon: Option<AnyView>,
    #[prop(optional)] label: Option<AnyView>,
    #[prop(optional)] details: Option<AnyView>,
    #[prop(optional)] trailing: Option<AnyView>,
    #[prop(optional)] command: Option<Command>,
    #[prop(optional)] shortcut: Option<Shortcut>,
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

    let collapsed_icon_inset =
        (COLLAPSED_SIDEBAR_WIDTH - 2.0 * SIDEBAR_PADDING - SIDEBAR_ICON_SIZE) * 0.5;
    let standalone_attrs = if in_sidebar {
        Attrs::new()
    } else {
        Attrs::new()
            .custom_property(CustomPropertyName::new("gds-sidebar-progress"), move || {
                Some(format!("{:.4}", effective_presentation.get().progress()))
            })
            .custom_property(
                CustomPropertyName::new("gds-sidebar-label-opacity"),
                move || {
                    Some(format!(
                        "{:.3}",
                        effective_presentation.get().label_opacity()
                    ))
                },
            )
            .custom_property(
                CustomPropertyName::new("gds-sidebar-label-pct"),
                move || {
                    Some(format!(
                        "{:.2}%",
                        effective_presentation.get().label_opacity() * 100.0
                    ))
                },
            )
            .custom_property(
                CustomPropertyName::new("gds-sidebar-selected-details-pct"),
                move || {
                    Some(format!(
                        "{:.2}%",
                        effective_presentation.get().label_opacity() * 85.0
                    ))
                },
            )
            .custom_property(
                CustomPropertyName::new("gds-sidebar-actions-opacity"),
                move || {
                    Some(format!(
                        "{:.3}",
                        effective_presentation.get().actions_opacity()
                    ))
                },
            )
            .custom_property(
                CustomPropertyName::new("gds-nav-item-pad-left"),
                move || {
                    let inset = effective_presentation
                        .get()
                        .interpolate(ITEM_GAP, collapsed_icon_inset);
                    Some(format!("{inset:.2}px"))
                },
            )
            .custom_property(
                CustomPropertyName::new("gds-nav-item-pad-right"),
                move || {
                    let pad = effective_presentation.get().interpolate(ITEM_GAP, 0.0);
                    Some(format!("{pad:.2}px"))
                },
            )
            .custom_property(CustomPropertyName::new("gds-nav-item-gap"), move || {
                let gap = effective_presentation.get().interpolate(ITEM_GAP, 0.0);
                Some(format!("{gap:.2}px"))
            })
            .attribute(AttrName::new("data-collapsed"), move || {
                effective_presentation
                    .get()
                    .is_collapsed()
                    .then(|| "true".to_owned())
            })
            .attribute(AttrName::new("data-expanded"), move || {
                (!effective_presentation.get().is_collapsed()).then(|| "true".to_owned())
            })
            .attribute(AttrName::new("data-actions-visible"), move || {
                Some(
                    if effective_presentation.get().actions_visible() {
                        "true"
                    } else {
                        "false"
                    }
                    .to_owned(),
                )
            })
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
            attr:data-compact = move || compact.get().then(|| "true".to_owned()),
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

    let resolved_shortcut = shortcut.or_else(|| command.map(Shortcut::command));
    if tooltip_enabled && let Some(tip_sig) = tooltip {
        AnyView::new(view! {
            ShortcutHint(label = tip_sig, shortcut = resolved_shortcut) {
                {row_view}
            }
        })
    } else {
        row_view
    }
}

#[cfg(test)]
mod tests;
