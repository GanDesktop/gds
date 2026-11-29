//! Read-only help content and shortcut reference components.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, StoredValue};
use zgui::view::install_stylesheet;
use zgui::vocab::Role;
use zgui::{component, css, view};
use zgui_ui_primitives::Binding;

use crate::ui::dialog::{DialogHeaderProps, DialogSize, DialogTitleProps, ModalDialogProps};
use crate::ui::{Shortcut, ShortcutBadgeProps};

const HELP_SHEET: &str = "gds-ui-help";

const HELP_CSS: &str = css!(
    r#"
    .gds-help-page.gds-help-page {
        width: 100%;
        height: 100%;
        min-width: 0px;
        min-height: 0px;
        overflow-y: auto;
        overflow-x: hidden;
        padding: 24px;
        background: var(--gds-content-bg, var(--gds-content));
        color: var(--gds-foreground);
        font-size: var(--gds-text-sm, 14px);
    }

    .gds-help-page__body.gds-help-page__body {
        display: flex;
        flex-direction: column;
        gap: 0px;
        width: 100%;
        max-width: 880px;
        min-width: 0px;
    }

    .gds-shortcut-section.gds-shortcut-section {
        display: flex;
        flex-direction: column;
        gap: 0px;
        padding: 0px 0px 24px 0px;
        border: none;
        border-radius: 0px;
        background: transparent;
    }

    .gds-shortcut-heading.gds-shortcut-heading {
        font-size: var(--gds-text-lg, 20px);
        line-height: 1.25;
        font-weight: 600;
        color: var(--gds-foreground);
        padding: 0px 0px 16px 0px;
    }

    .gds-shortcut-row.gds-shortcut-row {
        display: flex;
        flex-direction: row;
        align-items: center;
        justify-content: space-between;
        gap: 24px;
        padding: 8px 0px;
        border-bottom: 1px solid var(--gds-border);
    }

    .gds-shortcut-row__label.gds-shortcut-row__label {
        flex: 1 1 0%;
        min-width: 0px;
        font-size: var(--gds-text-sm, 14px);
        color: var(--gds-foreground);
    }

    .gds-shortcut-row__keys.gds-shortcut-row__keys {
        display: flex;
        flex-direction: row;
        align-items: center;
        flex-shrink: 0;
        gap: 8px;
        white-space: nowrap;
    }

    .gds-help-dialog.gds-help-dialog {
        height: 560px;
        max-height: calc(100vh - 32px);
        padding: 0px;
        overflow: hidden;
    }
    "#
);

fn install_help_stylesheets() {
    crate::ui::styles::install_ui_stylesheets();
    install_stylesheet(HELP_SHEET, HELP_CSS);
}

/// Semantic trigger token for opening application help.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenHelp;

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

/// Optional modal dialog wrapper around [`HelpPage`].
#[component]
pub fn HelpDialog(
    #[prop(into, optional)] open: Binding<bool>,
    #[prop(into)] title: Signal<String, LocalStorage>,
    children: ChildrenFn,
) -> impl IntoView {
    install_help_stylesheets();
    let children_store = StoredValue::new_local(children);
    view! {
        ModalDialog(
            open = open,
            size = DialogSize::Lg,
            disabled = true,
            class = "gds-help-dialog",
        ) {
            DialogHeader {
                DialogTitle {{move || title.get()}}
            }
            HelpPage {
                {children_store.with_value(ChildrenFn::view)}
            }
        }
    }
}

#[cfg(test)]
mod tests;
