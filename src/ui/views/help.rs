//! Read-only help content and shortcut reference components.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal};
use zgui::view::install_stylesheet;
use zgui::vocab::Role;
use zgui::{component, include_css, view};

use crate::ui::{Shortcut, ShortcutBadgeProps};

const HELP_SHEET: &str = "gds-ui-help";

const HELP_CSS: &str = include_css!("help.css");

fn install_help_stylesheets() {
    crate::ui::styles::install_ui_stylesheets();
    install_stylesheet(HELP_SHEET, HELP_CSS);
}

/// Scrollable keyboard-shortcut and reference page container.
#[component]
pub fn HelpPage(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_help_stylesheets();
    view! {
        scroll(class = "gds-help-page", class = class, attr:data-testid = "help-page", {..attrs}) {
            column(class = "gds-help-page__body") {
                {children.into_view_once()}
            }
        }
    }
}

/// Group of related shortcuts inside a [`HelpPage`].
#[component]
pub fn ShortcutSection(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_help_stylesheets();
    view! {
        column(class = "gds-shortcut-section", class = class, {..attrs}) {
            {children.into_view_once()}
        }
    }
}

/// Section heading inside a [`ShortcutSection`].
#[component]
pub fn ShortcutHeading(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_help_stylesheets();
    view! {
        text(
            class = "gds-shortcut-heading",
            a11y:role = Role::Heading,
            class = class,
            {..attrs}
        ) {
            {children.into_view_once()}
        }
    }
}

/// Single labelled keyboard shortcut row (or range of two shortcuts).
#[component]
pub fn ShortcutRow(
    #[prop(into)] label: Signal<String, LocalStorage>,
    shortcut: Shortcut,
    #[prop(optional)] range_end: Option<Shortcut>,
) -> impl IntoView {
    install_help_stylesheets();
    view! {
        row(class = "gds-shortcut-row") {
            text(class = "gds-shortcut-row__label") {{move || label.get()}}
            row(class = "gds-shortcut-row__keys") {
                ShortcutBadge(shortcut = shortcut) {}
                {range_end.map(|end| view! {
                    row(class = "gds-shortcut-row__keys") {
                        text {"\u{2013}"}
                        ShortcutBadge(shortcut = end)
                    }
                })}
            }
        }
    }
}
