//! Multi-tag chip input field combining inline removable [`Tag`](crate::ui::Tag) pills with keyboard entry.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, UnsyncCallback};
use zgui::view::ListenerOptions;
use zgui::vocab::{Key, NamedKey};
use zgui::{component, view};
use zgui_ui_primitives::{Binding, Controllable};

use super::chip_input::{ChipInputShellProps, ChipItem, handle_backspace_pop_chip};
use super::install_field_stylesheets;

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

    let chips = Signal::derive_local(move || {
        tags.get()
            .into_iter()
            .map(|label| ChipItem {
                label,
                dot_color: None,
            })
            .collect()
    });

    let entry_attrs = Attrs::new()
        .listener(
            events::FOCUS_OUT,
            ListenerOptions::DEFAULT,
            move |_: &mut EventCx<'_, events::FocusOut>| {
                let raw = draft_state.get_untracked();
                if !raw.trim().is_empty() {
                    commit_raw(&raw);
                }
            },
        )
        .listener(
            events::KEY_DOWN,
            ListenerOptions::DEFAULT,
            move |ev: &mut EventCx<'_, events::KeyDown>| {
                if disabled.get_untracked() {
                    return;
                }
                if handle_backspace_pop_chip(ev, draft_state.get_untracked().is_empty(), tags) {
                    return;
                }
                if ev.key == Key::Named(NamedKey::Enter) {
                    let raw = draft_state.get_untracked();
                    if !raw.trim().is_empty() {
                        ev.prevent_default();
                        ev.stop_propagation();
                        commit_raw(&raw);
                    }
                }
            },
        );

    view! {
        ChipInputShell(
            chips = chips,
            on_remove = UnsyncCallback::new(move |idx: usize| {
                let mut next = tags.get_untracked();
                if idx < next.len() {
                    next.remove(idx);
                    tags.set(next);
                }
            }),
            entry_value = draft_bind,
            entry_ref = entry_ref,
            shell_class = "gds-tags-input",
            entry_class = "gds-tags-input__entry",
            compact = compact,
            disabled = disabled,
            invalid = invalid,
            placeholder = placeholder,
            label = label,
            labelled_by = labelled_by,
            entry_attrs = entry_attrs,
            class = class,
            {..attrs}
        )
    }
}
