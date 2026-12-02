//! Modal dialog host and view rendering for remote server connection and host-key prompts.

pub(super) mod form;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gds::{
    i18n,
    service::remote::Protocol,
    ui::{
        IconName,
        dialog::{
            DialogActionsProps, DialogDecision, DialogDescriptionProps, DialogFooterProps,
            DialogHeaderProps, DialogSize, DialogTitleProps, ModalDialogProps,
            handle_dialog_key_down,
        },
    },
};
use zgui::prelude::*;
use zgui::reactive::{RenderEffect, Signal, UnsyncCallback, on_cleanup_local};
use zgui::view::{
    EventCx, ListenerGuard, ListenerOptions, current_host, events, install_stylesheet,
};
use zgui::{css, view};
use zgui_ui::overlay::OverlayState;
use zgui_ui_primitives::Binding;

#[cfg(test)]
use form::InitialAuth;

use super::model::Intent;
#[cfg(test)]
use super::workflow::Attempt;
use super::workflow::{DepartingView, DialogState, State};

const DIALOG_SHEET: &str = "gds-files-connect-dialog";
const DIALOG_CSS: &str = css!(
    r#"
    .gds-connect-dialog__key-scope {
        width: 100%;
        min-width: 0;
    }

    .gds-connect-dialog__error {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-error);
    }

    .gds-connect-dialog__body {
        display: flex;
        flex-direction: column;
        gap: 12px;
        width: 100%;
        min-width: 0;
    }

    .gds-connect-dialog__host-key {
        white-space: pre-wrap;
        word-break: break-all;
        font-family: var(--gds-font-mono, monospace);
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-muted-foreground);
    }
    "#
);

fn install_connect_dialog_stylesheet() {
    if current_host().is_some() {
        install_stylesheet(DIALOG_SHEET, DIALOG_CSS);
    }
}

#[derive(Clone)]
pub(crate) struct Connector(pub(super) Rc<State>);

impl Connector {
    pub fn view(&self) -> AnyView {
        install_connect_dialog_stylesheet();
        let dialog_state = self.0.dialog;
        let state_ref = Rc::clone(&self.0);
        let open = Signal::derive_local(move || dialog_state.get().is_modal_open());
        let host_key_state = Rc::clone(&self.0);
        let is_host_key = Signal::derive_local(move || {
            let current = dialog_state.get();
            if current.is_modal_open() {
                current.is_host_key()
            } else {
                host_key_state.is_departing_host_key()
            }
        });
        let confirm_disabled = Signal::derive_local(move || match dialog_state.get() {
            DialogState::Form { form, .. } => !form.ready(),
            DialogState::Connecting {
                challenge: Some(_), ..
            } => false,
            DialogState::Closed
            | DialogState::Connecting {
                challenge: None, ..
            } => true,
        });

        let decision_connector = self.clone();
        let settled_generation: Rc<Cell<Option<u64>>> = Rc::new(Cell::new(None));
        let on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
            let current = decision_connector.0.dialog.get_untracked();
            if !current.is_modal_open() {
                return;
            }
            let generation = decision_connector.0.departing_generation();
            if settled_generation.get() == Some(generation) {
                return;
            }
            match decision {
                DialogDecision::Confirm => {
                    decision_connector.confirm_action();
                    if !decision_connector.0.dialog.get_untracked().is_modal_open() {
                        settled_generation.set(Some(generation));
                    }
                }
                DialogDecision::Cancel | DialogDecision::Dismiss => {
                    settled_generation.set(Some(generation));
                    decision_connector.cancel();
                }
            }
        });

        let modal_generation = self.0.departing_generation;
        let modal_generation_signal = Signal::derive_local(move || modal_generation.get());
        let modal_decision = on_decision;
        let key_decision = on_decision;
        let connector = self.clone();

        AnyView::new(view! {
            ModalDialog(
                open = Binding::controlled(open, |_| {}),
                size = DialogSize::Md,
                disabled = Signal::stored_local(true),
                close_on_confirm = false,
                generation = modal_generation_signal,
                on_decision = modal_decision,
                class = "gds-connect-dialog",
                attr:data-host-key = move || is_host_key.get().then(|| "true".to_owned()),
            ) {
                {{
                    if let Some(overlay) = OverlayState::current() {
                        let content_node = overlay.content();
                        let guard_slot: Rc<RefCell<Option<ListenerGuard>>> =
                            Rc::new(RefCell::new(None));
                        let guard_watch = Rc::clone(&guard_slot);
                        let mount_generation = state_ref.departing_generation();
                        let key_state = Rc::clone(&state_ref);
                        let attach_fx = RenderEffect::new(move |_| {
                            if content_node.get().is_none() || guard_watch.borrow().is_some() {
                                return;
                            }
                            let key_state = Rc::clone(&key_state);
                            let guard = content_node.listen(
                                events::KEY_DOWN,
                                ListenerOptions::CAPTURE,
                                move |ev: &mut EventCx<'_, events::KeyDown>| {
                                    if key_state.departing_generation() != mount_generation {
                                        return;
                                    }
                                    handle_dialog_key_down(
                                        confirm_disabled.get_untracked(),
                                        key_decision,
                                        ev,
                                    );
                                },
                            );
                            *guard_watch.borrow_mut() = guard;
                        });
                        let departing_cleanup = Rc::clone(&state_ref);
                        on_cleanup_local(move || {
                            drop(attach_fx);
                            drop(guard_slot.borrow_mut().take());
                            departing_cleanup.clear_departing_if_matching(mount_generation);
                        });
                    }
                    view! {
                        column(class = "gds-connect-dialog__key-scope") {
                            {render_dialog(connector.clone(), Rc::clone(&state_ref), on_decision)}
                        }
                    }
                }}
            }
        })
    }
}

