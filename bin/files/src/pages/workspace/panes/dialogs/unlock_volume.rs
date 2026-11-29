//! Modal passphrase dialog for unlocking encrypted LUKS / UDisks2 volumes.

use std::{cell::Cell, rc::Rc};

use gds::service::remote::keyring;
use gds::t;
use gds::ui::feedback::dialog::{
    DialogActionsProps, DialogDecision, DialogFooterProps, DialogHeaderProps, DialogTitleProps,
    handle_dialog_key_down,
};
use gds::ui::{IconName, IconProps};
use zgui::prelude::*;
use zgui::reactive::{
    RenderEffect, RwSignal, Signal, UnsyncCallback, on_cleanup_local, spawn_local,
};
use zgui::view::install_stylesheet;
use zgui::vocab::{ImeEvent, Key, NamedKey, Role};
use zgui::{css, view};
use zgui_ui::{CheckboxProps, Checked, InputProps, LabelProps};
use zgui_ui_primitives::Binding;

use crate::pages::workspace::state::{
    context::Context,
    model::{Prompt, UnlockSubmission, UnlockVolumeRequest},
    name_form::PromptDecisionSlot,
};
use crate::shared::i18n;

const UNLOCK_VOLUME_SHEET: &str = "gds-files-unlock-volume";
const UNLOCK_VOLUME_CSS: &str = css!(
    r#"
    .gds-files-unlock-volume {
        display: flex;
        flex-direction: column;
        gap: 12px;
        width: 100%;
        min-width: 0px;
    }

    .gds-files-unlock-volume__title-row {
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 8px;
        min-width: 0px;
    }

    .gds-files-unlock-volume__title-icon {
        flex-shrink: 0;
        color: var(--gds-foreground);
    }

    .gds-files-unlock-volume__message {
        margin: 0px;
        color: var(--gds-muted-foreground);
        font-size: var(--gds-text-sm, 14px);
    }

    .gds-files-unlock-volume__keyring {
        display: flex;
        flex-direction: column;
        gap: 4px;
    }

    .gds-files-unlock-volume__remember {
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 8px;
    }

    .gds-files-unlock-volume__hint {
        margin: 0px;
        color: var(--gds-muted-foreground);
        font-size: var(--gds-text-xs, 12px);
    }

    .gds-files-unlock-volume__error {
        margin: 0px;
        color: var(--gds-error);
        font-size: var(--gds-text-xs, 12px);
    }
    "#
);

