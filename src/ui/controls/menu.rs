//! Declarative and model-driven popup / context menus wrapping `zgui-ui` (`shortcuts.md` §3).

#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::path::PathBuf;

use zgui::geom::{Css, CssPx, Point};
use zgui::prelude::*;
use zgui::reactive::{
    LocalStorage, RenderEffect, RwSignal, Signal, StoredValue, UnsyncCallback, on_cleanup_local,
};
use zgui::view::current_host;
use zgui::vocab::{Key, NamedKey, SharedString};
use zgui::{component, css, view};
use zgui_ui::menu::{MenuContentProps, MenuContext};
use zgui_ui::overlay::OverlayState;
use zgui_ui::{
    ContextMenuContentProps, ContextMenuPlace, ContextMenuProps, ContextMenuTriggerProps,
    DropdownMenuContentProps, DropdownMenuProps, DropdownMenuTriggerProps, MenuCheckboxItemProps,
    MenuItemProps, MenuLabelProps, MenuSeparatorProps, MenuSubContentProps, MenuSubProps,
    MenuSubTriggerProps,
};
use zgui_ui_primitives::{Align, Binding, Placement, RovingContext, Side};

use crate::app::ui::register_transient_overlay;
use crate::ui::icon::{IconName, IconProps};
use crate::ui::support::{device_rect_to_css, node_css_bounds, node_scale};
use crate::ui::themed_icon::{OptionalThemedIconProps, PathIconProps};
use crate::ui::tooltip::HintTooltipProps;
use crate::ui::{Shortcut, ShortcutBadgeProps};

/// Preferred default width (in CSS px) of a popup or context menu surface.
pub const WIDTH: f32 = 320.0;
/// Minimum width (in CSS px) of a popup or context menu surface.
pub const MIN_WIDTH: f32 = 220.0;
/// Maximum width (in CSS px) of a popup or context menu surface.
pub const MAX_WIDTH: f32 = 500.0;
/// Maximum height (in CSS px) of a compact dropdown popup menu surface.
pub const MAX_HEIGHT: f32 = 360.0;
/// Window edge margin (in CSS px) reserved around context menus.
pub const EDGE_MARGIN: f32 = 8.0;
/// Surface border thickness (in CSS px) around popup and context menus.
pub const SURFACE_BORDER: f32 = 1.0;
/// Horizontal gap (in CSS px) between an item label and its trailing [`ShortcutBadge`].
pub const SHORTCUT_GAP: f32 = 24.0;

const SHEET: &str = css!(
    r#"
    .gds-menu-content,
    .gds-menu-content.gds-menu-content {
        position: relative;
        --zui-surface-fill: var(--gds-panel);
        --zui-surface-ink: var(--gds-panel-foreground);
        --zui-surface-border: 1px solid var(--gds-border);
        --zui-surface-radius: 8px;
        background-color: var(--gds-panel);
        color: var(--gds-panel-foreground);
        border: 1px solid var(--gds-border);
        border-radius: 8px;
        min-width: 220px;
        max-width: 500px;
        max-height: min(360px, var(--zui-popper-available-height, 360px));
        overflow-x: hidden;
        overflow-y: auto;
        font-family: var(--gds-font-sans);
        font-size: var(--gds-text-sm, 14px);
    }

    .gds-menu-focus-park {
        position: absolute;
        top: 0;
        left: 0;
        width: 0;
        height: 0;
        padding: 0;
        margin: 0;
        border: none;
        outline: none;
        opacity: 0;
        pointer-events: none;
    }

    .gds-menu-content.gds-menu-content.gds-menu-content--context {
        max-height: min(calc(100vh - 18px), var(--zui-popper-available-height, calc(100vh - 18px)));
    }

    .gds-menu-content .zui-menu__item,
    .gds-menu-content .zui-menu__label {
        font-size: var(--gds-text-sm, 14px);
    }

    .gds-menu-content .zui-menu__item:not(.zui-menu__item--destructive):hover,
    .gds-menu-content .zui-menu__item:not(.zui-menu__item--destructive):focus,
    .gds-menu-content .zui-menu__item:not(.zui-menu__item--destructive)[data-state="open"] {
        background-color: var(--gds-hover);
        color: inherit;
    }

    .gds-menu-host {
        display: contents;
    }

    .gds-point-menu-anchor {
        position: fixed;
        inset: 0px;
        pointer-events: none;
    }

    .gds-point-menu-point {
        position: fixed;
        width: 1px;
        height: 1px;
        pointer-events: none;
    }

    .gds-menu-item-body {
        display: flex;
        flex-direction: row;
        align-items: center;
        justify-content: space-between;
        flex: 1 1 auto;
        width: 100%;
        min-width: 0;
        gap: 24px;
        font-size: var(--gds-text-sm, 14px);
    }

    .gds-menu-item-tooltip {
        display: flex;
        flex: 1 1 auto;
        width: 100%;
        min-width: 0;
    }

    .gds-menu-item-row {
        display: inline-flex;
        align-items: center;
        flex: 1 1 auto;
        gap: 8px;
        min-width: 0;
    }

    .gds-menu-item-label {
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        font-size: var(--gds-text-sm, 14px);
    }

    .gds-menu-item-shortcut {
        display: inline-flex;
        align-items: center;
        flex-shrink: 0;
        margin-left: auto;
    }
    "#
);

