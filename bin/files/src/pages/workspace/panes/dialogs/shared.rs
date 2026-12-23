//! Shared modal dialog keyboard routing, decision registration, and field-error clearing helpers.

use std::rc::Rc;

use gds::ui::feedback::dialog::{DialogDecision, handle_dialog_key_down};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RenderEffect, RwSignal, UnsyncCallback, on_cleanup_local};
use zgui::view::{EventCx, events};
use zgui::vocab::{Key, NamedKey};

use crate::pages::workspace::{panes::ImeComposition, state::name_form::PromptDecisionSlot};

/// Builds a submit/cancel [`DialogDecision`] callback guarded by `ime` and registers it with
/// `decision_slot` when the dialog is active.
pub(super) fn register_submit_cancel_decision(
    ime: &ImeComposition,
    decision_slot: Option<&PromptDecisionSlot>,
    on_submit: Rc<dyn Fn()>,
    on_cancel: Rc<dyn Fn()>,
) -> UnsyncCallback<DialogDecision> {
    let decision_ime = ime.clone();
    let decision_cb = UnsyncCallback::new(move |decision: DialogDecision| {
        if decision_ime.is_active() {
            return;
        }
        match decision {
            DialogDecision::Confirm => on_submit(),
            DialogDecision::Cancel | DialogDecision::Dismiss => on_cancel(),
        }
    });
    if let Some(slot) = decision_slot {
        slot.register(false, Some(ime.flag()), decision_cb);
    }
    decision_cb
}

/// Returns IME listeners plus a `KEY_DOWN` handler mapping `Enter` -> submit, `Escape` -> cancel,
/// and dialog mnemonic shortcuts -> `decision_cb`.
pub(super) fn dialog_input_attrs(
    ime: &ImeComposition,
    on_submit: Rc<dyn Fn()>,
    on_cancel: Rc<dyn Fn()>,
    decision_cb: UnsyncCallback<DialogDecision>,
) -> Attrs {
    ime.key_down_attrs(move |event| {
        if event.key == Key::Named(NamedKey::Enter)
            && !event.modifiers.control()
            && !event.modifiers.alt()
            && !event.modifiers.meta()
        {
            event.prevent_default();
            event.stop_propagation();
            on_submit();
        } else if event.key == Key::Named(NamedKey::Escape) {
            event.prevent_default();
            event.stop_propagation();
            on_cancel();
        } else {
            handle_dialog_key_down(false, decision_cb, event);
        }
    })
}

/// Handles `Escape` and dialog mnemonic keys on a modal dialog root container while respecting
/// active IME composition.
pub(super) fn handle_modal_root_key_down(
    ime: &ImeComposition,
    on_cancel: &dyn Fn(),
    decision_cb: UnsyncCallback<DialogDecision>,
    event: &mut EventCx<'_, events::KeyDown>,
) {
    if ime.is_active() {
        return;
    }
    if event.key == Key::Named(NamedKey::Escape) {
        event.prevent_default();
        event.stop_propagation();
        on_cancel();
        return;
    }
    handle_dialog_key_down(false, decision_cb, event);
}

/// Clears `error` whenever the reactive value read by `watch` changes after initial mount.
pub(super) fn install_clear_error_on_change<T: PartialEq + 'static>(
    watch: impl Fn() -> T + 'static,
    error: RwSignal<Option<String>, LocalStorage>,
) {
    let effect = RenderEffect::new(move |prev: Option<T>| {
        let current = watch();
        if prev.as_ref() != Some(&current) && prev.is_some() {
            error.set(None);
        }
        current
    });
    on_cleanup_local(move || drop(effect));
}
