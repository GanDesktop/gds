//! Hairline divider wrapping `zgui_ui::Separator` with optional centered label.

pub use zgui_ui::SeparatorOrientation;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal};
use zgui::view::{AttrName, current_host};
use zgui::vocab::Role;
use zgui::{component, include_css, view};
use zgui_ui::{SeparatorProps as ZuiSeparatorProps, SeparatorStyle};

const ZUI_SEPARATOR_SHEET: &str = "zui-separator";
const SEPARATOR_SHEET: &str = "gds-ui-separator";
const SEPARATOR_CSS: &str = include_css!("separator.css");

fn install_separator_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(ZUI_SEPARATOR_SHEET, SeparatorStyle::CSS);
        zgui::view::install_stylesheet(SEPARATOR_SHEET, SEPARATOR_CSS);
    }
}

/// Hairline horizontal or vertical separator with an optional centered caption.
#[component]
pub fn Separator(
    #[prop(default = SeparatorOrientation::Horizontal)] orientation: SeparatorOrientation,
    #[prop(default = true)] decorative: bool,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_separator_stylesheet();
    if let Some(label) = label
        && orientation == SeparatorOrientation::Horizontal
    {
        let mut labeled_attrs = Attrs::new().attribute(
            AttrName::new("data-orientation"),
            Some("horizontal".to_owned()),
        );
        if !decorative {
            labeled_attrs = labeled_attrs.a11y_from(A11yBinding::new(Role::Splitter));
        }
        return AnyView::new(view! {
            row(class = "gds-separator-labeled", {..labeled_attrs}, class = class, {..attrs}) {
                box(class = "gds-separator-labeled__line", a11y:hidden = true) {}
                text(class = "gds-separator-labeled__text") {{move || label.get()}}
                box(class = "gds-separator-labeled__line", a11y:hidden = true) {}
            }
        });
    }

    AnyView::new(view! {
        ZuiSeparator(
            orientation = orientation,
            decorative = decorative,
            class = "gds-separator",
            class = class,
            {..attrs}
        )
    })
}
