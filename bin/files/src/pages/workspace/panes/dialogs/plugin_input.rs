//! Modal text/password input dialog used by JS plugins via `api.ui.prompt(...)`.

use std::{cell::Cell, rc::Rc};

use gds::ui::field::{InputFieldProps, PasswordFieldProps};
use gds::ui::{IconName, ImeComposition, support::install_mount_focus};
use zgui::prelude::*;
use zgui::reactive::{RwSignal, Signal};
use zgui::view::install_stylesheet;
use zgui::{include_css, view};

use super::shared::{
    dialog_input_attrs, handle_modal_root_key_down, register_submit_cancel_decision,
};
use crate::pages::workspace::state::{
    context::Context,
    model::{PluginInputRequest, Prompt},
    name_form::PromptDecisionSlot,
};
use crate::shared::i18n;
use gds::ui::feedback::dialog::{
    DialogActionsProps, DialogFooterProps, DialogHeaderProps, DialogTitleProps,
};

const PLUGIN_INPUT_SHEET: &str = "gds-files-plugin-input";
const PLUGIN_INPUT_CSS: &str = include_css!("plugin_input.css");

/// Pure retained view-model snapshot kept during dialog close transitions.
#[derive(Clone)]
pub(in crate::pages::workspace) struct PluginInputSnapshot {
    pub title: String,
    pub message: Option<String>,
    pub initial: String,
    pub placeholder: Option<String>,
    pub confirm_label: String,
    pub password: bool,
}

impl PluginInputSnapshot {
    pub(in crate::pages::workspace) fn from_request(req: &PluginInputRequest) -> Self {
        Self {
            title: req.title.clone(),
            message: req.message.clone(),
            initial: req.initial.clone(),
            placeholder: req.placeholder.clone(),
            confirm_label: req.confirm_label.clone(),
            password: req.password,
        }
    }
}

pub(in crate::pages::workspace) fn render_plugin_input_dialog(
    snapshot: PluginInputSnapshot,
    ctx: &Context,
    generation: u64,
    submit: Rc<dyn Fn(String)>,
    decision_slot: Option<&PromptDecisionSlot>,
) -> AnyView {
    if zgui::view::current_host().is_some() {
        install_stylesheet(PLUGIN_INPUT_SHEET, PLUGIN_INPUT_CSS);
    }

    let value = RwSignal::new_local(snapshot.initial.clone());
    let ime = ImeComposition::new();
    let settled = Rc::new(Cell::new(false));
    let input_node = NodeRef::new();

    if decision_slot.is_some() {
        let initial_text = snapshot.initial.clone();
        install_mount_focus(input_node, move |node| {
            node.focus();
            node.set_value(&initial_text);
            if !initial_text.is_empty() {
                node.set_selection(0..initial_text.len());
            }
        });
    }

    let confirm_label = Signal::stored_local(snapshot.confirm_label);
    let cancel_label = Signal::derive_local(|| i18n::text("operation-cancel"));
    let password = snapshot.password;
    let title = snapshot.title;
    let message = snapshot.message;
    let placeholder = snapshot.placeholder;

    let ctx_submit = ctx.clone();
    let submit_settled = Rc::clone(&settled);
    let submit_action: Rc<dyn Fn()> = Rc::new(move || {
        if submit_settled.get()
            || !ctx_submit
                .prompts()
                .is_current(generation, |p| matches!(p, Prompt::PluginInput(_)))
        {
            return;
        }
        submit_settled.set(true);
        let current = value.get_untracked();
        if ctx_submit
            .prompts()
            .close_if_current(generation, |p| matches!(p, Prompt::PluginInput(_)))
        {
            submit(current);
        }
    });

    let ctx_cancel = ctx.clone();
    let cancel_settled = settled;
    let cancel_action: Rc<dyn Fn()> = Rc::new(move || {
        if cancel_settled.get()
            || !ctx_cancel
                .prompts()
                .is_current(generation, |p| matches!(p, Prompt::PluginInput(_)))
        {
            return;
        }
        cancel_settled.set(true);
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
    let placeholder_sig = placeholder.map(Signal::stored_local);

    let field_view = if password {
        AnyView::new(view! {
            PasswordField(
                value = value,
                placeholder = placeholder_sig,
                leading_icon = None,
                node_ref = input_node,
                input_attrs = input_attrs,
            )
        })
    } else {
        AnyView::new(view! {
            InputField(
                value = value,
                placeholder = placeholder_sig,
                node_ref = input_node,
                input_attrs = input_attrs,
            )
        })
    };

    AnyView::new(view! {
        column(
            class = "gds-files-plugin-input",
            on:key_down = move |event| {
                handle_modal_root_key_down(&dialog_ime, dialog_cancel.as_ref(), decision_cb, event);
            },
        ) {
            DialogHeader {
                DialogTitle { {title} }
            }
            {message.map(|text| view! {
                text(class = "gds-files-plugin-input__message") { {text} }
            })}
            {field_view}
            DialogFooter {
                DialogActions(
                    primary_label = confirm_label,
                    primary_icon = IconName::Check,
                    cancel_label = cancel_label,
                    on_decision = decision_cb,
                )
            }
        }
    })
}
