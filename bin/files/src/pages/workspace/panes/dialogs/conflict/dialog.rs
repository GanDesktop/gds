//! Conflict resolution dialog assembly, settlement dispatch, keyboard routing, and test hooks.

use std::{cell::Cell, rc::Rc};

use gds::ui::feedback::dialog::{
    DialogDecision, DialogDescriptionProps, DialogFooterProps, DialogHeaderProps, DialogTitleProps,
    handle_dialog_key_down,
};
use gds::ui::{IconName, IconProps};
use zgui::prelude::*;
use zgui::reactive::{RwSignal, UnsyncCallback};
use zgui::view;
use zgui::vocab::{Key, NamedKey};

use super::form::{
    ConflictActions, RenameFormState, render_apply_all_section, render_footer_actions,
    render_rename_panel,
};
use super::install_conflict_stylesheet;
use super::preview::{build_context_strip, render_comparison_section};
use crate::{
    features::file_operations::{
        paste::{ConflictAction, ConflictKind, ConflictResolution, EntryKind, PasteConflict},
        transfer,
    },
    pages::workspace::{
        panes::ImeComposition,
        state::{context::Context, model::Prompt, name_form::PromptDecisionSlot},
    },
    shared::i18n,
};

#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
thread_local! {
    static LAST_CONFLICT_ACTIONS: std::cell::RefCell<Option<ConflictTestHooks>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
#[derive(Clone)]
pub(super) struct ConflictTestHooks {
    pub(super) kind: ConflictKind,
    pub(super) relative_dir: Option<std::path::PathBuf>,
    pub(super) remaining_after_current: usize,
    pub(super) has_apply_all: bool,
    pub(super) apply_all: RwSignal<bool, LocalStorage>,
    pub(super) rename_mode: RwSignal<bool, LocalStorage>,
    pub(super) rename_value: RwSignal<String, LocalStorage>,
    pub(super) rename_invalid: Signal<bool, LocalStorage>,
    pub(super) batch_node: NodeRef,
    pub(super) enter_or_auto_rename: Rc<dyn Fn()>,
    pub(super) exit_rename: Option<Rc<dyn Fn()>>,
    pub(super) confirm_rename: Rc<dyn Fn()>,
    pub(super) replace: Option<Rc<dyn Fn()>>,
    pub(super) merge: Option<Rc<dyn Fn()>>,
    pub(super) skip: Rc<dyn Fn()>,
    pub(super) abort: Rc<dyn Fn()>,
}

#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
pub(super) fn take_conflict_test_hooks() -> Option<ConflictTestHooks> {
    LAST_CONFLICT_ACTIONS.with(|slot| slot.borrow_mut().take())
}

pub(in crate::pages::workspace) fn render_conflict_dialog(
    ctx: &Context,
    generation: u64,
    mode: transfer::Mode,
    conflict: PasteConflict,
    resolve: Rc<dyn Fn(ConflictResolution)>,
    decision_slot: Option<&PromptDecisionSlot>,
) -> AnyView {
    install_conflict_stylesheet();

    let kind = conflict.kind;
    let target_label = conflict.target_label();
    let initial_suggestion = conflict.suggestion.clone();
    let form = RenameFormState::new(&conflict);
    let apply_all = RwSignal::new_local(false);
    let ime = ImeComposition::new();
    let settled = Rc::new(Cell::new(false));
    let body_node = NodeRef::new();
    let input_node = NodeRef::new();
    let batch_node = NodeRef::new();

    if decision_slot.is_some() {
        form.install_focus_effects(body_node, input_node, apply_all);
    }

    let title = match kind {
        ConflictKind::DirectoryIntoDirectory => {
            gds::t_untracked!("transfer-conflict-merge-title", name = target_label)
        }
        ConflictKind::FileIntoFile => {
            gds::t_untracked!("transfer-conflict-replace-title", name = target_label)
        }
        ConflictKind::TypeMismatch | ConflictKind::SameEntry => {
            gds::t_untracked!("transfer-conflict-title", name = target_label)
        }
    };
    let description = i18n::text_untracked(match kind {
        ConflictKind::DirectoryIntoDirectory => "transfer-conflict-merge-message",
        ConflictKind::FileIntoFile => "transfer-conflict-replace-message",
        ConflictKind::TypeMismatch => {
            if conflict.source.kind == EntryKind::Directory {
                "transfer-conflict-mismatch-dir-over-file"
            } else {
                "transfer-conflict-mismatch-file-over-dir"
            }
        }
        ConflictKind::SameEntry => "transfer-conflict-same-message",
    });
    let (header_icon, header_tone) = match kind {
        ConflictKind::DirectoryIntoDirectory => (IconName::FolderInput, Some("primary")),
        ConflictKind::FileIntoFile => (IconName::Copy, Some("danger")),
        ConflictKind::TypeMismatch | ConflictKind::SameEntry => {
            (IconName::TriangleAlert, Some("danger"))
        }
    };

    let context_strip = build_context_strip(&conflict);
    let comparison_section = render_comparison_section(mode, &conflict);

    let dispatch_ctx = ctx.clone();
    let dispatch_settled = Rc::clone(&settled);
    let dispatch_resolve = Rc::clone(&resolve);
    let dispatch_action: Rc<dyn Fn(ConflictAction)> = Rc::new(move |action: ConflictAction| {
        if dispatch_settled.get()
            || !dispatch_ctx
                .prompts()
                .close_if_current(generation, |p| matches!(p, Prompt::Conflict { .. }))
        {
            return;
        }
        dispatch_settled.set(true);
        dispatch_resolve(ConflictResolution {
            action,
            apply_to_all: apply_all.get_untracked(),
        });
        dispatch_ctx.advance_prompt_queue_if_closed();
    });

    let rename_validation = form.rename_validation;
    let rename_mode = form.rename_mode;
    let can_return_from_rename = form.can_return_from_rename;

    let confirm_rename_dispatch = Rc::clone(&dispatch_action);
    let confirm_rename_action: Rc<dyn Fn()> =
        Rc::new(move || match rename_validation.get_untracked() {
            Ok(valid_name) => confirm_rename_dispatch(ConflictAction::Rename(valid_name)),
            Err(_) => input_node.focus(),
        });

    let auto_rename_dispatch = Rc::clone(&dispatch_action);
    let auto_rename_suggestion = initial_suggestion;
    let enter_or_auto_rename_action: Rc<dyn Fn()> = Rc::new(move || {
        if apply_all.get_untracked() {
            auto_rename_dispatch(ConflictAction::Rename(auto_rename_suggestion.clone()));
        } else {
            rename_mode.set(true);
        }
    });

    let exit_rename_action: Option<Rc<dyn Fn()>> = can_return_from_rename.then(|| {
        Rc::new(move || {
            rename_mode.set(false);
            body_node.focus();
        }) as Rc<dyn Fn()>
    });

    let skip_dispatch = Rc::clone(&dispatch_action);
    let skip_action: Rc<dyn Fn()> = Rc::new(move || skip_dispatch(ConflictAction::Skip));

    let replace_action: Option<Rc<dyn Fn()>> = (kind == ConflictKind::FileIntoFile).then(|| {
        let replace_dispatch = Rc::clone(&dispatch_action);
        Rc::new(move || replace_dispatch(ConflictAction::Replace)) as Rc<dyn Fn()>
    });
    let merge_action: Option<Rc<dyn Fn()>> =
        (kind == ConflictKind::DirectoryIntoDirectory).then(|| {
            let merge_dispatch = Rc::clone(&dispatch_action);
            Rc::new(move || merge_dispatch(ConflictAction::Merge)) as Rc<dyn Fn()>
        });

    let cancel_ctx = ctx.clone();
    let cancel_settled = Rc::clone(&settled);
    let abort_action: Rc<dyn Fn()> = Rc::new(move || {
        if cancel_settled.get()
            || !cancel_ctx
                .prompts()
                .is_current(generation, |p| matches!(p, Prompt::Conflict { .. }))
        {
            return;
        }
        cancel_settled.set(true);
        cancel_ctx.cancel_prompt();
    });

    #[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
    if decision_slot.is_some() {
        LAST_CONFLICT_ACTIONS.with(|slot| {
            *slot.borrow_mut() = Some(ConflictTestHooks {
                kind,
                relative_dir: conflict.relative_dir.clone(),
                remaining_after_current: conflict.remaining_after_current,
                has_apply_all: conflict.has_more_conflicts_possible,
                apply_all,
                rename_mode,
                rename_value: form.rename_value,
                rename_invalid: form.rename_invalid,
                batch_node,
                enter_or_auto_rename: Rc::clone(&enter_or_auto_rename_action),
                exit_rename: exit_rename_action.clone(),
                confirm_rename: Rc::clone(&confirm_rename_action),
                replace: replace_action.clone(),
                merge: merge_action.clone(),
                skip: Rc::clone(&skip_action),
                abort: Rc::clone(&abort_action),
            });
        });
    }

    // Escape in Rename mode cleanly returns to the main decision choices when applicable; a second
    // Escape (or Escape in State 1 / TypeMismatch) aborts the batch.
    let escape_exit = exit_rename_action.clone();
    let escape_abort = Rc::clone(&abort_action);
    let handle_escape: Rc<dyn Fn()> = Rc::new(move || {
        if rename_mode.get_untracked()
            && !apply_all.get_untracked()
            && let Some(exit) = &escape_exit
        {
            exit();
        } else {
            escape_abort();
        }
    });

    // Dialog-level Confirm (`Alt+A`) confirms Rename when editing a name, Merge on folder
    // conflicts, or opens/auto-runs Rename on file conflicts (never triggering destructive Replace
    // on a blind shortcut).
    let confirm_rename_cb = Rc::clone(&confirm_rename_action);
    let confirm_merge_cb = merge_action.clone();
    let confirm_enter_rename_cb = Rc::clone(&enter_or_auto_rename_action);
    let decision_escape = Rc::clone(&handle_escape);
    let decision_abort = Rc::clone(&abort_action);
    let decision_ime = ime.clone();
    let decision_cb = UnsyncCallback::new(move |decision: DialogDecision| {
        if decision_ime.is_active() {
            return;
        }
        match decision {
            DialogDecision::Confirm => {
                if rename_mode.get_untracked() && !apply_all.get_untracked() {
                    confirm_rename_cb();
                } else if let Some(merge) = &confirm_merge_cb {
                    merge();
                } else {
                    confirm_enter_rename_cb();
                }
            }
            DialogDecision::Cancel => decision_escape(),
            DialogDecision::Dismiss => decision_abort(),
        }
    });
    if let Some(slot) = decision_slot {
        slot.register(false, Some(ime.flag()), decision_cb);
    }

    let dialog_escape = Rc::clone(&handle_escape);
    let dialog_ime = ime.clone();
    let rename_panel = render_rename_panel(
        &form,
        apply_all,
        input_node,
        ime,
        Rc::clone(&confirm_rename_action),
        handle_escape,
        decision_cb,
    );
    let apply_all_view = render_apply_all_section(
        kind,
        conflict.has_more_conflicts_possible,
        can_return_from_rename,
        rename_mode,
        apply_all,
        batch_node,
    );
    let footer_actions = render_footer_actions(
        &form,
        apply_all,
        ConflictActions {
            confirm_rename: confirm_rename_action,
            enter_or_auto_rename: enter_or_auto_rename_action,
            exit_rename: exit_rename_action,
            skip: skip_action,
            replace: replace_action,
            merge: merge_action,
            abort: abort_action,
        },
    );

    AnyView::new(view! {
        column(
            node_ref = body_node,
            tabindex = Focus::Programmatic,
            class = "gds-files-conflict",
            attr:data-conflict-kind = match kind {
                ConflictKind::DirectoryIntoDirectory => "merge",
                ConflictKind::FileIntoFile => "replace",
                ConflictKind::TypeMismatch => "mismatch",
                ConflictKind::SameEntry => "same",
            },
            on:key_down = move |event| {
                if dialog_ime.is_active() {
                    return;
                }
                if event.key == Key::Named(NamedKey::Escape) {
                    event.prevent_default();
                    event.stop_propagation();
                    dialog_escape();
                    return;
                }
                handle_dialog_key_down(false, decision_cb, event);
            },
        ) {
            DialogHeader {
                row(class = "gds-files-conflict__title-row") {
                    Icon(
                        name = header_icon,
                        size = 18.0,
                        class = "gds-files-conflict__title-icon",
                        attr:data-tone = header_tone.map(str::to_owned),
                    )
                    DialogTitle(class = "gds-files-conflict__title-text") { {title} }
                }
                DialogDescription { {description} }
            }
            {context_strip}
            {comparison_section}
            {rename_panel}
            {apply_all_view}
            DialogFooter {
                {footer_actions}
            }
        }
    })
}
