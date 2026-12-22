//! Accessible tab bar and panels modeled after GPUI Kit `TabBar`/`Tab` over `zgui_ui::Tabs`.

#[cfg(test)]
mod tests;

pub use zgui_ui::TabsActivation;
pub use zgui_ui_primitives::Orientation;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, UnsyncCallback};
use zgui::view::{AttrName, current_host};
use zgui::{component, include_css, view};
use zgui_ui::{
    TabsContentProps as ZuiTabsContentProps, TabsListProps as ZuiTabsListProps, TabsListVariant,
    TabsProps as ZuiTabsProps, TabsStyle, TabsTriggerProps as ZuiTabsTriggerProps,
};
use zgui_ui_primitives::Binding;

use crate::ui::icon::{IconName, IconProps};

const ZUI_TABS_SHEET: &str = "zui-tabs";
const TABS_SHEET: &str = "gds-ui-tabs";
const TABS_CSS: &str = include_css!("tabs.css");

fn install_tabs_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(ZUI_TABS_SHEET, TabsStyle::CSS);
        zgui::view::install_stylesheet(TABS_SHEET, TABS_CSS);
    }
}

/// Visual presentation style of a [`TabsList`], matching GPUI Kit `TabVariant`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabsVariant {
    #[default]
    Underline,
    Pill,
    Outline,
    Segmented,
}

impl TabsVariant {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Underline => "underline",
            Self::Pill => "pill",
            Self::Outline => "outline",
            Self::Segmented => "segmented",
        }
    }
}

/// Control height tier for [`TabsList`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabsSize {
    Sm,
    #[default]
    Md,
}

impl TabsSize {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sm => "sm",
            Self::Md => "md",
        }
    }
}

/// Root WAI-ARIA tab container managing active tab state and keyboard roving focus.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn Tabs(
    #[prop(into, optional)] value: Binding<String>,
    #[prop(into, default = String::new())] default_value: String,
    #[prop(optional)] on_change: Option<UnsyncCallback<String>>,
    #[prop(default = Orientation::Horizontal)] orientation: Orientation,
    #[prop(default = TabsActivation::Automatic)] activation: TabsActivation,
    #[prop(into, optional)] label: Option<String>,
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_tabs_stylesheet();
    view! {
        ZuiTabs(
            value = value,
            default_value = default_value,
            on_change = on_change,
            orientation = orientation,
            activation = activation,
            label = label,
            node_ref = node_ref,
            class = "gds-tabs",
            class = class,
            {..attrs}
        ) {
            {children.into_view_once()}
        }
    }
}

/// Strip of [`TabsTrigger`] items styled in one of GDS's [`TabsVariant`] treatments.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn TabsList(
    #[prop(default = TabsVariant::Underline)] variant: TabsVariant,
    #[prop(default = TabsSize::Md)] size: TabsSize,
    #[prop(default = false)] full_width: bool,
    #[prop(into, optional)] label: Option<String>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_tabs_stylesheet();
    let own = Attrs::new()
        .attribute(
            AttrName::new("data-gds-variant"),
            Some(variant.as_str().to_owned()),
        )
        .attribute(AttrName::new("data-size"), Some(size.as_str().to_owned()))
        .attribute(
            AttrName::new("data-full-width"),
            full_width.then(|| "true".to_owned()),
        );

    view! {
        ZuiTabsList(
            variant = TabsListVariant::Line,
            label = label,
            class = "gds-tabs__list",
            class = class,
            {..own},
            {..attrs}
        ) {
            {children.into_view_once()}
        }
    }
}

/// Single interactive tab item with optional leading icon and trailing numeric/text badge.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn TabsTrigger(
    #[prop(into)] value: String,
    #[prop(optional)] icon: Option<IconName>,
    #[prop(into, optional)] badge: Option<Signal<Option<String>, LocalStorage>>,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_tabs_stylesheet();
    view! {
        ZuiTabsTrigger(
            value = value,
            disabled = disabled,
            class = "gds-tabs__trigger",
            class = class,
            {..attrs}
        ) {
            {icon.map(|name| AnyView::new(view! { Icon(name = name, size = 14.0) }))}
            {children.into_view_once()}
            {badge.map(|sig| {
                AnyView::new(view! {
                    {move || {
                        sig.get().filter(|s| !s.is_empty()).map(|text_val| {
                            AnyView::new(view! {
                                text(class = "gds-tabs__badge") {{text_val}}
                            })
                        })
                    }}
                })
            })}
        }
    }
}

/// Tab panel paired with a [`TabsTrigger`] via `value`.
#[component]
pub fn TabsContent(
    #[prop(into)] value: String,
    #[prop(default = false)] keep_mounted: bool,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: ChildrenFn,
) -> impl IntoView {
    install_tabs_stylesheet();
    view! {
        ZuiTabsContent(
            value = value,
            keep_mounted = keep_mounted,
            class = "gds-tabs__content",
            class = class,
            {..attrs}
        ) {
            {children.view()}
        }
    }
}
