//! Shared IME composition-state tracking for text inputs and window-root shortcut guards.

use std::{cell::Cell, rc::Rc};

use zgui::prelude::*;
use zgui::view::{EventCx, ListenerOptions, events};
use zgui::vocab::{ImeEvent, Key, NamedKey};

/// Event listeners that track IME composition state into `set_active` (`CAPTURE` phase on
/// `ImePreedit`/`ImeCommit`/`ImeEnd`, plus `FocusOut`), suitable for window-root containers that
/// guard global keyboard shortcuts while any descendant input is composing.
pub fn capture_ime_attrs(set_active: impl Fn(bool) + 'static) -> Attrs {
    let set_active: Rc<dyn Fn(bool)> = Rc::new(set_active);
    let preedit = Rc::clone(&set_active);
    let commit = Rc::clone(&set_active);
    let end = Rc::clone(&set_active);
    Attrs::new()
        .listener(
            events::IME_PREEDIT,
            ListenerOptions::CAPTURE,
            move |ev: &mut EventCx<'_, events::ImePreedit>| {
                if let ImeEvent::Preedit { text, .. } = &**ev {
                    preedit(!text.is_empty());
                }
            },
        )
        .listener(
            events::IME_COMMIT,
            ListenerOptions::CAPTURE,
            move |_: &mut EventCx<'_, events::ImeCommit>| commit(false),
        )
        .listener(
            events::IME_END,
            ListenerOptions::CAPTURE,
            move |_: &mut EventCx<'_, events::ImeEnd>| end(false),
        )
        .listener(
            events::FOCUS_OUT,
            ListenerOptions::DEFAULT,
            move |_: &mut EventCx<'_, events::FocusOut>| set_active(false),
        )
}

/// Tracks whether a text control has an active IME preedit/composition session.
///
/// Updates strictly on `ImeEvent::{Preedit, Commit, Disabled}` (never activating on bare
/// `ImeEvent::Enabled`, which Wayland emits on focus before any preedit begins) and resets on
/// `focus_out` so `Enter`/`Escape` shortcuts cannot get stuck when focus leaves mid-composition.
#[derive(Clone, Default)]
pub struct ImeComposition(Rc<Cell<bool>>);

impl ImeComposition {
    /// Creates a new inactive composition tracker.
    #[must_use]
    pub fn new() -> Self {
        Self(Rc::new(Cell::new(false)))
    }

    /// Returns whether an IME preedit session is currently active.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.0.get()
    }

    /// Clears any active composition state (for example on focus loss or dialog close).
    pub fn reset(&self) {
        self.0.set(false);
    }

    /// Returns a shared handle to the underlying composition flag.
    #[must_use]
    pub fn flag(&self) -> Rc<Cell<bool>> {
        Rc::clone(&self.0)
    }

    /// Updates composition state from a raw [`ImeEvent`].
    pub fn update(&self, event: &ImeEvent) {
        let active = matches!(event, ImeEvent::Preedit { text, .. } if !text.is_empty());
        self.0.set(active);
    }

    /// Event listeners tracking `ImePreedit`, `ImeCommit`, `ImeEnd`, and `FocusOut` on the target
    /// control itself.
    #[must_use]
    pub fn attrs(&self) -> Attrs {
        let preedit = self.clone();
        let commit = self.clone();
        let end = self.clone();
        let blur = self.clone();
        Attrs::new()
            .listener(
                events::IME_PREEDIT,
                ListenerOptions::DEFAULT,
                move |ev: &mut EventCx<'_, events::ImePreedit>| {
                    preedit.update(ev);
                },
            )
            .listener(
                events::IME_COMMIT,
                ListenerOptions::DEFAULT,
                move |_: &mut EventCx<'_, events::ImeCommit>| {
                    commit.reset();
                },
            )
            .listener(
                events::IME_END,
                ListenerOptions::DEFAULT,
                move |_: &mut EventCx<'_, events::ImeEnd>| {
                    end.reset();
                },
            )
            .listener(
                events::FOCUS_OUT,
                ListenerOptions::DEFAULT,
                move |_: &mut EventCx<'_, events::FocusOut>| {
                    blur.reset();
                },
            )
    }

    /// Capture-phase event listeners tracking descendant IME composition for a container element.
    #[must_use]
    pub fn capture_attrs(&self) -> Attrs {
        let flag = self.flag();
        capture_ime_attrs(move |active| flag.set(active))
    }

    /// Event listeners tracking IME composition plus an IME-guarded `KEY_DOWN` handler.
    #[must_use]
    pub fn key_down_attrs(
        &self,
        handler: impl Fn(&mut EventCx<'_, events::KeyDown>) + 'static,
    ) -> Attrs {
        let ime = self.clone();
        self.attrs().listener(
            events::KEY_DOWN,
            ListenerOptions::DEFAULT,
            move |event: &mut EventCx<'_, events::KeyDown>| {
                if ime.is_active() {
                    return;
                }
                handler(event);
            },
        )
    }

    /// Event listeners tracking IME composition plus `Enter` (submit) and `Escape` (cancel)
    /// shortcuts while no IME preedit is active.
    #[must_use]
    pub fn submit_cancel_attrs(
        &self,
        strict_enter_modifiers: bool,
        on_submit: impl Fn() + 'static,
        on_cancel: impl Fn() + 'static,
    ) -> Attrs {
        self.key_down_attrs(move |event| {
            let enter_mods_ok = if strict_enter_modifiers {
                event.modifiers.is_empty()
            } else {
                !event.modifiers.control() && !event.modifiers.alt() && !event.modifiers.meta()
            };
            if event.key == Key::Named(NamedKey::Enter) && enter_mods_ok {
                event.prevent_default();
                event.stop_propagation();
                on_submit();
            } else if event.key == Key::Named(NamedKey::Escape) && event.modifiers.is_empty() {
                event.prevent_default();
                event.stop_propagation();
                on_cancel();
            }
        })
    }
}

#[cfg(test)]
mod tests;