/// Leading icon artwork rendered inside a menu item or submenu trigger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuIcon {
    /// Embedded monochrome Lucide vector icon.
    Builtin(IconName),
    /// FreeDesktop Icon Theme name with an optional Lucide fallback.
    Themed {
        name: SharedString,
        fallback: Option<IconName>,
    },
    /// Explicit local PNG/SVG/raster file path with an optional Lucide fallback.
    Path {
        path: PathBuf,
        fallback: Option<IconName>,
    },
}

impl From<IconName> for MenuIcon {
    fn from(icon: IconName) -> Self {
        Self::Builtin(icon)
    }
}

/// One entry inside a programmatic [`MenuModel`].
#[derive(Clone)]
pub enum MenuEntry {
    Item {
        label: String,
        icon: Option<MenuIcon>,
        tooltip: Option<String>,
        shortcut: Option<Shortcut>,
        disabled: bool,
        destructive: bool,
        on_select: UnsyncCallback<()>,
    },
    Checkbox {
        label: String,
        shortcut: Option<Shortcut>,
        checked: bool,
        disabled: bool,
        on_toggle: UnsyncCallback<bool>,
    },
    Submenu {
        label: String,
        icon: Option<MenuIcon>,
        entries: Vec<MenuEntry>,
    },
    Label(String),
    Separator,
}

/// Ordered list of menu entries used by dynamic popups and context menus.
#[derive(Clone, Default)]
pub struct MenuModel {
    pub entries: Vec<MenuEntry>,
}

impl MenuModel {
    /// Creates an empty [`MenuModel`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends one entry to the menu.
    pub fn push(&mut self, entry: MenuEntry) {
        self.entries.push(entry);
    }

    /// Appends an action item to the menu.
    pub fn item(
        &mut self,
        label: impl Into<String>,
        icon: Option<IconName>,
        shortcut: Option<Shortcut>,
        disabled: bool,
        destructive: bool,
        on_select: UnsyncCallback<()>,
    ) {
        self.push(MenuEntry::Item {
            label: label.into(),
            icon: icon.map(MenuIcon::from),
            tooltip: None,
            shortcut,
            disabled,
            destructive,
            on_select,
        });
    }

    /// Appends a checkable toggle item to the menu.
    pub fn checkbox(
        &mut self,
        label: impl Into<String>,
        checked: bool,
        disabled: bool,
        on_toggle: UnsyncCallback<bool>,
    ) {
        self.push(MenuEntry::Checkbox {
            label: label.into(),
            shortcut: None,
            checked,
            disabled,
            on_toggle,
        });
    }

