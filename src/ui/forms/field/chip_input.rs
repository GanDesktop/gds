//! Shared inline removable-chip input shell used by [`super::MultiSelectField`] and
//! [`super::TagsInputField`].

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, UnsyncCallback};
use zgui::view::{AttrName, CustomPropertyName, Either};
use zgui::vocab::{Key, NamedKey, PointerButton};
use zgui::{component, view};
use zgui_ui::InputProps;
use zgui_ui_primitives::{Binding, Controllable};

use super::quote_css_string;
use crate::ui::badge::{TagProps, TagSize, TagTone};

/// Display model for one removable chip rendered inside [`ChipInputShell`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ChipItem {
    pub(super) label: String,
    pub(super) dot_color: Option<String>,
}

/// Pops the last selected chip on `Backspace` when the inline entry draft is empty.
pub(super) fn handle_backspace_pop_chip(
    ev: &mut EventCx<'_, events::KeyDown>,
    draft_empty: bool,
    items: Controllable<Vec<String>>,
) -> bool {
    if !draft_empty || ev.key != Key::Named(NamedKey::Backspace) {
        return false;
    }
    let mut next = items.get_untracked();
    if next.pop().is_some() {
        ev.prevent_default();
        ev.stop_propagation();
        items.set(next);
        return true;
    }
    false
}

/// Shared inline chip + text-entry container with removable [`Tag`](crate::ui::Tag) pills,
/// empty-only placeholder display, focus forwarding, and optional trailing adornment.
#[allow(clippy::too_many_arguments)]
#[component]
pub(super) fn ChipInputShell(
    chips: Signal<Vec<ChipItem>, LocalStorage>,
    on_remove: UnsyncCallback<usize>,
    entry_value: Binding<String>,
    entry_ref: NodeRef,
    shell_class: &'static str,
    #[prop(optional)] chips_class: Option<&'static str>,
    entry_class: &'static str,
    #[prop(default = false)] compact: bool,
    disabled: Signal<bool, LocalStorage>,
    invalid: Signal<bool, LocalStorage>,
    #[prop(optional)] placeholder: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] labelled_by: Option<NodeRef>,
    #[prop(optional)] shell_ref: Option<NodeRef>,
    #[prop(optional)] on_shell_activate: Option<UnsyncCallback<()>>,
    #[prop(optional)] entry_attrs: Attrs,
    #[prop(optional)] trailing: Option<AnyView>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    let own = Attrs::new()
        .attribute(
            AttrName::new("data-compact"),
            compact.then(|| "true".to_owned()),
        )
        .attribute(AttrName::new("data-disabled"), move || {
            disabled.get().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-invalid"), move || {
            invalid.get().then(|| "true".to_owned())
        });

    let mut resolved_entry_attrs = Attrs::new();
    if let Some(ph) = placeholder {
        resolved_entry_attrs = resolved_entry_attrs
            .custom_property(
                CustomPropertyName::new("zui-field-placeholder"),
                move || {
                    let show = chips.with(Vec::is_empty);
                    Some(if show {
                        quote_css_string(&ph.get())
                    } else {
                        "\"\"".to_owned()
                    })
                },
            )
            .a11y_from(A11yBinding::unspecified().placeholder(move || ph.get()));
    }
    if let Some(lbl) = label {
        resolved_entry_attrs =
            resolved_entry_attrs.a11y_from(A11yBinding::unspecified().label(move || lbl.get()));
    }
    resolved_entry_attrs = resolved_entry_attrs.merged(entry_attrs);

    let chips_view = move || {
        let is_disabled = disabled.get();
        chips
            .get()
            .into_iter()
            .enumerate()
            .map(|(idx, chip)| {
                AnyView::new(view! {
                    Tag(
                        tone = TagTone::Secondary,
                        size = TagSize::Xs,
                        dot_color = Signal::stored_local(chip.dot_color),
                        closable = Signal::stored_local(!is_disabled),
                        on_close = UnsyncCallback::new(move |()| on_remove.run(idx)),
                    ) {
                        {chip.label}
                    }
                })
            })
            .collect::<Vec<_>>()
    };

    let entry_view = view! {
        Input(
            value = entry_value,
            disabled = disabled,
            invalid = invalid,
            labelled_by = labelled_by,
            node_ref = entry_ref,
            class = entry_class,
            {..resolved_entry_attrs},
        ) {}
    };

    let body = match chips_class {
        Some(wrap_class) => Either::Left(view! {
            row(class = wrap_class) {
                {chips_view}
                {entry_view}
            }
        }),
        None => Either::Right(view! {
            {chips_view}
            {entry_view}
        }),
    };

    view! {
        row(
            node_ref = shell_ref.unwrap_or_default(),
            class = shell_class,
            {..own},
            class = class,
            {..attrs},
            on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                if ev.button == Some(PointerButton::Primary) && !disabled.get_untracked() {
                    if let Some(cb) = on_shell_activate {
                        cb.run(());
                    }
                    entry_ref.focus();
                }
            },
        ) {
            {body}
            {trailing}
        }
    }
}
