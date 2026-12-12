//! Composable collapsible sidebar shell and section layout parts.

pub mod presentation;
#[cfg(test)]
mod tests;

pub use presentation::{
    SidebarPresentation, SidebarState, use_sidebar_presentation, use_sidebar_presentation_widths,
};

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, provide_local_context, use_local_context};
use zgui::{component, include_css, view};

use crate::appearance::tokens;
use crate::ui::support::slot_component;

#[derive(Clone, Copy)]
pub(crate) struct SidebarContext {
    pub(crate) presentation: Signal<SidebarPresentation, LocalStorage>,
}

impl SidebarContext {
    pub(crate) fn current() -> Option<Self> {
        zgui::reactive::is_ui_thread()
            .then(use_local_context::<Self>)
            .flatten()
    }
}

const SIDEBAR_SHEET: &str = "gds-ui-sidebar";
const NAV_ITEM_GAP: f32 = 8.0;

const SIDEBAR_CSS: &str = include_css!("sidebar.css");

pub(super) fn install_sidebar_stylesheets() {
    crate::ui::styles::install_ui_stylesheets();
    zgui::view::install_stylesheet(SIDEBAR_SHEET, SIDEBAR_CSS);
}

/// Composable vertical navigation column; the enclosing [`crate::ui::Frame`] paints the single
/// sidebar surface material and vertical hairline divider.
#[component]
pub fn SideBar(
    #[prop(into, optional)] presentation: Option<Signal<SidebarPresentation, LocalStorage>>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_sidebar_stylesheets();

    let effective_presentation = presentation.unwrap_or_else(|| {
        Signal::stored_local(SidebarPresentation::from_width(
            tokens::SIDEBAR_WIDTH,
            tokens::SIDEBAR_WIDTH,
            tokens::COLLAPSED_SIDEBAR_WIDTH,
        ))
    });

    provide_local_context(SidebarContext {
        presentation: effective_presentation,
    });

    let presentation_attrs = SidebarPresentation::attrs(
        effective_presentation,
        tokens::COLLAPSED_SIDEBAR_WIDTH,
        NAV_ITEM_GAP,
    );
    let label = label.unwrap_or_else(|| Signal::stored_local("Sidebar".to_owned()));
    view! {
        column(
            class = "gds-sidebar",
            style:width = move || Some(format!("{:.2}px", effective_presentation.get().width())),
            {..presentation_attrs},
            a11y:role = Role::Complementary,
            a11y:label = move || label.get(),
            class = class,
            {..attrs}
        ) {
            {children.into_view_once()}
        }
    }
}

slot_component!(
    SideBarHeader,
    column,
    "gds-sidebar__header",
    install_sidebar_stylesheets
);
slot_component!(
    SideBarFooter,
    column,
    "gds-sidebar__footer",
    install_sidebar_stylesheets
);
slot_component!(
    SideBarSection,
    column,
    "gds-sidebar__section",
    install_sidebar_stylesheets
);
slot_component!(
    SideBarSectionHeader,
    row,
    "gds-sidebar__section-header",
    install_sidebar_stylesheets
);
slot_component!(
    SideBarSectionTitle,
    text,
    "gds-sidebar__section-title",
    install_sidebar_stylesheets
);
slot_component!(
    /// Column for section items.
    SideBarSectionContent,
    column,
    "gds-sidebar__section-content",
    install_sidebar_stylesheets
);

/// Fills remaining sidebar height and scrolls vertically.
#[component]
pub fn SideBarContent(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_sidebar_stylesheets();
    view! {
        scroll(class = "gds-sidebar__content", class = class, {..attrs}) {
            column(class = "gds-sidebar__content-inner") {{children.into_view_once()}}
        }
    }
}