    /// Appends a section heading label to the menu.
    pub fn label(&mut self, title: impl Into<String>) {
        self.push(MenuEntry::Label(title.into()));
    }

    /// Appends a visual separator line to the menu.
    pub fn separator(&mut self) {
        self.push(MenuEntry::Separator);
    }
}

/// Opens the enclosing [`ContextMenuHost`]'s menu at window CSS position `position`.
///
/// Returns `true` when invoked inside a [`ContextMenuHost`] subtree.
pub fn popup_at(position: Point<CssPx, Css>) -> bool {
    let Some(place) = ContextMenuPlace::current() else {
        return false;
    };
    place.open_at(position);
    true
}

fn has_leading_column(entries: &[MenuEntry]) -> bool {
    entries.iter().any(|entry| {
        matches!(
            entry,
            MenuEntry::Checkbox { .. }
                | MenuEntry::Item { icon: Some(_), .. }
                | MenuEntry::Submenu { icon: Some(_), .. }
        )
    })
}

/// Zero-size neutral focus target placed at the top of every menu surface so
/// `FocusTrapOptions::MODAL` enters the menu without highlighting the first item until the user
/// navigates via keyboard or hovers an item with the pointer.
#[component]
pub fn MenuFocusPark() -> impl IntoView {
    install_menu_stylesheet();
    let park_ref = NodeRef::new();
    let group = RovingContext::current();
    let surface_ref = OverlayState::current()
        .or_else(|| MenuContext::current().map(|menu| menu.root()))
        .map(|state| state.content());

    if current_host().is_some() {
        let entered = Cell::new(false);
        let enter_watch = RenderEffect::new(move |_| {
            if park_ref.get().is_some() && !entered.get() {
                entered.set(true);
                park_ref.focus();
            }
        });
        on_cleanup_local(move || drop(enter_watch));
    }

    if let (Some(host), Some(surface)) = (current_host(), surface_ref) {
        let host_focus = host.focused();
        let focus_watch = RenderEffect::new(move |_| {
            if let Some(holder) = host_focus.get()
                && surface.get_untracked() == Some(holder)
            {
                park_ref.focus();
            }
        });
        on_cleanup_local(move || drop(focus_watch));
    }

    view! {
        box(
            node_ref = park_ref,
            class = "gds-menu-focus-park",
            a11y:hidden = true,
            tabindex = move || {
                if group.is_some_and(|g| g.active().is_some()) {
                    Focus::Programmatic
                } else {
                    Focus::Sequential
                }
            },
            on:key_down = move |ev: &mut EventCx<'_, zgui::view::events::KeyDown>| {
                let mods = ev.modifiers.held();
                if mods.control() || mods.alt() || mods.meta() {
                    return;
                }
                let Some(group) = group else {
                    return;
                };
                let moved = match &ev.key {
                    Key::Named(NamedKey::ArrowDown | NamedKey::Home) => group.go_to_end(false),
                    Key::Named(NamedKey::ArrowUp | NamedKey::End) => group.go_to_end(true),
                    _ => false,
                };
                if moved {
                    ev.prevent_default();
                    ev.stop_propagation();
                }
            }
        )
    }
}

fn render_menu_icon(icon: MenuIcon) -> AnyView {
    match icon {
        MenuIcon::Builtin(name) => AnyView::new(view! { Icon(name = name) }),
        MenuIcon::Themed { name, fallback } => AnyView::new(view! {
            OptionalThemedIcon(name = name, fallback = fallback)
        }),
        MenuIcon::Path { path, fallback } => AnyView::new(view! {
            PathIcon(path = path, fallback = fallback)
        }),
    }
}

