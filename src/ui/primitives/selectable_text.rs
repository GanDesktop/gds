//! Native pointer-selectable read-only text primitive opting into `zgui`'s `user-select: text`.
//!
//! Unlike browser DOM pages where text selection is enabled everywhere by default, `zgui` leaves
//! non-editable text non-selectable unless an element sets `user-select: text`. Wrapping read-only
//! descriptions, identifiers, URLs, or metadata in [`SelectableText`] enables drag selection,
//! double-click word selection, triple-click paragraph selection, and `Ctrl+C` clipboard copy.

use zgui::prelude::*;
use zgui::view::{AttrName, current_host};
use zgui::{component, include_css, view};

const SELECTABLE_TEXT_SHEET: &str = "gds-ui-selectable-text";
const SELECTABLE_TEXT_CSS: &str = include_css!("selectable_text.css");

fn install_selectable_text_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(SELECTABLE_TEXT_SHEET, SELECTABLE_TEXT_CSS);
    }
}

/// Read-only text block or inline span with native drag selection and `Ctrl+C` copy.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn SelectableText(
    #[prop(default = false)] mono: bool,
    #[prop(default = false)] muted: bool,
    #[prop(default = true)] wrap: bool,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_selectable_text_stylesheet();
    let own = Attrs::new()
        .attribute(AttrName::new("data-mono"), mono.then(|| "true".to_owned()))
        .attribute(
            AttrName::new("data-muted"),
            muted.then(|| "true".to_owned()),
        )
        .attribute(
            AttrName::new("data-nowrap"),
            (!wrap).then(|| "true".to_owned()),
        );

    view! {
        text(class = "gds-selectable-text", {..own}, class = class, {..attrs}) {
            {children.into_view_once()}
        }
    }
}
