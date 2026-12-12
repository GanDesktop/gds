//! Shared content page layout containers and history stack.

pub mod stack;

use zgui::prelude::*;
use zgui::{component, include_css, view};

use crate::ui::support::slot_component;

pub const TABLE_INSET: f32 = 18.0;

const PAGE_SHEET: &str = "gds-ui-page";

const PAGE_CSS: &str = include_css!("page.css");

pub(super) fn install_page_stylesheets() {
    crate::ui::styles::install_ui_stylesheets();
    zgui::view::install_stylesheet(PAGE_SHEET, PAGE_CSS);
}

slot_component!(
    /// Top-level workspace content page container.
    ContentPage,
    column,
    "gds-content-page",
    install_page_stylesheets
);
slot_component!(PageHeader, row, "gds-page-header", install_page_stylesheets);
slot_component!(
    PageActions,
    row,
    "gds-page-actions",
    install_page_stylesheets
);
slot_component!(PageNotice, row, "gds-page-notice", install_page_stylesheets);
slot_component!(
    /// Flexible page body; children own scrolling and selection surfaces.
    PageContent,
    column,
    "gds-page-content",
    install_page_stylesheets
);

#[component]
pub fn PageTitle(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_page_stylesheets();
    view! {
        text(
            class = "gds-page-title",
            a11y:role = Role::Heading,
            a11y:level = 1usize,
            class = class,
            {..attrs}
        ) {
            {children.into_view_once()}
        }
    }
}

#[component]
pub fn PageTableArea(
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_page_stylesheets();
    view! {
        box(
            class = "gds-page-table-area",
            node_ref = node_ref.unwrap_or_default(),
            class = class,
            {..attrs}
        ) {
            {children.into_view_once()}
        }
    }
}
