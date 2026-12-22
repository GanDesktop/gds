//! Modal text/password input dialog used by JS plugins via `api.ui.prompt(...)`.

use std::{cell::Cell, rc::Rc};

use gds::ui::IconName;
use gds::ui::feedback::dialog::{
    DialogActionsProps, DialogDecision, DialogFooterProps, DialogHeaderProps, DialogTitleProps,
    handle_dialog_key_down,
};
use gds::ui::field::{InputFieldProps, PasswordFieldProps};
use zgui::prelude::*;
use zgui::reactive::{RenderEffect, RwSignal, Signal, UnsyncCallback, on_cleanup_local};
use zgui::view::{EventCx, ListenerOptions, events, install_stylesheet};
use zgui::vocab::{Key, NamedKey};
use zgui::{include_css, view};

use crate::pages::workspace::{
    panes::ImeComposition,
    state::{
        context::Context,
        model::{PluginInputRequest, Prompt},
        name_form::PromptDecisionSlot,
    },
};
use crate::shared::i18n;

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
        let focus_effect = RenderEffect::new(move |mounted_before: Option<bool>| {
            let mounted = input_node.get().is_some();
            if mounted && mounted_before != Some(true) {
                input_node.focus();
                input_node.set_value(&initial_text);
                if !initial_text.is_empty() {
                    input_node.set_selection(0..initial_text.len());
                }
            }
            mounted
        });
        on_cleanup_local(move || drop(focus_effect));
    }

    let confirm_label = Signal::stored_local(snapshot.confirm_label);
    let cancel_label = Signal::derive_local(|| i18n::text("operation-cancel"));
    let password = snapshot.password;
    let title = snapshot.title;
    let message = snapshot.message;
    let placeholder = snapshot.placeholder;

    let ctx_submit = ctx.clone();
    let submit_settled = Rc::clone(&settled);
    let submit_action = Rc::new(move || {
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
    let cancel_action = Rc::new(move || {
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

    let decision_submit = Rc::clone(&submit_action);
    let decision_cancel = Rc::clone(&cancel_action);
    let decision_ime = ime.clone();
    let decision_cb = UnsyncCallback::new(move |decision: DialogDecision| {
        if decision_ime.is_active() {
            return;
        }
        match decision {
            DialogDecision::Confirm => decision_submit(),
            DialogDecision::Cancel | DialogDecision::Dismiss => decision_cancel(),
        }
    });

    if let Some(slot) = decision_slot {
        slot.register(false, Some(ime.flag()), decision_cb);
    }

    let key_submit = submit_action;
    let key_cancel = Rc::clone(&cancel_action);
    let key_ime = ime.clone();
    let input_attrs = ime.attrs().listener(
        events::KEY_DOWN,
        ListenerOptions::DEFAULT,
        move |event: &mut EventCx<'_, events::KeyDown>| {
            if key_ime.is_active() {
                return;
            }
            if event.key == Key::Named(NamedKey::Enter)
                && !event.modifiers.control()
                && !event.modifiers.alt()
                && !event.modifiers.meta()
            {
                event.prevent_default();
                event.stop_propagation();
                key_submit();
            } else if event.key == Key::Named(NamedKey::Escape) {
                event.prevent_default();
                event.stop_propagation();
                key_cancel();
            } else {
                handle_dialog_key_down(false, decision_cb, event);
            }
        },
    );
    let dialog_cancel = cancel_action;
    let dialog_ime = ime;

    let field_view = if password {
        match placeholder {
            Some(ph) => AnyView::new(view! {
                PasswordField(
                    value = value,
                    placeholder = ph,
                    leading_icon = None,
                    node_ref = input_node,
                    input_attrs = input_attrs,
                )
            }),
            None => AnyView::new(view! {
                PasswordField(
                    value = value,
                    leading_icon = None,
                    node_ref = input_node,
                    input_attrs = input_attrs,
                )
            }),
        }
    } else {
        match placeholder {
            Some(ph) => AnyView::new(view! {
                InputField(
                    value = value,
                    placeholder = ph,
                    node_ref = input_node,
                    input_attrs = input_attrs,
                )
            }),
            None => AnyView::new(view! {
                InputField(
                    value = value,
                    node_ref = input_node,
                    input_attrs = input_attrs,
                )
            }),
        }
    };

    AnyView::new(view! {
        column(
            class = "gds-files-plugin-input",
            on:key_down = move |event| {
                if dialog_ime.is_active() {
                    return;
                }
                if event.key == Key::Named(NamedKey::Escape) {
                    event.prevent_default();
                    event.stop_propagation();
                    dialog_cancel();
                    return;
                }
                handle_dialog_key_down(false, decision_cb, event);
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
