//! Modal prompt host overlays (About, Confirm, NameForm, and PasteConflict).

use std::{
    cell::{Cell, RefCell},
    ffi::OsString,
    rc::Rc,
};

use gds::i18n;
use gds::ui::IconName;
use gds::ui::about::{AboutDialogProps, Application};
use gds::ui::feedback::dialog::{ConfirmDialogProps, DialogDecision, DialogSize, ModalDialogProps};
use zgui::prelude::*;
use zgui::reactive::{
    RenderEffect, RwSignal, Signal, UnsyncCallback, enter_non_reactive_zone, on_cleanup_local,
};
use zgui::view;
use zgui::view::Scoped;
use zgui_ui_primitives::Binding;

use crate::pages::workspace::{
    panes::{
        ArchivePasswordSnapshot, CompressSnapshot, PluginInputSnapshot,
        render_archive_password_dialog, render_compress_dialog, render_conflict_dialog,
        render_name_form, render_plugin_input_dialog, render_unlock_volume_dialog,
    },
    state::{
        context::Context,
        model::{Prompt, UnlockVolumeRequest},
    },
};

const CONFIRM_PREVIEW_LIMIT: usize = 5;

struct RetainedModalSpec {
    size: DialogSize,
    class: &'static str,
    dismissible: bool,
    matches_prompt: fn(&Prompt) -> bool,
}

fn retained_prompt_modal<R: Clone + 'static>(
    ctx: &Context,
    spec: RetainedModalSpec,
    render_active: fn(&Context, Prompt, u64) -> Option<(R, AnyView)>,
    render_retained: fn(&Context, R, u64) -> AnyView,
) -> AnyView {
    let prompt_sig = ctx.prompts().active();
    let gen_sig = ctx.prompts().generation();
    let matches_prompt = spec.matches_prompt;
    let open = Signal::derive_local(move || matches_prompt(&prompt_sig.get()));
    let open_cancel = ctx.clone();
    let decision_cancel = ctx.clone();
    let decisions = ctx.prompts().decisions().clone();
    let body_ctx = ctx.clone();

    AnyView::new(view! {
        ModalDialog(
            open = Binding::controlled(
                open,
                move |next: bool| {
                    if !next && matches_prompt(&open_cancel.prompts().active().get_untracked()) {
                        open_cancel.cancel_prompt();
                    }
                },
            ),
            size = spec.size,
            class = spec.class,
            dismiss_on_outside_press = spec.dismissible,
            dismiss_on_escape = spec.dismissible,
            close_on_confirm = false,
            generation = gen_sig,
            on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
                match decision {
                    DialogDecision::Confirm => {
                        let _ = decisions.confirm();
                    }
                    DialogDecision::Cancel | DialogDecision::Dismiss => {
                        if matches_prompt(&decision_cancel.prompts().active().get_untracked()) {
                            decision_cancel.cancel_prompt();
                        }
                    }
                }
            }),
        ) {
            {{
                // Retain ONLY pure view-model data during exit animations so prompt closures,
                // settlement guards, task leases, and drop handles release immediately on close.
                let pb = body_ctx.clone();
                let retained: Rc<RefCell<Option<(R, u64)>>> = Rc::new(RefCell::new(None));
                let retained_cleanup = Rc::clone(&retained);
                on_cleanup_local(move || {
                    *retained_cleanup.borrow_mut() = None;
                });
                move || {
                    let generation = gen_sig.get();
                    let _z = enter_non_reactive_zone();
                    let prompt = pb.prompts().active().get_untracked();
                    if let Some((snapshot, view)) = render_active(&pb, prompt, generation) {
                        *retained.borrow_mut() = Some((snapshot, generation));
                        view
                    } else if let Some((snapshot, retained_gen)) = retained.borrow().clone() {
                        render_retained(&pb, snapshot, retained_gen)
                    } else {
                        AnyView::new(())
                    }
                }
            }}
        }
    })
}

