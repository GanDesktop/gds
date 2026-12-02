//! FIFO modal prompt queue and conflict/confirm/name/unlock prompt helpers on [`Context`].

use std::{
    cell::RefCell,
    collections::VecDeque,
    ffi::OsString,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

use zgui::prelude::*;

use super::Context;
use crate::{
    entities::location::volumes,
    pages::workspace::state::{
        model::{
            ConfirmOptions, ConflictSettlement, Prompt, UnlockSubmission, UnlockVolumeRequest,
        },
        name_form::{NameForm, NamePurpose, PromptDecisionSlot},
    },
};

static NEXT_CONFLICT_PROMPT_ID: AtomicU64 = AtomicU64::new(1);

/// Encapsulated modal prompt state, generation counter, FIFO queue, and keyboard decision slot.
///
/// Keeping these four fields private guarantees that presenting a prompt always increments
/// `generation` and closing/cancelling always clears pending keyboard decision handlers.
pub(in crate::pages::workspace) struct PromptHost {
    active: RwSignal<Prompt, LocalStorage>,
    generation: RwSignal<u64, LocalStorage>,
    queue: RefCell<VecDeque<Prompt>>,
    decisions: PromptDecisionSlot,
}

impl PromptHost {
    pub(in crate::pages::workspace) fn new() -> Self {
        Self {
            active: RwSignal::new_local(Prompt::Closed),
            generation: RwSignal::new_local(0),
            queue: RefCell::new(VecDeque::new()),
            decisions: PromptDecisionSlot::default(),
        }
    }

    pub(in crate::pages::workspace) fn active(&self) -> ReadSignal<Prompt, LocalStorage> {
        self.active.read_only()
    }

    pub(in crate::pages::workspace) fn generation(&self) -> ReadSignal<u64, LocalStorage> {
        self.generation.read_only()
    }

    pub(in crate::pages::workspace) fn decisions(&self) -> &PromptDecisionSlot {
        &self.decisions
    }

    pub(in crate::pages::workspace) fn is_closed(&self) -> bool {
        matches!(self.active.get(), Prompt::Closed)
    }

    pub(in crate::pages::workspace) fn is_closed_untracked(&self) -> bool {
        matches!(self.active.get_untracked(), Prompt::Closed)
    }

    pub(in crate::pages::workspace) fn is_open_untracked(&self) -> bool {
        !self.is_closed_untracked()
    }

    pub(in crate::pages::workspace) fn is_current(
        &self,
        generation: u64,
        matches_active: impl FnOnce(&Prompt) -> bool,
    ) -> bool {
        self.generation.get_untracked() == generation && self.active.with_untracked(matches_active)
    }

    /// Atomically verifies `generation` and `matches_active`, clears registered decision handlers,
    /// and transitions the active prompt to [`Prompt::Closed`].
    pub(in crate::pages::workspace) fn close_if_current(
        &self,
        generation: u64,
        matches_active: impl FnOnce(&Prompt) -> bool,
    ) -> bool {
        if !self.is_current(generation, matches_active) {
            return false;
        }
        self.decisions.clear();
        self.active.set(Prompt::Closed);
        true
    }

    fn present(&self, prompt: Prompt) {
        self.active.set(prompt);
        self.generation
            .update(|generation| *generation = generation.wrapping_add(1));
    }

    fn clear_active(&self) {
        self.decisions.clear();
        self.active.set(Prompt::Closed);
    }
}

fn cancel_prompt_settlement(prompt: Prompt) {
    if let Prompt::Conflict { settlement, .. } = prompt {
        settlement.cancel();
    }
}

impl Context {
    pub(in crate::pages::workspace) fn drain_prompt_queue(&self) {
        let drained = std::mem::take(&mut *self.0.prompts.queue.borrow_mut());
        for prompt in drained {
            cancel_prompt_settlement(prompt);
        }
    }

    fn is_prompt_still_valid(&self, prompt: &Prompt) -> bool {
        match prompt {
            Prompt::UnlockVolume(request) => self
                .0
                .services
                .volumes
                .snapshot_untracked()
                .volumes
                .iter()
                .any(|candidate| candidate.id == request.volume.id && candidate.locked),
            Prompt::Closed
            | Prompt::About
            | Prompt::Name { .. }
            | Prompt::Conflict { .. }
            | Prompt::Confirm { .. } => true,
        }
    }

    fn present_prompt_now(&self, prompt: Prompt) {
        debug_assert!(!matches!(prompt, Prompt::Closed));
        self.0.services.menus.close();
        self.0.prompts.present(prompt);
    }

    fn enqueue_prompt(&self, prompt: Prompt) {
        debug_assert!(!matches!(prompt, Prompt::Closed));
        let queue_empty = self.0.prompts.queue.borrow().is_empty();
        if self.0.prompts.is_closed_untracked() && queue_empty {
            if self.is_prompt_still_valid(&prompt) {
                self.present_prompt_now(prompt);
            } else {
                cancel_prompt_settlement(prompt);
            }
            return;
        }
        self.0.prompts.queue.borrow_mut().push_back(prompt);
    }

    pub(in crate::pages::workspace) fn advance_prompt_queue_if_closed(&self) {
        if self.0.prompts.is_open_untracked() {
            return;
        }
        loop {
            let next = self.0.prompts.queue.borrow_mut().pop_front();
            let Some(prompt) = next else {
                return;
            };
            if self.is_prompt_still_valid(&prompt) {
                self.present_prompt_now(prompt);
                return;
            }
            cancel_prompt_settlement(prompt);
        }
    }

    pub(in crate::pages::workspace) fn open_prompt(&self, prompt: Prompt) {
        self.enqueue_prompt(prompt);
    }

    pub(in crate::pages::workspace) fn confirm_with_options(
        &self,
        title: String,
        message: String,
        primary: String,
        options: ConfirmOptions,
        accept: impl Fn() + 'static,
    ) {
        let weak = self.downgrade();
        self.open_prompt(Prompt::Confirm {
            title,
            message,
            primary,
            options,
            accept: Rc::new(move || {
                if weak.upgrade().is_some() {
                    accept();
                }
            }),
        });
    }

    pub(in crate::pages::workspace) fn prompt_name(
        &self,
        title: String,
        initial: String,
        submit: impl Fn(String) + 'static,
    ) {
        self.name_form(
            NameForm::new(NamePurpose::Generic, title, initial.into()),
            move |name| {
                submit(
                    name.into_string()
                        .expect("generic name comes from a UTF-8 text field"),
                );
            },
        );
    }

    pub(in crate::pages::workspace) fn name_form(
        &self,
        form: NameForm,
        submit: impl Fn(OsString) + 'static,
    ) {
        let weak = self.downgrade();
        self.open_prompt(Prompt::Name {
            form,
            submit: Rc::new(move |value| {
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                submit(value);
                ctx.advance_prompt_queue_if_closed();
            }),
        });
    }

    pub(in crate::pages::workspace) fn unlock_volume_prompt(
        &self,
        volume: volumes::Volume,
        initial_error: Option<String>,
        submit: impl Fn(UnlockSubmission) + 'static,
    ) {
        let weak = self.downgrade();
        let prompt = Prompt::UnlockVolume(UnlockVolumeRequest {
            volume,
            initial_error,
            submit: Rc::new(move |submission| {
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                submit(submission);
                ctx.advance_prompt_queue_if_closed();
            }),
        });
        self.enqueue_prompt(prompt);
    }

    pub(in crate::pages::workspace) fn conflict_prompt(
        &self,
        mode: crate::features::file_operations::transfer::Mode,
        conflict: crate::features::file_operations::paste::PasteConflict,
        resolve: impl Fn(crate::features::file_operations::paste::ConflictResolution) + 'static,
        cancel: impl FnOnce() + 'static,
    ) -> u64 {
        let id = NEXT_CONFLICT_PROMPT_ID.fetch_add(1, Ordering::Relaxed);
        let settlement = ConflictSettlement::new(id, cancel);
        let disarm_settlement = settlement.clone();
        let weak = self.downgrade();
        let wrapped_resolve = Rc::new(move |resolution| {
            disarm_settlement.disarm();
            resolve(resolution);
            if let Some(ctx) = weak.upgrade() {
                ctx.advance_prompt_queue_if_closed();
            }
        });
        self.open_prompt(Prompt::Conflict {
            mode,
            conflict,
            resolve: wrapped_resolve,
            settlement,
        });
        id
    }

    pub(in crate::pages::workspace) fn cancel_conflict_prompt(&self, conflict_id: u64) -> bool {
        let active = self.0.prompts.active.get_untracked();
        if let Prompt::Conflict { settlement, .. } = active
            && settlement.id() == conflict_id
        {
            self.0.prompts.clear_active();
            settlement.cancel();
            self.advance_prompt_queue_if_closed();
            return true;
        }
        let queued = {
            let mut queue = self.0.prompts.queue.borrow_mut();
            let index = queue.iter().position(|prompt| {
                matches!(
                    prompt,
                    Prompt::Conflict { settlement, .. } if settlement.id() == conflict_id
                )
            });
            index.and_then(|idx| queue.remove(idx))
        };
        if let Some(prompt) = queued {
            cancel_prompt_settlement(prompt);
            return true;
        }
        false
    }

    pub(in crate::pages::workspace) fn cancel_prompt(&self) {
        let prompt = self.0.prompts.active.get_untracked();
        if matches!(prompt, Prompt::Closed) {
            self.advance_prompt_queue_if_closed();
            return;
        }
        self.0.prompts.clear_active();
        cancel_prompt_settlement(prompt);
        self.advance_prompt_queue_if_closed();
    }

    #[cfg(test)]
    pub(in crate::pages::workspace) fn queued_prompt_count(&self) -> usize {
        self.0.prompts.queue.borrow().len()
    }
}