/// Renders a slice of [`MenuEntry`] values into `zgui-ui` menu items with `22px` trailing
/// [`ShortcutBadge`] keycaps (`24px` gap, `14px` text) and AT-SPI shortcut metadata.
#[must_use]
pub fn render_entries(entries: Vec<MenuEntry>) -> Vec<AnyView> {
    install_menu_stylesheet();
    let align_column = has_leading_column(&entries);
    let mut views = Vec::with_capacity(entries.len() + 1);
    views.push(AnyView::new(view! { MenuFocusPark() }));
    views.extend(entries.into_iter().map(|entry| match entry {
        MenuEntry::Item {
            label,
            icon,
            tooltip,
            shortcut,
            disabled,
            destructive,
            on_select,
        } => {
            let inset = align_column && icon.is_none();
            let mut item_attrs = Attrs::new();
            if let Some(ref key) = shortcut {
                let hint = zgui::vocab::SharedString::from(key.label());
                item_attrs =
                    item_attrs.a11y_from(A11yBinding::unspecified().keyboard_shortcut(hint));
            }
            let tooltip = tooltip.filter(|tip| !tip.is_empty());
            match tooltip {
                Some(tip) => AnyView::new(view! {
                    MenuItem(
                        a11y:label = label.clone(),
                        disabled = disabled,
                        destructive = destructive,
                        inset = inset,
                        on_select = on_select,
                        {..item_attrs}
                    ) {
                        HintTooltip(text = tip, trigger_class = "gds-menu-item-tooltip") {
                            row(class = "gds-menu-item-body") {
                                row(class = "gds-menu-item-row") {
                                    {icon.map(render_menu_icon)}
                                    text(class = "gds-menu-item-label") {{label}}
                                }
                                {shortcut.map(|key| {
                                    view! {
                                        box(class = "gds-menu-item-shortcut", a11y:hidden = true) {
                                            ShortcutBadge(shortcut = key)
                                        }
                                    }
                                    .into_view()
                                })}
                            }
                        }
                    }
                }),
                None => AnyView::new(view! {
                    MenuItem(
                        a11y:label = label.clone(),
                        disabled = disabled,
                        destructive = destructive,
                        inset = inset,
                        on_select = on_select,
                        {..item_attrs}
                    ) {
                        row(class = "gds-menu-item-body") {
                            row(class = "gds-menu-item-row") {
                                {icon.map(render_menu_icon)}
                                text(class = "gds-menu-item-label") {{label}}
                            }
                            {shortcut.map(|key| {
                                view! {
                                    box(class = "gds-menu-item-shortcut", a11y:hidden = true) {
                                        ShortcutBadge(shortcut = key)
                                    }
                                }
                                .into_view()
                            })}
                        }
                    }
                }),
            }
        }
        MenuEntry::Checkbox {
            label,
            shortcut,
            checked,
            disabled,
            on_toggle,
        } => {
            let mut item_attrs = Attrs::new();
            if let Some(ref key) = shortcut {
                let hint = zgui::vocab::SharedString::from(key.label());
                item_attrs =
                    item_attrs.a11y_from(A11yBinding::unspecified().keyboard_shortcut(hint));
            }
            AnyView::new(view! {
                MenuCheckboxItem(
                    a11y:label = label.clone(),
                    default_checked = checked,
                    disabled = disabled,
                    on_change = on_toggle,
                    {..item_attrs}
                ) {
                    row(class = "gds-menu-item-body") {
                        text(class = "gds-menu-item-label") {{label}}
                        {shortcut.map(|key| {
                            view! {
                                box(class = "gds-menu-item-shortcut", a11y:hidden = true) {
                                    ShortcutBadge(shortcut = key)
                                }
                            }
                            .into_view()
                        })}
                    }
                }
            })
        }
        MenuEntry::Submenu {
            label,
            icon,
            entries,
        } => {
            let inset = align_column && icon.is_none();
            let sub_entries = StoredValue::new_local(entries);
            AnyView::new(view! {
                MenuSub {
                    MenuSubTrigger(inset = inset, a11y:label = label.clone()) {
                        row(class = "gds-menu-item-row") {
                            {icon.map(render_menu_icon)}
                            text(class = "gds-menu-item-label") {{label}}
                        }
                    }
                    MenuSubContent(class = "gds-menu-content gds-menu-content--context") {
                        {sub_entries.with_value(|list| render_entries(list.clone()))}
                    }
                }
            })
        }
        MenuEntry::Label(title) => {
            AnyView::new(view! { MenuLabel(inset = align_column) {{title}} })
        }
        MenuEntry::Separator => AnyView::new(view! { MenuSeparator() }),
    }));
    views
}

