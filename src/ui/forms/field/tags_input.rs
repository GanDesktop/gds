//! Multi-tag chip input field combining inline removable [`Tag`](crate::ui::Tag) pills with keyboard entry.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, UnsyncCallback};
use zgui::view::{AttrName, CustomPropertyName};
use zgui::vocab::{Key, NamedKey, PointerButton};
use zgui::{component, view};
use zgui_ui::InputProps;
use zgui_ui_primitives::{Binding, Controllable};

use super::{install_field_stylesheets, quote_css_string};
use crate::ui::badge::{TagProps, TagSize, TagTone};

/// Splits raw text on commas/semicolons, trims tokens, deduplicates case-insensitively, and enforces `max_tags`.
pub fn append_tags_from_text(
    existing: &mut Vec<String>,
    raw: &str,
    max_tags: Option<usize>,
) -> bool {
    let mut changed = false;
    for part in raw.split([',', '，', ';']) {
        let token = part.trim();
        if token.is_empty() {
            continue;
        }
        if max_tags.is_some_and(|limit| existing.len() >= limit) {
            break;
        }
        if !existing.iter().any(|item| item.eq_ignore_ascii_case(token)) {
            existing.push(token.to_owned());
            changed = true;
        }
    }
    changed
}

/// Inline multi-value tag/chip input supporting Enter/comma commits and Backspace deletion.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn TagsInputField(
    #[prop(into, optional)] values: Binding<Vec<String>>,
    #[prop(default = Vec::new())] default_values: Vec<String>,
    #[prop(optional)] on_change: Option<UnsyncCallback<Vec<String>>>,
    #[prop(into, optional)] draft: Binding<String>,
    #[prop(optional)] max_tags: Option<usize>,
    #[prop(into, optional)] placeholder: Option<Signal<String, LocalStorage>>,
    #[prop(default = false)] compact: bool,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] invalid: Signal<bool, LocalStorage>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] labelled_by: Option<NodeRef>,
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_field_stylesheets();
    let entry_ref = node_ref.unwrap_or_default();
    let tags = Controllable::new(values, default_values, on_change);
    let draft_state = Controllable::new(draft, String::new(), None);

    let commit_raw = move |raw: &str| {
        let mut next = tags.get_untracked();
        if append_tags_from_text(&mut next, raw, max_tags) {
            tags.set(next);
        }
        draft_state.set(String::new());
    };

    let draft_bind = Binding::controlled(
        Signal::derive_local(move || draft_state.get()),
        move |next: String| {
            if next.contains([',', '，', ';']) {
                commit_raw(&next);
            } else {
                draft_state.set(next);
            }
        },
    );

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

    let mut input_attrs = Attrs::new();
    if let Some(ph) = placeholder {
        input_attrs = input_attrs
            .custom_property(
                CustomPropertyName::new("zui-field-placeholder"),
                move || {
                    let show = tags.get().is_empty();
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
        input_attrs = input_attrs.a11y_from(A11yBinding::unspecified().label(move || lbl.get()));
    }

    view! {
        row(
            class = "gds-tags-input",
            {..own},
            class = class,
            {..attrs},
            on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                if ev.button == Some(PointerButton::Primary) && !disabled.get_untracked() {
                    entry_ref.focus();
                }
            },
        ) {
            {move || {
                let is_disabled = disabled.get();
                tags.get()
                    .into_iter()
                    .enumerate()
                    .map(|(idx, item)| {
                        AnyView::new(view! {
                            Tag(
                                tone = TagTone::Secondary,
                                size = TagSize::Xs,
                                closable = !is_disabled,
                                on_close = UnsyncCallback::new(move |()| {
                                    let mut next = tags.get_untracked();
                                    if idx < next.len() {
                                        next.remove(idx);
                                        tags.set(next);
                                    }
                                }),
                            ) {
                                {item}
                            }
                        })
                    })
                    .collect::<Vec<_>>()
            }}
            Input(
                value = draft_bind,
                disabled = disabled,
                invalid = invalid,
                labelled_by = labelled_by,
                node_ref = entry_ref,
                class = "gds-tags-input__entry",
                {..input_attrs},
                on:focus_out = move |_| {
                    let raw = draft_state.get_untracked();
                    if !raw.trim().is_empty() {
                        commit_raw(&raw);
                    }
                },
                on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                    if disabled.get_untracked() {
                        return;
                    }
                    match ev.key {
                        Key::Named(NamedKey::Enter) => {
                            let raw = draft_state.get_untracked();
                            if !raw.trim().is_empty() {
                                ev.prevent_default();
                                ev.stop_propagation();
                                commit_raw(&raw);
                            }
                        }
                        Key::Named(NamedKey::Backspace)
                            if draft_state.get_untracked().is_empty() =>
                        {
                            let mut next = tags.get_untracked();
                            if next.pop().is_some() {
                                ev.prevent_default();
                                ev.stop_propagation();
                                tags.set(next);
                            }
                        }
                        _ => {}
                    }
                },
            ) {}
        }
    }
}
