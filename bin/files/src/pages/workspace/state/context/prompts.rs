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
            ArchivePasswordRequest, CompressRequest, ConfirmOptions, ConflictSettlement,
            PluginInputRequest, Prompt, UnlockSubmission, UnlockVolumeRequest,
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
    match prompt {
        Prompt::Conflict { settlement, .. }
        | Prompt::PluginInput(PluginInputRequest { settlement, .. })
        | Prompt::ArchivePassword(ArchivePasswordRequest { settlement, .. }) => {
            settlement.cancel();
        }
        Prompt::Confirm {
            settlement: Some(settlement),
            ..
        } => {
            settlement.cancel();
        }
        _ => {}
    }
}

fn prompt_settlement_id(prompt: &Prompt) -> Option<u64> {
    match prompt {
        Prompt::Conflict { settlement, .. }
        | Prompt::PluginInput(PluginInputRequest { settlement, .. })
        | Prompt::ArchivePassword(ArchivePasswordRequest { settlement, .. }) => {
            Some(settlement.id())
        }
        Prompt::Confirm {
            settlement: Some(settlement),
            ..
        } => Some(settlement.id()),
        _ => None,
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
            | Prompt::ArchivePassword(_)
            | Prompt::Compress(_)
            | Prompt::PluginInput(_)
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
            settlement: None,
        });
    }

    /// Presents a cancellable confirmation dialog backed by an RAII settlement guard.
    /// Returns a prompt ID that can be passed to [`Self::cancel_settlement_prompt`].
    pub(in crate::pages::workspace) fn confirm_cancellable(
        &self,
        title: String,
        message: String,
        primary: String,
        options: ConfirmOptions,
        accept: impl Fn() + 'static,
        cancel: impl FnOnce() + 'static,
    ) -> u64 {
        let id = NEXT_CONFLICT_PROMPT_ID.fetch_add(1, Ordering::Relaxed);
        let settlement = ConflictSettlement::new(id, cancel);
        let disarm = settlement.clone();
        let weak = self.downgrade();
        self.open_prompt(Prompt::Confirm {
            title,
            message,
            primary,
            options,
            accept: Rc::new(move || {
                disarm.disarm();
                if weak.upgrade().is_some() {
                    accept();
                }
            }),
            settlement: Some(settlement),
        });
        id
    }

    /// Presents a cancellable free-form text/password prompt for a JS plugin.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::pages::workspace) fn plugin_input_prompt(
        &self,
        title: String,
        message: Option<String>,
        initial: String,
        placeholder: Option<String>,
        confirm_label: String,
        password: bool,
        submit: impl Fn(String) + 'static,
        cancel: impl FnOnce() + 'static,
    ) -> u64 {
        let id = NEXT_CONFLICT_PROMPT_ID.fetch_add(1, Ordering::Relaxed);
        let settlement = ConflictSettlement::new(id, cancel);
        let disarm = settlement.clone();
        let weak = self.downgrade();
        self.open_prompt(Prompt::PluginInput(PluginInputRequest {
            title,
            message,
            initial,
            placeholder,
            confirm_label,
            password,
            submit: Rc::new(move |value| {
                disarm.disarm();
                if let Some(ctx) = weak.upgrade() {
                    submit(value);
                    ctx.advance_prompt_queue_if_closed();
                }
            }),
            settlement,
        }));
        id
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

    pub(in crate::pages::workspace) fn archive_password_prompt(
        &self,
        archive_path: &std::path::Path,
        initial_error: Option<String>,
        respond: impl Fn(Option<String>) + 'static,
    ) -> u64 {
        let id = NEXT_CONFLICT_PROMPT_ID.fetch_add(1, Ordering::Relaxed);
        let respond = Rc::new(respond);
        let cancel_respond = Rc::clone(&respond);
        let settlement = ConflictSettlement::new(id, move || {
            cancel_respond(None);
        });
        let disarm = settlement.clone();
        let weak = self.downgrade();
        let archive_name = archive_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| archive_path.display().to_string());
        self.enqueue_prompt(Prompt::ArchivePassword(ArchivePasswordRequest {
            archive_name,
            initial_error,
            respond: Rc::new(move |value| {
                disarm.disarm();
                if let Some(ctx) = weak.upgrade() {
                    respond(value);
                    ctx.advance_prompt_queue_if_closed();
                }
            }),
            settlement,
        }));
        id
    }

    pub(in crate::pages::workspace) fn compress_prompt(&self, request: CompressRequest) {
        let weak = self.downgrade();
        let inner_submit = request.submit;
        self.enqueue_prompt(Prompt::Compress(CompressRequest {
            submit: Rc::new(move |submission| {
                inner_submit(submission);
                if let Some(ctx) = weak.upgrade() {
                    ctx.advance_prompt_queue_if_closed();
                }
            }),
            ..request
        }));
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
        self.cancel_settlement_prompt(conflict_id)
    }

    pub(in crate::pages::workspace) fn cancel_settlement_prompt(&self, prompt_id: u64) -> bool {
        let active = self.0.prompts.active.get_untracked();
        if prompt_settlement_id(&active) == Some(prompt_id) {
            self.0.prompts.clear_active();
            cancel_prompt_settlement(active);
            self.advance_prompt_queue_if_closed();
            return true;
        }
        let queued = {
            let mut queue = self.0.prompts.queue.borrow_mut();
            let index = queue
                .iter()
                .position(|prompt| prompt_settlement_id(prompt) == Some(prompt_id));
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