fn render_dialog(
    connector: Connector,
    state_ref: Rc<State>,
    on_decision: UnsyncCallback<DialogDecision>,
) -> AnyView {
    let dialog_state = connector.0.dialog;
    AnyView::new(move || {
        let current = dialog_state.get();
        match current {
            DialogState::Form {
                form,
                attempt,
                error,
            } => {
                let forget = connector.clone();
                let ready_form = form.clone();
                let (title, label, primary_icon) = match attempt.intent {
                    Intent::Add => ("remote-add-location", "remote-add", IconName::Plus),
                    Intent::Open => ("remote-connect", "remote-connect-action", IconName::Plug),
                };
                let cancel_label = Signal::derive_local(|| i18n::text("operation-cancel"));
                AnyView::new(view! {
                    column(class = "gds-connect-dialog__body") {
                        DialogHeader {
                            DialogTitle {{i18n::text(title)}}
                        }
                        {form.view(
                            true,
                            move || on_decision.run(DialogDecision::Confirm),
                            move || forget.forget_form_credentials(),
                        )}
                        {error.map(|message| view! {
                            text(class = "gds-connect-dialog__error") {{message}}
                        }.into_view())}
                        DialogFooter {
                            DialogActions(
                                primary_label = i18n::text(label),
                                primary_icon = primary_icon,
                                cancel_label = cancel_label,
                                disabled = Signal::derive_local(move || !ready_form.ready()),
                                on_decision = on_decision,
                            )
                        }
                    }
                })
            }
            DialogState::Connecting {
                challenge: Some(challenge),
                ..
            } => {
                let title = if challenge.changed {
                    "remote-host-changed"
                } else {
                    "remote-host-new"
                };
                let cancel_label = Signal::derive_local(|| i18n::text("operation-cancel"));
                AnyView::new(view! {
                    column(class = "gds-connect-dialog__body") {
                        DialogHeader {
                            DialogTitle {{i18n::text(title)}}
                            DialogDescription(class = "gds-connect-dialog__host-key") {
                                {challenge.description}
                            }
                        }
                        DialogFooter {
                            DialogActions(
                                primary_label = i18n::text("remote-host-trust"),
                                primary_icon = IconName::Check,
                                cancel_label = cancel_label,
                                on_decision = on_decision,
                            )
                        }
                    }
                })
            }
            DialogState::Closed
            | DialogState::Connecting {
                challenge: None, ..
            } => match state_ref.departing_view() {
                None => AnyView::new(()),
                Some(DepartingView::Form {
                    intent,
                    protocol,
                    error,
                }) => {
                    let title = match intent {
                        Intent::Add => "remote-add-location",
                        Intent::Open => "remote-connect",
                    };
                    let subtitle = protocol.map(|proto| match proto {
                        Protocol::Sftp => "SFTP",
                        Protocol::Smb => "SMB",
                    });
                    AnyView::new(view! {
                        column(class = "gds-connect-dialog__body") {
                            DialogHeader {
                                DialogTitle {{i18n::text(title)}}
                                {subtitle.map(|text_label| view! {
                                    DialogDescription {{text_label}}
                                }.into_view())}
                            }
                            {error.map(|message| view! {
                                text(class = "gds-connect-dialog__error") {{message}}
                            }.into_view())}
                        }
                    })
                }
                Some(DepartingView::HostKey {
                    changed,
                    description,
                }) => {
                    let title = if changed {
                        "remote-host-changed"
                    } else {
                        "remote-host-new"
                    };
                    AnyView::new(view! {
                        column(class = "gds-connect-dialog__body") {
                            DialogHeader {
                                DialogTitle {{i18n::text(title)}}
                                DialogDescription(class = "gds-connect-dialog__host-key") {
                                    {description}
                                }
                            }
                        }
                    })
                }
            },
        }
    })
}

#[cfg(test)]
mod tests;