pub(crate) fn install_menu_stylesheet() {
    if current_host().is_some() {
        zgui::view::install_stylesheet("gds-ui-menu", SHEET);
    }
}

#[component]
fn TransientMenuGuard() -> impl IntoView {
    if let Some(overlay) = OverlayState::current() {
        register_transient_overlay(overlay);
    }
}

/// Anchored dropdown popup driven by a reactive [`MenuModel`].
#[component]
pub fn PopupMenu(
    #[prop(into, optional)] open: Binding<bool>,
    #[prop(into)] model: Signal<MenuModel, LocalStorage>,
    #[prop(default = Placement::BOTTOM)] placement: Placement,
    trigger: Children,
) -> impl IntoView {
    install_menu_stylesheet();
    view! {
        DropdownMenu(open = open) {
            TransientMenuGuard()
            DropdownMenuTrigger {{trigger.into_view_once()}}
            DropdownMenuContent(class = "gds-menu-content", placement = placement) {
                {render_entries(model.get().entries)}
            }
        }
    }
}

/// Menu surface for an existing button that owns its trigger and open state.
#[component]
pub fn AnchoredMenu(
    anchor: NodeRef,
    #[prop(into)] open: Binding<bool>,
    placement: Placement,
    #[prop(into, optional)] class: Classes,
    children: ChildrenFn,
) -> impl IntoView {
    install_menu_stylesheet();
    let overlay = OverlayState::new(open, false, None)
        .anchored_to(anchor)
        .provide();
    MenuContext::new(overlay).provide();
    register_transient_overlay(overlay);
    view! {MenuContent(state=overlay, placement=placement, class="gds-menu-content", class=class) {
        {children.view()}
    }}
}

#[allow(clippy::too_many_arguments)]
#[component]
fn PointMenuSurface(
    anchor: NodeRef,
    open: Binding<bool>,
    placement: Placement,
    offset: f32,
    surface_class: &'static str,
    class: Classes,
    children: ChildrenFn,
) -> impl IntoView {
    let overlay = OverlayState::new(open, false, None)
        .anchored_to(anchor)
        .provide();
    MenuContext::new(overlay).provide();
    register_transient_overlay(overlay);

    view! {
        MenuContent(
            state = overlay,
            placement = placement,
            offset = offset,
            class = surface_class,
            class = class,
        ) {
            {children.view()}
        }
    }
}

