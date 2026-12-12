use zgui::prelude::*;
use zgui::{component, include_css, view};
use zgui_ui::DialogFooterProps as ZuiDialogFooterProps;

const SHEET: &str = include_css!("footer.css");

/// Footer band aligned to the trailing edge of a GDS modal dialog.
#[component]
pub fn DialogFooter(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    if zgui::view::current_host().is_some() {
        zgui::view::install_stylesheet("gds-ui-dialog-footer", SHEET);
    }
    view! {
        ZuiDialogFooter(class = "gds-dialog-footer", class = class, {..attrs}) {
            {children.into_view_once()}
        }
    }
}
