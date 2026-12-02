//! Shared IME composition-state tracker for workspace text inputs.

use std::{cell::Cell, rc::Rc};

use zgui::prelude::*;
use zgui::view::{EventCx, ListenerOptions, events};
use zgui::vocab::ImeEvent;

/// Tracks whether a text control has an active IME preedit/composition session.
///
/// Updates strictly on `ImeEvent::{Preedit, Commit, Disabled}` (never activating on bare
/// `ImeEvent::Enabled`, which Wayland emits on focus before any preedit begins) and resets on
/// `focus_out` so `Enter`/`Escape` shortcuts cannot get stuck when focus leaves mid-composition.
#[derive(Clone, Default)]
pub(in crate::pages::workspace) struct ImeComposition(Rc<Cell<bool>>);

impl ImeComposition {
    pub(in crate::pages::workspace) fn new() -> Self {
        Self(Rc::new(Cell::new(false)))
    }

    pub(in crate::pages::workspace) fn is_active(&self) -> bool {
        self.0.get()
    }

    pub(in crate::pages::workspace) fn reset(&self) {
        self.0.set(false);
    }

    pub(in crate::pages::workspace) fn flag(&self) -> Rc<Cell<bool>> {
        Rc::clone(&self.0)
    }

    pub(in crate::pages::workspace) fn update(&self, event: &ImeEvent) {
        let active = matches!(event, ImeEvent::Preedit { text, .. } if !text.is_empty());
        self.0.set(active);
    }

    /// Event listeners tracking `ImePreedit`, `ImeCommit`, `ImeEnd`, and `FocusOut`.
    pub(in crate::pages::workspace) fn attrs(&self) -> Attrs {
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
}

#[cfg(test)]
mod tests;