pub(super) fn prompt_dialogs(ctx: &Context) -> AnyView {
    let ctx = ctx.clone();
    AnyView::new(Scoped::new(move || {
        let prompt_sig = ctx.prompts().active();
        let gen_sig = ctx.prompts().generation();

        // 1. `Prompt::About` -> `AboutDialog` (`DialogSize::Sm = 420px`)
        let about_open = Signal::derive_local(move || matches!(prompt_sig.get(), Prompt::About));
        let about_cancel = ctx.clone();

        // 2. `Prompt::Confirm` -> `ConfirmDialog` (`DialogSize::Sm = 420px`)
        let confirm_open =
            Signal::derive_local(move || matches!(prompt_sig.get(), Prompt::Confirm { .. }));
        let confirm_title = RwSignal::new_local(String::new());
        let confirm_message = RwSignal::new_local(String::new());
        let confirm_primary = RwSignal::new_local(String::new());
        let confirm_cancel_lbl = Signal::derive_local(|| i18n::text("operation-cancel"));
        let confirm_icon = RwSignal::new_local(Option::<IconName>::None);
        let confirm_primary_icon = RwSignal::new_local(IconName::Check);
        let confirm_items = RwSignal::new_local(Vec::<String>::new());
        let confirm_overflow = RwSignal::new_local(Option::<String>::None);
        let confirm_destructive = RwSignal::new_local(false);
        let confirm_cb_slot: Rc<RefCell<Option<UnsyncCallback<DialogDecision>>>> =
            Rc::new(RefCell::new(None));
        {
            let cb_ctx = ctx.clone();
            let slot = Rc::clone(&confirm_cb_slot);
            let sync_confirm_fx = RenderEffect::new(move |_| {
                let generation = gen_sig.get();
                let _z = enter_non_reactive_zone();
                match cb_ctx.prompts().active().get_untracked() {
                    Prompt::Confirm {
                        title,
                        message,
                        primary,
                        options,
                        accept,
                        ..
                    } => {
                        let shown_items: Vec<String> = options
                            .items
                            .iter()
                            .take(CONFIRM_PREVIEW_LIMIT)
                            .cloned()
                            .collect();
                        let extra_from_slice =
                            options.items.len().saturating_sub(CONFIRM_PREVIEW_LIMIT);
                        let remaining = options.overflow_count.saturating_add(extra_from_slice);
                        let overflow_line =
                            (remaining > 0).then(|| i18n::count("operation-more-items", remaining));

                        confirm_title.set(title);
                        confirm_message.set(message);
                        confirm_primary.set(primary);
                        confirm_icon.set(options.icon);
                        confirm_primary_icon.set(options.primary_icon.unwrap_or(IconName::Check));
                        confirm_items.set(shown_items);
                        confirm_overflow.set(overflow_line);
                        confirm_destructive.set(options.destructive);

                        let weak = cb_ctx.downgrade();
                        let settled = Rc::new(Cell::new(false));
                        let decision_cb = UnsyncCallback::new(move |decision: DialogDecision| {
                            if settled.get() {
                                return;
                            }
                            let Some(c) = weak.upgrade() else {
                                return;
                            };
                            if !c
                                .prompts()
                                .is_current(generation, |p| matches!(p, Prompt::Confirm { .. }))
                            {
                                return;
                            }
                            settled.set(true);
                            match decision {
                                DialogDecision::Confirm => {
                                    if c.prompts().close_if_current(generation, |p| {
                                        matches!(p, Prompt::Confirm { .. })
                                    }) {
                                        accept();
                                        c.advance_prompt_queue_if_closed();
                                    }
                                }
                                DialogDecision::Cancel | DialogDecision::Dismiss => {
                                    c.cancel_prompt();
                                }
                            }
                        });
                        *slot.borrow_mut() = Some(decision_cb);
                        cb_ctx
                            .prompts()
                            .decisions()
                            .register(false, None, decision_cb);
                    }
                    Prompt::Closed => {
                        *slot.borrow_mut() = None;
                        cb_ctx.prompts().decisions().clear();
                    }
                    Prompt::About
                    | Prompt::Name { .. }
                    | Prompt::UnlockVolume(_)
                    | Prompt::ArchivePassword(_)
                    | Prompt::Compress(_)
                    | Prompt::PluginInput(_)
                    | Prompt::Conflict { .. } => {
                        *slot.borrow_mut() = None;
                    }
                }
            });
            on_cleanup_local(move || drop(sync_confirm_fx));
        }
        let cb_slot_run = confirm_cb_slot;

        // 3. `Prompt::Name` -> `ModalDialog` (`DialogSize::Sm`)
        let name_modal = retained_prompt_modal(
            &ctx,
            RetainedModalSpec {
                size: DialogSize::Sm,
                class: "",
                dismissible: true,
                matches_prompt: |prompt| matches!(prompt, Prompt::Name { .. }),
            },
            |pb, prompt, generation| match prompt {
                Prompt::Name { form, submit } => Some((
                    form.clone(),
                    render_name_form(form, pb, generation, submit, Some(pb.prompts().decisions())),
                )),
                _ => None,
            },
            |pb, form, generation| {
                render_name_form(form, pb, generation, Rc::new(|_: OsString| {}), None)
            },
        );

        // 4. `Prompt::Conflict` -> `ModalDialog` (`DialogSize::Md`)
        let conflict_modal = retained_prompt_modal(
            &ctx,
            RetainedModalSpec {
                size: DialogSize::Md,
                class: "gds-files-conflict-modal",
                dismissible: false,
                matches_prompt: |prompt| matches!(prompt, Prompt::Conflict { .. }),
            },
            |pb, prompt, generation| match prompt {
                Prompt::Conflict {
                    mode,
                    conflict,
                    resolve,
                    ..
                } => Some((
                    (mode, conflict.clone()),
                    render_conflict_dialog(
                        pb,
                        generation,
                        mode,
                        conflict,
                        resolve,
                        Some(pb.prompts().decisions()),
                    ),
                )),
                _ => None,
            },
            |pb, (mode, conflict), generation| {
                render_conflict_dialog(pb, generation, mode, conflict, Rc::new(|_| {}), None)
            },
        );

        // 5. `Prompt::UnlockVolume` -> `ModalDialog` (`DialogSize::Sm`)
        let unlock_modal = retained_prompt_modal(
            &ctx,
            RetainedModalSpec {
                size: DialogSize::Sm,
                class: "",
                dismissible: true,
                matches_prompt: |prompt| matches!(prompt, Prompt::UnlockVolume(_)),
            },
            |pb, prompt, generation| match prompt {
                Prompt::UnlockVolume(request) => Some((
                    (request.volume.clone(), request.initial_error.clone()),
                    render_unlock_volume_dialog(
                        request,
                        pb,
                        generation,
                        Some(pb.prompts().decisions()),
                    ),
                )),
                _ => None,
            },
            |pb, (volume, initial_error), generation| {
                render_unlock_volume_dialog(
                    UnlockVolumeRequest {
                        volume,
                        initial_error,
                        submit: Rc::new(|_| {}),
                    },
                    pb,
                    generation,
                    None,
                )
            },
        );

        // 6. `Prompt::PluginInput` -> `ModalDialog` (`DialogSize::Sm`)
        let plugin_input_modal = retained_prompt_modal(
            &ctx,
            RetainedModalSpec {
                size: DialogSize::Sm,
                class: "",
                dismissible: true,
                matches_prompt: |prompt| matches!(prompt, Prompt::PluginInput(_)),
            },
            |pb, prompt, generation| match prompt {
                Prompt::PluginInput(request) => {
                    let snapshot = PluginInputSnapshot::from_request(&request);
                    Some((
                        snapshot.clone(),
                        render_plugin_input_dialog(
                            snapshot,
                            pb,
                            generation,
                            request.submit,
                            Some(pb.prompts().decisions()),
                        ),
                    ))
                }
                _ => None,
            },
            |pb, snapshot, generation| {
                render_plugin_input_dialog(snapshot, pb, generation, Rc::new(|_: String| {}), None)
            },
        );

        // 7. `Prompt::ArchivePassword` -> `ModalDialog` (`DialogSize::Sm`)
        let archive_password_modal = retained_prompt_modal(
            &ctx,
            RetainedModalSpec {
                size: DialogSize::Sm,
                class: "",
                dismissible: true,
                matches_prompt: |prompt| matches!(prompt, Prompt::ArchivePassword(_)),
            },
            |pb, prompt, generation| match prompt {
                Prompt::ArchivePassword(request) => {
                    let snapshot = ArchivePasswordSnapshot {
                        archive_name: request.archive_name,
                        initial_error: request.initial_error,
                    };
                    Some((
                        snapshot.clone(),
                        render_archive_password_dialog(
                            snapshot,
                            pb,
                            generation,
                            request.respond,
                            Some(pb.prompts().decisions()),
                        ),
                    ))
                }
                _ => None,
            },
            |pb, snapshot, generation| {
                render_archive_password_dialog(snapshot, pb, generation, Rc::new(|_| {}), None)
            },
        );

        // 8. `Prompt::Compress` -> `ModalDialog` (`DialogSize::Sm`)
        let compress_modal = retained_prompt_modal(
            &ctx,
            RetainedModalSpec {
                size: DialogSize::Sm,
                class: "",
                dismissible: true,
                matches_prompt: |prompt| matches!(prompt, Prompt::Compress(_)),
            },
            |pb, prompt, generation| match prompt {
                Prompt::Compress(request) => {
                    let snapshot = CompressSnapshot::from_request(&request);
                    Some((
                        snapshot.clone(),
                        render_compress_dialog(
                            snapshot,
                            pb,
                            generation,
                            request.submit,
                            Some(pb.prompts().decisions()),
                        ),
                    ))
                }
                _ => None,
            },
            |pb, snapshot, generation| {
                render_compress_dialog(snapshot, pb, generation, Rc::new(|_| {}), None)
            },
        );

        (
            view! {
                AboutDialog(
                    open = Binding::controlled(
                        about_open,
                        move |next: bool| {
                            if !next
                                && matches!(
                                    about_cancel.prompts().active().get_untracked(),
                                    Prompt::About
                                )
                            {
                                about_cancel.cancel_prompt();
                            }
                        },
                    ),
                    application = Application::cargo("gds-files"),
                )
                ConfirmDialog(
                    open = Binding::controlled(confirm_open, |_| {}),
                    size = DialogSize::Sm,
                    title = confirm_title,
                    description = confirm_message,
                    icon = confirm_icon,
                    primary_icon = confirm_primary_icon,
                    items = confirm_items,
                    overflow_text = confirm_overflow,
                    confirm_label = confirm_primary,
                    cancel_label = confirm_cancel_lbl,
                    destructive = confirm_destructive,
                    generation = gen_sig,
                    on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
                        let cb = *cb_slot_run.borrow();
                        if let Some(cb) = cb {
                            cb.run(decision);
                        }
                    }),
                )
            },
            name_modal,
            conflict_modal,
            unlock_modal,
            archive_password_modal,
            compress_modal,
            plugin_input_modal,
        )
    }))
}
