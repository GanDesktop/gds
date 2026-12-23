//! Modal passphrase dialog for unlocking encrypted LUKS / UDisks2 volumes.

use std::{cell::Cell, rc::Rc};

use gds::service::remote::keyring;
use gds::t;
use gds::ui::feedback::dialog::{
    DialogActionsProps, DialogFooterProps, DialogHeaderProps, DialogTitleProps,
};
use gds::ui::field::PasswordFieldProps;
use gds::ui::forms::checkbox::bool_binding;
use gds::ui::{CheckboxProps, IconName, IconProps, ImeComposition, support::install_mount_focus};
use zgui::prelude::*;
use zgui::reactive::{RwSignal, Signal, on_cleanup_local, spawn_local};
use zgui::view::install_stylesheet;
use zgui::vocab::Role;
use zgui::{include_css, view};

use super::shared::{
    dialog_input_attrs, handle_modal_root_key_down, install_clear_error_on_change,
    register_submit_cancel_decision,
};
use crate::pages::workspace::state::{
    context::Context,
    model::{Prompt, UnlockSubmission, UnlockVolumeRequest},
    name_form::PromptDecisionSlot,
};
use crate::shared::i18n;

const UNLOCK_VOLUME_SHEET: &str = "gds-files-unlock-volume";
const UNLOCK_VOLUME_CSS: &str = include_css!("unlock_volume.css");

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
    let ime = ImeComposition::new();
    let settled = Rc::new(Cell::new(false));
    let alive = Rc::new(Cell::new(true));
    let input_node = NodeRef::new();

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
        install_mount_focus(input_node, |node| node.focus());
    }

    install_clear_error_on_change(move || passphrase.get(), error);

    let title = i18n::text("device-unlock-title");
    let message = t!("device-unlock-message", name = request.volume.name.clone());
    let placeholder = i18n::text("device-unlock-passphrase-placeholder");
    let confirm_label = Signal::derive_local(|| i18n::text("device-unlock-confirm"));
    let cancel_label = Signal::derive_local(|| i18n::text("operation-cancel"));
    let invalid = Signal::derive_local(move || error.with(Option::is_some));

    let remember_disabled =
        Signal::derive_local(move || !has_uuid || keyring_available.get() == Some(false));
    let remember_checked = bool_binding(
        Signal::derive_local(move || {
            has_uuid && remember.get() && keyring_available.get() != Some(false)
        }),
        move |next: bool| {
            remember.set(next);
        },
    );

    let ctx_submit = ctx.clone();
    let submit_fn = request.submit;
    let submit_settled = Rc::clone(&settled);
    let submit_action: Rc<dyn Fn()> = Rc::new(move || {
        if submit_settled.get()
            || !ctx_submit
                .prompts()
                .is_current(generation, |p| !matches!(p, Prompt::Closed))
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
        if ctx_submit
            .prompts()
            .close_if_current(generation, |p| !matches!(p, Prompt::Closed))
        {
            submit_fn(UnlockSubmission {
                passphrase: secret,
                remember_in_keyring: save,
            });
        }
    });

    let ctx_cancel = ctx.clone();
    let cancel_settled = settled;
    let cancel_action: Rc<dyn Fn()> = Rc::new(move || {
        if cancel_settled.get()
            || !ctx_cancel
                .prompts()
                .is_current(generation, |p| !matches!(p, Prompt::Closed))
        {
            return;
        }
        cancel_settled.set(true);
        passphrase.set(String::new());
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
            class = "gds-files-unlock-volume",
            on:key_down = move |event| {
                handle_modal_root_key_down(&dialog_ime, dialog_cancel.as_ref(), decision_cb, event);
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
            PasswordField(
                value = passphrase,
                placeholder = placeholder,
                leading_icon = None,
                invalid = invalid,
                node_ref = input_node,
                input_attrs = input_attrs,
            )
            column(class = "gds-files-unlock-volume__keyring") {
                Checkbox(
                    checked = remember_checked,
                    disabled = remember_disabled,
                    label = i18n::text("device-unlock-remember"),
                ) {}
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