pub(in crate::pages::workspace) fn render_unlock_volume_dialog(
    request: UnlockVolumeRequest,
    ctx: &Context,
    generation: u64,
    decision_slot: Option<&PromptDecisionSlot>,
) -> AnyView {
    if zgui::view::current_host().is_some() {
        install_stylesheet(UNLOCK_VOLUME_SHEET, UNLOCK_VOLUME_CSS);
    }

    let passphrase = RwSignal::new_local(String::new());
    let remember = RwSignal::new_local(false);
    let error = RwSignal::new_local(request.initial_error);
    let has_uuid = request.volume.crypto_uuid.is_some();
    let keyring_available = RwSignal::new_local(Option::<bool>::None);
    let composing = Rc::new(Cell::new(false));
    let settled = Rc::new(Cell::new(false));
    let alive = Rc::new(Cell::new(true));
    let input_node = NodeRef::new();
    let checkbox_ref = NodeRef::new();
    let checkbox_label_ref = NodeRef::new();

    {
        let alive_cleanup = Rc::clone(&alive);
        on_cleanup_local(move || alive_cleanup.set(false));
    }

    if has_uuid && decision_slot.is_some() {
        let probe_owner = ctx.scope().named_child("Check system keyring availability");
        let task = probe_owner
            .spawn_cancellable_named("Check system keyring availability", async {
                keyring::is_available().await
            });
        let alive_probe = Rc::clone(&alive);
        drop(spawn_local(async move {
            let result = task.await;
            if !alive_probe.get() {
                return;
            }
            if let Ok(available) = result {
                keyring_available.set(Some(available));
                if !available {
                    remember.set(false);
                }
            }
        }));
        on_cleanup_local(move || drop(probe_owner));
    }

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
        let current = passphrase.get();
        if prev.as_deref() != Some(current.as_str()) && prev.is_some() {
            error.set(None);
        }
        current
    });
    on_cleanup_local(move || drop(clear_error_effect));

    let title = i18n::text("device-unlock-title");
    let message = t!("device-unlock-message", name = request.volume.name.clone());
    let placeholder = i18n::text("device-unlock-passphrase-placeholder");
    let confirm_label = Signal::derive_local(|| i18n::text("device-unlock-confirm"));
    let cancel_label = Signal::derive_local(|| i18n::text("operation-cancel"));
    let invalid = Signal::derive_local(move || error.with(Option::is_some));

    let remember_disabled =
        Signal::derive_local(move || !has_uuid || keyring_available.get() == Some(false));
    let remember_checked = Binding::controlled(
        Signal::derive_local(move || {
            if has_uuid && remember.get() && keyring_available.get() != Some(false) {
                Checked::Yes
            } else {
                Checked::No
            }
        }),
        move |next: Checked| {
            remember.set(matches!(next, Checked::Yes));
        },
    );

    let ctx_submit = ctx.clone();
    let submit_fn = request.submit;
    let submit_settled = Rc::clone(&settled);
    let submit_action = Rc::new(move || {
        if submit_settled.get()
            || ctx_submit.0.prompt_generation.get_untracked() != generation
            || matches!(ctx_submit.0.prompt.get_untracked(), Prompt::Closed)
        {
            return;
        }
        let secret = passphrase.get_untracked();
        if secret.is_empty() {
            error.set(Some(i18n::text_untracked(
                "device-unlock-passphrase-required",
            )));
            input_node.focus();
            return;
        }
        let save = has_uuid
            && keyring_available.get_untracked() != Some(false)
            && remember.get_untracked();
        submit_settled.set(true);
        error.set(None);
        passphrase.set(String::new());
        ctx_submit.0.prompt.set(Prompt::Closed);
        submit_fn(UnlockSubmission {
            passphrase: secret,
            remember_in_keyring: save,
        });
    });

    let ctx_cancel = ctx.clone();
    let cancel_settled = settled;
    let cancel_action = Rc::new(move || {
        if cancel_settled.get()
            || ctx_cancel.0.prompt_generation.get_untracked() != generation
            || matches!(ctx_cancel.0.prompt.get_untracked(), Prompt::Closed)
        {
            return;
        }
        cancel_settled.set(true);
        passphrase.set(String::new());
        ctx_cancel.cancel_prompt();
    });

    let decision_submit = Rc::clone(&submit_action);
    let decision_cancel = Rc::clone(&cancel_action);
    let decision_composing = Rc::clone(&composing);
    let decision_cb = UnsyncCallback::new(move |decision: DialogDecision| {
        if decision_composing.get() {
            return;
        }
        match decision {
            DialogDecision::Confirm => decision_submit(),
            DialogDecision::Cancel | DialogDecision::Dismiss => decision_cancel(),
        }
    });

    if let Some(slot) = decision_slot {
        slot.register(false, Some(Rc::clone(&composing)), decision_cb);
    }

    let key_submit = submit_action;
    let key_cancel = Rc::clone(&cancel_action);
    let key_composing = Rc::clone(&composing);
    let start_composing = Rc::clone(&composing);
    let preedit_composing = Rc::clone(&composing);
    let commit_composing = Rc::clone(&composing);
    let end_composing = Rc::clone(&composing);
    let blur_composing = composing;

    let dialog_cancel = cancel_action;
    let dialog_composing = Rc::clone(&blur_composing);

    AnyView::new(view! {
        column(
            class = "gds-files-unlock-volume",
            on:key_down = move |event| {
                if dialog_composing.get() {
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
                row(class = "gds-files-unlock-volume__title-row") {
                    Icon(
                        name = IconName::Lock,
                        size = 18.0,
                        class = "gds-files-unlock-volume__title-icon",
                    )
                    DialogTitle { {title} }
                }
            }
            text(class = "gds-files-unlock-volume__message") { {message} }
            Input(
                value = passphrase,
                placeholder = placeholder,
                secure = true,
                invalid = invalid,
                node_ref = input_node,
                on:ime_start = move |_| start_composing.set(true),
                on:ime_preedit = move |event| {
                    let active = match &**event {
                        ImeEvent::Preedit { text, .. } => !text.is_empty(),
                        _ => event.is_composing(),
                    };
                    preedit_composing.set(active);
                },
                on:ime_commit = move |_| commit_composing.set(false),
                on:ime_end = move |_| end_composing.set(false),
                on:focus_out = move |_| blur_composing.set(false),
                on:key_down = move |event| {
                    if key_composing.get() {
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
            ) {}
            column(class = "gds-files-unlock-volume__keyring") {
                row(class = "gds-files-unlock-volume__remember") {
                    Checkbox(
                        node_ref = checkbox_ref,
                        checked = remember_checked,
                        disabled = remember_disabled,
                        labelled_by = checkbox_label_ref,
                    )
                    Label(node_ref = checkbox_label_ref, control = checkbox_ref) {
                        {i18n::text("device-unlock-remember")}
                    }
                }
                {move || {
                    if !has_uuid {
                        Some(
                            view! {
                                text(class = "gds-files-unlock-volume__hint") {
                                    {i18n::text("device-unlock-remember-no-uuid")}
                                }
                            }
                            .into_view(),
                        )
                    } else if keyring_available.get() == Some(false) {
                        Some(
                            view! {
                                text(class = "gds-files-unlock-volume__hint") {
                                    {i18n::text("device-keyring-unavailable")}
                                }
                            }
                            .into_view(),
                        )
                    } else {
                        None
                    }
                }}
            }
            {move || error.get().map(|text| view! {
                text(
                    class = "gds-files-unlock-volume__error",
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
