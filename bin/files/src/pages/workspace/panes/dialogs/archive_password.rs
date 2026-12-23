//! Modal password dialog for opening or previewing encrypted archives.

use std::{cell::Cell, rc::Rc};

use gds::ui::feedback::dialog::{
    DialogActionsProps, DialogFooterProps, DialogHeaderProps, DialogTitleProps,
};
use gds::ui::field::PasswordFieldProps;
use gds::ui::{IconName, IconProps, ImeComposition, support::install_mount_focus};
use zgui::prelude::*;
use zgui::reactive::{RwSignal, Signal};
use zgui::view::install_stylesheet;
use zgui::vocab::Role;
use zgui::{include_css, view};

use super::shared::{
    dialog_input_attrs, handle_modal_root_key_down, install_clear_error_on_change,
    register_submit_cancel_decision,
};
use crate::pages::workspace::state::{
    context::Context, model::Prompt, name_form::PromptDecisionSlot,
};
use crate::shared::i18n;

const ARCHIVE_PASSWORD_SHEET: &str = "gds-files-archive-password";
const ARCHIVE_PASSWORD_CSS: &str = include_css!("archive_password.css");

#[derive(Clone)]
pub(in crate::pages::workspace) struct ArchivePasswordSnapshot {
    pub archive_name: String,
    pub initial_error: Option<String>,
}

pub(in crate::pages::workspace) fn render_archive_password_dialog(
    snapshot: ArchivePasswordSnapshot,
    ctx: &Context,
    generation: u64,
    respond: Rc<dyn Fn(Option<String>)>,
    decision_slot: Option<&PromptDecisionSlot>,
) -> AnyView {
    if zgui::view::current_host().is_some() {
        install_stylesheet(ARCHIVE_PASSWORD_SHEET, ARCHIVE_PASSWORD_CSS);
    }

    let password = RwSignal::new_local(String::new());
    let error = RwSignal::new_local(snapshot.initial_error);
    let ime = ImeComposition::new();
    let settled = Rc::new(Cell::new(false));
    let input_node = NodeRef::new();

    if decision_slot.is_some() {
        install_mount_focus(input_node, |node| node.focus());
    }

    install_clear_error_on_change(move || password.get(), error);

    let title = i18n::text_untracked("archive-password-title");
    let message = gds::t_untracked!("archive-password-message", name = snapshot.archive_name);
    let placeholder = i18n::text_untracked("archive-password-placeholder");
    let confirm_label = Signal::derive_local(|| i18n::text("archive-password-unlock"));
    let cancel_label = Signal::derive_local(|| i18n::text("operation-cancel"));
    let invalid = Signal::derive_local(move || error.with(Option::is_some));

    let ctx_submit = ctx.clone();
    let submit_settled = Rc::clone(&settled);
    let submit_action: Rc<dyn Fn()> = Rc::new(move || {
        if submit_settled.get()
            || !ctx_submit
                .prompts()
                .is_current(generation, |p| matches!(p, Prompt::ArchivePassword(_)))
        {
            return;
        }
        let secret = password.get_untracked();
        if secret.is_empty() {
            error.set(Some(i18n::text_untracked("archive-password-required")));
            input_node.focus();
            return;
        }
        submit_settled.set(true);
        error.set(None);
        password.set(String::new());
        if ctx_submit
            .prompts()
            .close_if_current(generation, |p| matches!(p, Prompt::ArchivePassword(_)))
        {
            respond(Some(secret));
        }
    });

    let ctx_cancel = ctx.clone();
    let cancel_settled = settled;
    let cancel_action: Rc<dyn Fn()> = Rc::new(move || {
        if cancel_settled.get()
            || !ctx_cancel
                .prompts()
                .is_current(generation, |p| matches!(p, Prompt::ArchivePassword(_)))
        {
            return;
        }
        cancel_settled.set(true);
        password.set(String::new());
        ctx_cancel.cancel_prompt();
    });

    let decision_cb = register_submit_cancel_decision(
        &ime,
        decision_slot,
        Rc::clone(&submit_action),
        Rc::clone(&cancel_action),
    );
    let input_attrs =
        dialog_input_attrs(&ime, submit_action, Rc::clone(&cancel_action), decision_cb);
    let dialog_cancel = cancel_action;
    let dialog_ime = ime;

    AnyView::new(view! {
        column(
            class = "gds-files-archive-password",
            on:key_down = move |event| {
                handle_modal_root_key_down(&dialog_ime, dialog_cancel.as_ref(), decision_cb, event);
            },
        ) {
            DialogHeader {
                row(class = "gds-files-archive-password__title-row") {
                    Icon(
                        name = IconName::Lock,
                        size = 18.0,
                        class = "gds-files-archive-password__title-icon",
                    )
                    DialogTitle { {title} }
                }
            }
            text(class = "gds-files-archive-password__message") { {message} }
            PasswordField(
                value = password,
                placeholder = placeholder,
                leading_icon = None,
                invalid = invalid,
                node_ref = input_node,
                input_attrs = input_attrs,
            ) {}
            {move || error.get().map(|text| view! {
                text(
                    class = "gds-files-archive-password__error",
                    a11y:role = Role::Alert,
                ) {
                    {text}
                }
            })}
            DialogFooter {
                DialogActions(
                    primary_label = confirm_label,
                    primary_icon = IconName::Lock,
                    cancel_label = cancel_label,
                    on_decision = decision_cb,
                )
            }
        }
    })
}
