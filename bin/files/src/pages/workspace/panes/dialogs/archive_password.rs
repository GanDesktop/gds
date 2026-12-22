//! Modal password dialog for opening or previewing encrypted archives.

use std::{cell::Cell, rc::Rc};

use gds::ui::feedback::dialog::{
    DialogActionsProps, DialogDecision, DialogFooterProps, DialogHeaderProps, DialogTitleProps,
    handle_dialog_key_down,
};
use gds::ui::field::PasswordFieldProps;
use gds::ui::{IconName, IconProps};
use zgui::prelude::*;
use zgui::reactive::{RenderEffect, RwSignal, Signal, UnsyncCallback, on_cleanup_local};
use zgui::view::{EventCx, ListenerOptions, events, install_stylesheet};
use zgui::vocab::{Key, NamedKey, Role};
use zgui::{include_css, view};

use crate::pages::workspace::{
    panes::ImeComposition,
    state::{context::Context, model::Prompt, name_form::PromptDecisionSlot},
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
        let focus_effect = RenderEffect::new(move |mounted_before: Option<bool>| {
            let mounted = input_node.get().is_some();
            if mounted && mounted_before != Some(true) {
                input_node.focus();
            }
            mounted
        });
        on_cleanup_local(move || drop(focus_effect));
    }

    let clear_error_effect = RenderEffect::new(move |prev: Option<String>| {
        let current = password.get();
        if prev.as_deref() != Some(current.as_str()) && prev.is_some() {
            error.set(None);
        }
        current
    });
    on_cleanup_local(move || drop(clear_error_effect));

    let title = i18n::text_untracked("archive-password-title");
    let message = gds::t_untracked!("archive-password-message", name = snapshot.archive_name);
    let placeholder = i18n::text_untracked("archive-password-placeholder");
    let confirm_label = Signal::derive_local(|| i18n::text("archive-password-unlock"));
    let cancel_label = Signal::derive_local(|| i18n::text("operation-cancel"));
    let invalid = Signal::derive_local(move || error.with(Option::is_some));

    let ctx_submit = ctx.clone();
    let submit_settled = Rc::clone(&settled);
    let submit_action = Rc::new(move || {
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
    let cancel_action = Rc::new(move || {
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

    AnyView::new(view! {
        column(
            class = "gds-files-archive-password",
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
