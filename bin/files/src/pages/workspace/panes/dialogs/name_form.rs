use std::{cell::Cell, ffi::OsString, rc::Rc};

use gds::ui::field::InputFieldProps;
use gds::ui::{IconProps, ImeComposition, support::install_mount_focus};
use zgui::prelude::*;
use zgui::reactive::{RwSignal, Signal};
use zgui::view::install_stylesheet;
use zgui::vocab::Role;
use zgui::{include_css, view};

use super::shared::{
    dialog_input_attrs, handle_modal_root_key_down, install_clear_error_on_change,
    register_submit_cancel_decision,
};
use crate::pages::workspace::state::{
    context::Context,
    model::Prompt,
    name_form::{NameForm, PromptDecisionSlot},
};
use crate::shared::i18n;
use gds::ui::feedback::dialog::{
    DialogActionsProps, DialogFooterProps, DialogHeaderProps, DialogTitleProps,
};

const NAME_FORM_SHEET: &str = "gds-files-name-form";
const NAME_FORM_CSS: &str = include_css!("name_form.css");

pub(in crate::pages::workspace) fn render_name_form(
    form: NameForm,
    ctx: &Context,
    generation: u64,
    submit: Rc<dyn Fn(OsString)>,
    decision_slot: Option<&PromptDecisionSlot>,
) -> AnyView {
    if zgui::view::current_host().is_some() {
        install_stylesheet(NAME_FORM_SHEET, NAME_FORM_CSS);
    }

    let presentation = form.presentation();
    let value = RwSignal::new_local(presentation.initial_text.clone());
    let error = RwSignal::new_local(Option::<String>::None);
    let ime = ImeComposition::new();
    let settled = Rc::new(Cell::new(false));
    let input_node = NodeRef::new();

    if decision_slot.is_some() {
        let initial_text = presentation.initial_text;
        let initial_selection = presentation.initial_selection;
        install_mount_focus(input_node, move |node| {
            node.focus();
            node.set_value(&initial_text);
            node.set_selection(initial_selection.clone());
        });
    }

    install_clear_error_on_change(move || value.get(), error);

    let title = presentation.title;
    let header_icon = presentation.header_icon;
    let primary_icon = presentation.primary_icon;
    let confirm_key = presentation.confirm_key;
    let cancel_key = presentation.cancel_key;
    let message = presentation.message_key.map(i18n::text);
    let placeholder = presentation
        .placeholder_key
        .map(|key| Signal::derive_local(move || i18n::text(key)));
    let confirm_label = Signal::derive_local(move || i18n::text(confirm_key));
    let cancel_label = Signal::derive_local(move || i18n::text(cancel_key));
    let invalid = Signal::derive_local(move || error.with(Option::is_some));

    let form = Rc::new(form);
    let ctx_submit = ctx.clone();
    let submit_form = form;
    let submit_settled = Rc::clone(&settled);
    let submit_action: Rc<dyn Fn()> = Rc::new(move || {
        if submit_settled.get()
            || !ctx_submit
                .prompts()
                .is_current(generation, |p| !matches!(p, Prompt::Closed))
        {
            return;
        }
        let current = value.get_untracked();
        match submit_form.checked_name(&current) {
            Ok(validated) => {
                submit_settled.set(true);
                error.set(None);
                // Close the active prompt before running `submit` so chained
                // dialogs (for example, sequential conflict resolution) are not
                // immediately overwritten with `Prompt::Closed`.
                if ctx_submit
                    .prompts()
                    .close_if_current(generation, |p| !matches!(p, Prompt::Closed))
                {
                    submit(validated);
                }
            }
            Err(label_id) => {
                error.set(Some(i18n::text_untracked(label_id)));
                input_node.focus();
            }
        }
    });

    let ctx_cancel = ctx.clone();
    let cancel_settled = settled;
    let cancel_action: Rc<dyn Fn()> = Rc::new(move || {
        if cancel_settled.get()
            || !ctx_cancel
                .prompts()
                .is_current(generation, |p| !matches!(p, Prompt::Closed))
        {
            return;
        }
        cancel_settled.set(true);
        ctx_cancel.cancel_prompt();
    });

    let decision_cb = register_submit_cancel_decision(
        &ime,
        decision_slot,
        Rc::clone(&submit_action),
        Rc::clone(&cancel_action),
    );
    let input_attrs =
        dialog_input_attrs(&ime, submit_action, Rc::clone(&cancel_action), decision_cb);
    let dialog_cancel = cancel_action;
    let dialog_ime = ime;

    AnyView::new(view! {
        column(
            class = "gds-files-name-form",
            on:key_down = move |event| {
                handle_modal_root_key_down(&dialog_ime, dialog_cancel.as_ref(), decision_cb, event);
            },
        ) {
            DialogHeader {
                {if let Some(icon) = header_icon {
                    AnyView::new(view! {
                        row(class = "gds-files-name-form__title-row") {
                            Icon(
                                name = icon,
                                size = 18.0,
                                class = "gds-files-name-form__title-icon",
                            )
                            DialogTitle { {title} }
                        }
                    })
                } else {
                    AnyView::new(view! {
                        DialogTitle { {title} }
                    })
                }}
            }
            {message.map(|text| view! {
                text(class = "gds-files-name-form__message") { {text} }
            })}
            InputField(
                value = value,
                placeholder = placeholder,
                invalid = invalid,
                node_ref = input_node,
                input_attrs = input_attrs,
            ) {}
            {move || error.get().map(|text| view! {
                text(
                    class = "gds-files-name-form__error",
                    a11y:role = Role::Alert,
                ) {
                    {text}
                }
            })}
            DialogFooter {
                DialogActions(
                    primary_label = confirm_label,
                    primary_icon = primary_icon,
                    cancel_label = cancel_label,
                    on_decision = decision_cb,
                )
            }
        }
    })
}
