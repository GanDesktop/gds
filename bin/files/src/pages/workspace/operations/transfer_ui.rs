//! Shared conflict-prompt wiring and completion-notice formatting for local and remote transfers.

use std::{cell::RefCell, rc::Rc};

use gds::i18n as gds_i18n;

use super::super::state::context::Context;
use crate::{
    features::file_operations::{
        paste::{ConflictResolution, PasteConflict},
        transfer,
    },
    shared::i18n,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TransferScope {
    Local,
    Remote,
}

impl TransferScope {
    fn notify_key(self) -> &'static str {
        match self {
            Self::Local => "local-transfer",
            Self::Remote => "remote-transfer",
        }
    }
}

pub(super) struct TransferOutcome {
    pub(super) scope: TransferScope,
    pub(super) mode: transfer::Mode,
    pub(super) cancelled: bool,
    pub(super) succeeded: usize,
    pub(super) skipped: usize,
    pub(super) merged_dirs: usize,
    pub(super) failed_count: usize,
    pub(super) failure_details: Vec<String>,
}

/// Queue a conflict prompt, route its resolve/cancel callbacks through a one-shot state slot,
/// and bind footer Tasks cancellation so dismissing the task cancels the conflict dialog.
pub(super) fn prompt_transfer_conflict<S: 'static>(
    ctx: &Context,
    mode: transfer::Mode,
    conflict: PasteConflict,
    state: S,
    lease_key: impl FnOnce(&S) -> String,
    on_resolve: impl FnOnce(Option<Context>, S, ConflictResolution) + 'static,
    on_cancel: impl FnOnce(Option<Context>, S) + 'static,
) {
    let resolve_weak = ctx.downgrade();
    let cancel_weak = ctx.downgrade();
    let shared = Rc::new(RefCell::new(Some(state)));
    let resolve_slot = Rc::clone(&shared);
    let cancel_slot = Rc::clone(&shared);
    let resolve_cb = RefCell::new(Some(on_resolve));

    let conflict_id = ctx.conflict_prompt(
        mode,
        conflict,
        move |resolution| {
            let Some(state) = resolve_slot.borrow_mut().take() else {
                return;
            };
            if let Some(cb) = resolve_cb.borrow_mut().take() {
                cb(resolve_weak.upgrade(), state, resolution);
            }
        },
        move || {
            let Some(state) = cancel_slot.borrow_mut().take() else {
                return;
            };
            on_cancel(cancel_weak.upgrade(), state);
        },
    );

    // Wire footer Tasks cancellation so cancelling dismisses an active or queued conflict prompt
    // and settles the transfer cleanly. Release `shared.borrow()` before updating
    // `background_tasks` so re-entrant cancellation hooks cannot hit `BorrowMutError`.
    let task_key = shared.borrow().as_ref().map(lease_key);
    if let Some(task_key) = task_key {
        let task_cancel_weak = ctx.downgrade();
        ctx.set_background_task_on_cancel(
            &task_key,
            Some(Rc::new(move || {
                if let Some(ctx) = task_cancel_weak.upgrade() {
                    let _ = ctx.cancel_conflict_prompt(conflict_id);
                }
            })),
        );
    }
}

/// Report the final notice/toast and optional unfocused desktop notification for a local or
/// remote transfer batch.
pub(super) fn report_transfer_outcome(ctx: &Context, outcome: TransferOutcome) {
    let notify_key = outcome.scope.notify_key();

    if outcome.scope == TransferScope::Remote && outcome.cancelled {
        let message = if outcome.succeeded == 0 && outcome.failure_details.is_empty() {
            i18n::text_untracked("paste-cancelled")
        } else {
            i18n::text_untracked("remote-cancelled")
        };
        ctx.report_notice(message);
        return;
    }

    if outcome.failed_count > 0 || !outcome.failure_details.is_empty() || outcome.cancelled {
        if outcome.cancelled
            && outcome.failed_count == 0
            && outcome.failure_details.is_empty()
            && outcome.succeeded == 0
            && outcome.merged_dirs == 0
        {
            ctx.report_notice(i18n::text_untracked("paste-cancelled"));
        } else {
            let headline = if outcome.cancelled && outcome.failed_count == 0 {
                gds::t_untracked!(
                    "paste-aborted-partial",
                    completed = outcome.succeeded as i64
                )
            } else {
                gds::t_untracked!(
                    "transfer-partial",
                    succeeded = outcome.succeeded as i64,
                    failed = outcome.failed_count as i64
                )
            };
            let message = if outcome.failure_details.is_empty() {
                headline.clone()
            } else {
                format!("{headline}\n{}", outcome.failure_details.join("\n"))
            };
            ctx.report_notice(message);
            ctx.notify_if_unfocused(
                notify_key,
                i18n::text_untracked("transfer-notify-failed-title"),
                headline,
                true,
            );
        }
        return;
    }

    if outcome.succeeded > 0 && outcome.skipped > 0 {
        let message = if outcome.mode == transfer::Mode::Move {
            gds::t_untracked!(
                "move-done-skipped",
                succeeded = outcome.succeeded as i64,
                skipped = outcome.skipped as i64
            )
        } else {
            gds::t_untracked!(
                "copy-done-skipped",
                succeeded = outcome.succeeded as i64,
                skipped = outcome.skipped as i64
            )
        };
        report_success_and_notify(ctx, notify_key, message);
    } else if outcome.succeeded > 0 {
        let key = if outcome.mode == transfer::Mode::Move {
            "move-done"
        } else {
            "copy-done"
        };
        report_success_and_notify(
            ctx,
            notify_key,
            gds_i18n::count_untracked(key, outcome.succeeded),
        );
    } else if outcome.merged_dirs > 0
        && (outcome.scope == TransferScope::Remote || outcome.skipped == 0)
    {
        report_success_and_notify(
            ctx,
            notify_key,
            gds_i18n::count_untracked("paste-merged", outcome.merged_dirs),
        );
    } else if outcome.skipped > 0 {
        let message = gds_i18n::count_untracked("paste-skipped", outcome.skipped);
        if outcome.scope == TransferScope::Remote {
            report_success_and_notify(ctx, notify_key, message);
        } else {
            ctx.report_info(message);
        }
    }
}

fn report_success_and_notify(ctx: &Context, notify_key: &'static str, message: String) {
    ctx.report_success(message.clone());
    ctx.notify_if_unfocused(
        notify_key,
        i18n::text_untracked("transfer-notify-title"),
        message,
        false,
    );
}