/// Point-anchored popup/context menu surface positioned at window CSS coordinate `position`.
///
/// Pass `Some(point)` to open the menu at `point` and `None` to close it. The last open
/// coordinate is retained internally while the exit animation runs so the leaving surface never
/// jumps back to `(0, 0)`. Incrementing `generation` while open replaces the active menu surface
/// in place so switching directly from one context target to another rebuilds entries cleanly.
#[component]
pub fn PointMenu(
    #[prop(into)] position: Binding<Option<Point<CssPx, Css>>>,
    #[prop(default = Placement::new(Side::Bottom, Align::Start))] placement: Placement,
    #[prop(default = 0.0)] offset: f32,
    #[prop(default = true)] context: bool,
    #[prop(into, default = Signal::stored_local(0_u64))] generation: Signal<u64, LocalStorage>,
    #[prop(into, optional)] class: Classes,
    children: ChildrenFn,
) -> impl IntoView {
    install_menu_stylesheet();
    let anchor = NodeRef::new();
    let anchor_position = RwSignal::new_local(position.get_untracked().flatten());
    let sync_position = RenderEffect::new(move |_| {
        if let Some(next) = position.get().flatten()
            && anchor_position.get_untracked() != Some(next)
        {
            anchor_position.set(Some(next));
        }
    });
    on_cleanup_local(move || drop(sync_position));

    let open = Binding::controlled(
        Signal::derive_local(move || position.get().flatten().is_some()),
        move |next: bool| {
            if !next {
                position.write(None);
            }
        },
    );
    let surface_class = if context {
        "gds-menu-content gds-menu-content--context"
    } else {
        "gds-menu-content"
    };
    let class = StoredValue::new_local(class);
    let children = StoredValue::new_local(children);

    view! {
        box(class = "gds-point-menu-anchor") {
            box(
                node_ref = anchor,
                class = "gds-point-menu-point",
                style:left = move || anchor_position.get().map(|point| format!("{:.1}px", point.x.0)),
                style:top = move || anchor_position.get().map(|point| format!("{:.1}px", point.y.0)),
                a11y:hidden = true,
            )
            for _gen in move || [generation.get()], key = |g: &u64| *g {
                PointMenuSurface(
                    anchor = anchor,
                    open = open,
                    placement = placement,
                    offset = offset,
                    surface_class = surface_class,
                    class = class.get_value(),
                ) {
                    {children.with_value(|c| c.view())}
                }
            }
        }
    }
}

fn keyboard_context_anchor(host_ref: &NodeRef) -> Point<CssPx, Css> {
    if let Some(host) = current_host()
        && let Some(focused) = host.focused().get_untracked()
        && let Some(bounds) = host.window_box(focused)
    {
        let bounds = device_rect_to_css(bounds, node_scale(host_ref));
        return Point::new(
            CssPx(bounds.origin.x.0 + bounds.size.width.0 * 0.25),
            CssPx(bounds.origin.y.0 + bounds.size.height.0),
        );
    }

    if let Some(bounds) = node_css_bounds(host_ref) {
        return Point::new(
            CssPx(bounds.origin.x.0 + bounds.size.width.0 * 0.5),
            CssPx(bounds.origin.y.0 + bounds.size.height.0 * 0.5),
        );
    }

    Point::new(CssPx(0.0), CssPx(0.0))
}

#[component]
fn KeyboardContextOpener(children: Children) -> impl IntoView {
    let host_ref = NodeRef::new();
    let place = ContextMenuPlace::current();
    if let Some(overlay) = OverlayState::current() {
        register_transient_overlay(overlay);
    }

    view! {
        box(
            node_ref = host_ref,
            class = "gds-menu-host",
            on:key_down = move |ev: &mut EventCx<'_, zgui::view::events::KeyDown>| {
                if ev.repeat {
                    return;
                }
                let mods = ev.modifiers.held();
                let is_menu_key = ev.key == Key::Named(NamedKey::ContextMenu) && mods.is_empty();
                let is_shift_f10 =
                    ev.key == Key::Named(NamedKey::F10) && mods == zgui::vocab::Modifiers::SHIFT;
                if (is_menu_key || is_shift_f10)
                    && let Some(place) = place
                {
                    let anchor = keyboard_context_anchor(&host_ref);
                    place.open_at(anchor);
                    ev.prevent_default();
                    ev.stop_propagation();
                }
            }
        ) {
            {children.into_view_once()}
        }
    }
}

/// Region wrapper providing a pointer/keyboard-anchored context menu from a builder closure.
#[component]
pub fn ContextMenuHost(
    #[prop(into, optional)] open: Binding<bool>,
    model: std::rc::Rc<dyn Fn() -> MenuModel>,
    children: Children,
) -> impl IntoView {
    install_menu_stylesheet();
    let build = model;
    view! {
        ContextMenu(open = open) {
            ContextMenuTrigger {
                KeyboardContextOpener {
                    {children.into_view_once()}
                }
            }
            ContextMenuContent(class = "gds-menu-content gds-menu-content--context") {
                {render_entries(build().entries)}
            }
        }
    }
}
