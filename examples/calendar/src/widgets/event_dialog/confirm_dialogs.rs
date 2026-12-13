//! Recurring-aware Delete Event and Reschedule Scope confirmation dialogs.

use gds::{
    i18n::text_untracked as text,
    ui::{
        IconName,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        dialog::{
            ConfirmDialogProps, DialogDecision, DialogDescriptionProps, DialogFooterProps,
            DialogHeaderProps, DialogSize, DialogTitleProps, ModalDialogProps,
        },
    },
};
use zgui::{component, prelude::*, reactive::UnsyncCallback, view, view::install_stylesheet};
use zgui_ui_primitives::Binding;

use super::{CSS, SHEET};
use crate::{
    entities::{DragScopeChoice, EditScope},
    features::workspace_state::CalendarController,
};

#[component]
pub fn DeleteEventDialog(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let is_recurring = Signal::derive_local(move || {
        controller
            .delete_prompt
            .with(|p| p.as_ref().is_some_and(|d| d.recurring))
    });
    let title = Signal::derive_local(move || {
        if is_recurring.get() {
            text("cal-del-recurring-title")
        } else {
            text("cal-del-title")
        }
    });
    let description = Signal::derive_local(move || {
        controller
            .delete_prompt
            .with(|p| p.as_ref().map(|d| d.summary.clone()).unwrap_or_default())
    });

    let non_recurring_open =
        Signal::derive_local(move || controller.delete_open.get() && !is_recurring.get());
    let recurring_open =
        Signal::derive_local(move || controller.delete_open.get() && is_recurring.get());

    let single_binding = Binding::controlled(non_recurring_open, move |open: bool| {
        if !open {
            controller.delete_open.set(false);
        }
    });
    let recurring_binding = Binding::controlled(recurring_open, move |open: bool| {
        if !open {
            controller.delete_open.set(false);
        }
    });

    view! {
        box {
            ConfirmDialog(
                open = single_binding,
                generation = controller.delete_gen,
                title = title,
                description = description,
                confirm_label = Signal::derive_local(|| text("cal-delete")),
                cancel_label = Signal::derive_local(|| text("cal-cancel")),
                destructive = true,
                on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
                    if decision == DialogDecision::Confirm {
                        controller.confirm_delete(EditScope::Series);
                    }
                }),
            )
            ModalDialog(
                open = recurring_binding,
                size = DialogSize::Sm,
                generation = controller.delete_gen,
            ) {
                DialogHeader {
                    DialogTitle { {move || text("cal-del-recurring-title")} }
                    DialogDescription { {move || description.get()} }
                }
                column(class = "cal-del-choices") {
                    text(class = "cal-ed-sub") { {move || text("cal-del-recurring-desc")} }
                    row(class = "cal-del-btns") {
                        Button(
                            variant = ButtonVariant::Outline,
                            size = ButtonSize::Sm,
                            on:click = move |_| {
                                controller.delete_open.set(false);
                                if let Some(p) = controller.delete_prompt.get_untracked() {
                                    controller.confirm_delete(EditScope::Occurrence(p.occurrence));
                                }
                            },
                        ) { {text("cal-ed-this-occ")} }
                        Button(
                            variant = ButtonVariant::Destructive,
                            size = ButtonSize::Sm,
                            icon = IconName::Trash,
                            on:click = move |_| {
                                controller.delete_open.set(false);
                                controller.confirm_delete(EditScope::Series);
                            },
                        ) { {text("cal-ed-entire-series")} }
                    }
                }
                DialogFooter {
                    Button(
                        variant = ButtonVariant::Outline,
                        size = ButtonSize::Sm,
                        on:click = move |_| controller.delete_open.set(false),
                    ) { {text("cal-cancel")} }
                }
            }
        }
    }
}

#[component]
pub fn RescheduleRecurringDialog(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let subtitle = Signal::derive_local(move || {
        controller.reschedule_prompt.with(|p| {
            p.as_ref()
                .map(|r| format!("{} · {}", r.occurrence.event.summary, r.preview_label))
                .unwrap_or_default()
        })
    });

    view! {
        ModalDialog(
            open = controller.reschedule_open,
            size = DialogSize::Sm,
            generation = controller.reschedule_gen,
        ) {
            DialogHeader {
                DialogTitle { {move || text("cal-reschedule-title")} }
                DialogDescription { {move || subtitle.get()} }
            }
            column(class = "cal-del-choices") {
                text(class = "cal-ed-sub") { {move || text("cal-reschedule-desc")} }
                row(class = "cal-del-btns") {
                    Button(
                        variant = ButtonVariant::Default,
                        size = ButtonSize::Sm,
                        on:click = move |_| {
                            controller.reschedule_open.set(false);
                            controller.commit_pending_reschedule(DragScopeChoice::SingleOccurrence);
                        },
                    ) { {text("cal-ed-this-occ")} }
                    Button(
                        variant = ButtonVariant::Outline,
                        size = ButtonSize::Sm,
                        on:click = move |_| {
                            controller.reschedule_open.set(false);
                            controller.commit_pending_reschedule(DragScopeChoice::EntireSeries);
                        },
                    ) { {text("cal-ed-entire-series")} }
                }
            }
            DialogFooter {
                Button(
                    variant = ButtonVariant::Outline,
                    size = ButtonSize::Sm,
                    on:click = move |_| controller.reschedule_open.set(false),
                ) { {text("cal-cancel")} }
            }
        }
    }
}
