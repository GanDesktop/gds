//! Collapsible multi-section accordion modeled after GPUI Kit `Accordion` over `zgui_ui::Accordion`.

pub use zgui_ui::AccordionSelection;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, UnsyncCallback};
use zgui::view::current_host;
use zgui::{component, include_css, view};
use zgui_ui::{
    AccordionContentProps as ZuiAccordionContentProps, AccordionItemProps as ZuiAccordionItemProps,
    AccordionProps as ZuiAccordionProps, AccordionStyle,
    AccordionTriggerProps as ZuiAccordionTriggerProps, CollapsibleContext, CollapsibleStyle,
};
use zgui_ui_primitives::Binding;

use crate::ui::disclosure::DisclosureIconProps;
use crate::ui::icon::{IconName, IconProps};

const ZUI_COLLAPSIBLE_SHEET: &str = "zui-collapsible";
const ZUI_ACCORDION_SHEET: &str = "zui-accordion";
const ACCORDION_SHEET: &str = "gds-ui-accordion";
const ACCORDION_CSS: &str = include_css!("accordion.css");

fn install_accordion_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(ZUI_COLLAPSIBLE_SHEET, CollapsibleStyle::CSS);
        zgui::view::install_stylesheet(ZUI_ACCORDION_SHEET, AccordionStyle::CSS);
        zgui::view::install_stylesheet(ACCORDION_SHEET, ACCORDION_CSS);
    }
}

/// Vertical stack of keyboard-navigable expandable sections (single or multiple open at once).
#[allow(clippy::too_many_arguments)]
#[component]
pub fn Accordion(
    #[prop(into, optional)] value: Binding<Vec<String>>,
    #[prop(optional)] default_value: Option<Vec<String>>,
    #[prop(optional)] on_change: Option<UnsyncCallback<Vec<String>>>,
    #[prop(default = AccordionSelection::Single)] selection: AccordionSelection,
    #[prop(default = true)] collapsible: bool,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(default = true)] bordered: bool,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_accordion_stylesheet();
    let own = Attrs::new().attribute(
        zgui::view::AttrName::new("data-bordered"),
        bordered.then(|| "true".to_owned()),
    );

    view! {
        ZuiAccordion(
            value = value,
            default_value = default_value,
            on_change = on_change,
            selection = selection,
            collapsible = collapsible,
            disabled = disabled,
            class = "gds-accordion",
            {..own},
            class = class,
            {..attrs}
        ) {
            {children.into_view_once()}
        }
    }
}

/// One expandable item inside an [`Accordion`].
#[component]
pub fn AccordionItem(
    #[prop(into)] value: String,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_accordion_stylesheet();
    view! {
        ZuiAccordionItem(
            value = value,
            disabled = disabled,
            class = "gds-accordion__item",
            class = class,
            {..attrs}
        ) {
            {children.into_view_once()}
        }
    }
}

/// Heading button for an [`AccordionItem`] with optional leading icon and GDS animated chevron.
#[component]
pub fn AccordionTrigger(
    #[prop(default = 3)] level: usize,
    #[prop(optional)] icon: Option<IconName>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_accordion_stylesheet();
    let disclosure = CollapsibleContext::current();
    let is_open = Signal::derive_local(move || disclosure.is_some_and(CollapsibleContext::is_open));

    view! {
        ZuiAccordionTrigger(
            level = level,
            class = "gds-accordion__trigger",
            class = class,
            {..attrs}
        ) {
            row(class = "gds-accordion__trigger-lead") {
                {icon.map(|name| AnyView::new(view! { Icon(name = name, size = 14.0) }))}
                box(class = "gds-accordion__trigger-label") {
                    {children.into_view_once()}
                }
            }
            DisclosureIcon(open = is_open, size = 14.0)
        }
    }
}

/// Collapsible body region paired with an [`AccordionTrigger`].
#[component]
pub fn AccordionContent(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_accordion_stylesheet();
    view! {
        ZuiAccordionContent(
            class = "gds-accordion__content",
            class = class,
            {..attrs}
        ) {
            box(class = "gds-accordion__content-inner") {
                {children.into_view_once()}
            }
        }
    }
}
