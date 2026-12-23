//! Searchable multi-select combobox (`MultiSelectField`) with removable chips and optional item creation.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RwSignal, Signal, UnsyncCallback};
use zgui::view::ListenerOptions;
use zgui::vocab::{Key, NamedKey, PointerButton, Role};
use zgui::{component, view};
use zgui_ui_primitives::{Align, Binding, Controllable, Placement, Side};

use super::chip_input::{ChipInputShellProps, ChipItem, handle_backspace_pop_chip};
use super::install_field_stylesheets;
use crate::ui::icon::{IconName, IconProps};
use crate::ui::popover::AnchoredPopoverProps;
use crate::ui::support::i18n_text_or;

/// One selectable option in [`MultiSelectField`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MultiSelectOption {
    pub value: String,
    pub label: String,
    pub keywords: Vec<String>,
    pub icon: Option<IconName>,
    pub swatch_css: Option<String>,
    pub disabled: bool,
}

impl MultiSelectOption {
    #[must_use]
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            keywords: Vec::new(),
            icon: None,
            swatch_css: None,
            disabled: false,
        }
    }

    #[must_use]
    pub fn keywords(mut self, keywords: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.keywords = keywords.into_iter().map(Into::into).collect();
        self
    }

    #[must_use]
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    #[must_use]
    pub fn swatch(mut self, css_color: impl Into<String>) -> Self {
        self.swatch_css = Some(css_color.into());
        self
    }

    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// Filters `options` case-insensitively by label, value, or hidden keywords.
#[must_use]
pub fn filter_multi_options(options: &[MultiSelectOption], query: &str) -> Vec<MultiSelectOption> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return options.to_vec();
    }
    options
        .iter()
        .filter(|opt| {
            opt.label.to_ascii_lowercase().contains(&q)
                || opt.value.to_ascii_lowercase().contains(&q)
                || opt
                    .keywords
                    .iter()
                    .any(|kw| kw.to_ascii_lowercase().contains(&q))
        })
        .cloned()
        .collect()
}

/// Toggles `value` inside `selected`, respecting an optional `max_values` cap.
pub fn toggle_multi_value(selected: &mut Vec<String>, value: &str, max_values: Option<usize>) {
    if let Some(pos) = selected.iter().position(|v| v == value) {
        selected.remove(pos);
        return;
    }
    if max_values.is_some_and(|cap| selected.len() >= cap) {
        return;
    }
    selected.push(value.to_owned());
}

fn creatable_candidate(
    creatable: bool,
    raw: &str,
    options: &[MultiSelectOption],
    chosen: &[String],
) -> Option<String> {
    if !creatable {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let exists = options
        .iter()
        .any(|o| o.value.eq_ignore_ascii_case(trimmed) || o.label.eq_ignore_ascii_case(trimmed))
        || chosen.iter().any(|v| v.eq_ignore_ascii_case(trimmed));
    (!exists).then(|| trimmed.to_owned())
}

/// Searchable multi-select combobox with inline removable [`Tag`](crate::ui::Tag) chips and optional creatable values.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
#[component]
pub fn MultiSelectField(
    #[prop(into, optional)] values: Binding<Vec<String>>,
    #[prop(default = Vec::new())] default_values: Vec<String>,
    #[prop(optional)] on_change: Option<UnsyncCallback<Vec<String>>>,
    #[prop(into)] options: Signal<Vec<MultiSelectOption>, LocalStorage>,
    #[prop(default = false)] creatable: bool,
    #[prop(optional)] max_values: Option<usize>,
    #[prop(into, optional)] placeholder: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] empty_text: Option<Signal<String, LocalStorage>>,
    #[prop(default = false)] compact: bool,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] invalid: Signal<bool, LocalStorage>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] labelled_by: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_field_stylesheets();
    let anchor = NodeRef::new();
    let entry_ref = NodeRef::new();
    let chosen = Controllable::new(values, default_values, on_change);
    let open = RwSignal::new_local(false);
    let query = RwSignal::new_local(String::new());
    let active_idx = RwSignal::new_local(0usize);

    let filtered =
        Signal::derive_local(move || options.with(|list| filter_multi_options(list, &query.get())));

    let toggle_value = move |val: String| {
        if disabled.get_untracked() {
            return;
        }
        let mut next = chosen.get_untracked();
        toggle_multi_value(&mut next, &val, max_values);
        chosen.set(next);
    };

    let query_bind = Binding::controlled(
        Signal::derive_local(move || query.get()),
        move |next: String| {
            query.set(next);
            active_idx.set(0);
            if !disabled.get_untracked() {
                open.set(true);
            }
        },
    );
    let open_bind = Binding::controlled(
        Signal::derive_local(move || open.get()),
        move |next: bool| open.set(next),
    );

    let ph = placeholder.unwrap_or_else(|| {
        Signal::derive_local(|| i18n_text_or("multiselect-placeholder", "Select options…"))
    });
    let empty_sig = empty_text.unwrap_or_else(|| {
        Signal::derive_local(|| i18n_text_or("multiselect-empty", "No matching options"))
    });

    let chips = Signal::derive_local(move || {
        let opts = options.get();
        chosen
            .get()
            .into_iter()
            .map(|val| {
                let opt = opts.iter().find(|o| o.value == val);
                ChipItem {
                    label: opt.map(|o| o.label.clone()).unwrap_or(val),
                    dot_color: opt.and_then(|o| o.swatch_css.clone()),
                }
            })
            .collect()
    });

    let can_create_text = move || {
        let raw = query.get();
        let selected = chosen.get();
        options.with(|list| creatable_candidate(creatable, &raw, list, &selected))
    };

    let can_create_text_untracked = move || {
        let raw = query.get_untracked();
        let selected = chosen.get_untracked();
        options.with_untracked(|list| creatable_candidate(creatable, &raw, list, &selected))
    };

    let entry_attrs = Attrs::new()
        .listener(
            events::FOCUS_IN,
            ListenerOptions::DEFAULT,
            move |_: &mut EventCx<'_, events::FocusIn>| {
                if !disabled.get_untracked() {
                    open.set(true);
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
                if handle_backspace_pop_chip(ev, query.with_untracked(String::is_empty), chosen) {
                    return;
                }
                let list = filtered.get_untracked();
                match ev.key {
                    Key::Named(NamedKey::ArrowDown) => {
                        ev.prevent_default();
                        ev.stop_propagation();
                        open.set(true);
                        if !list.is_empty() {
                            active_idx.update(|i| *i = (*i + 1) % list.len());
                        }
                    }
                    Key::Named(NamedKey::ArrowUp) => {
                        ev.prevent_default();
                        ev.stop_propagation();
                        open.set(true);
                        if !list.is_empty() {
                            active_idx.update(|i| *i = (*i + list.len() - 1) % list.len());
                        }
                    }
                    Key::Named(NamedKey::Enter) => {
                        ev.prevent_default();
                        ev.stop_propagation();
                        let idx = active_idx.get_untracked();
                        if let Some(opt) = list.get(idx).filter(|o| !o.disabled) {
                            toggle_value(opt.value.clone());
                            query.set(String::new());
                        } else if let Some(created) = can_create_text_untracked() {
                            toggle_value(created);
                            query.set(String::new());
                        }
                    }
                    Key::Named(NamedKey::Escape) => {
                        ev.prevent_default();
                        ev.stop_propagation();
                        open.set(false);
                    }
                    _ => {}
                }
            },
        );

    view! {
        box(class = "gds-multi-select-host", class = class, {..attrs}) {
            ChipInputShell(
                chips = chips,
                on_remove = UnsyncCallback::new(move |idx: usize| {
                    if let Some(val) = chosen.get_untracked().get(idx).cloned() {
                        toggle_value(val);
                    }
                }),
                entry_value = query_bind,
                entry_ref = entry_ref,
                shell_ref = anchor,
                shell_class = "gds-multi-select",
                chips_class = "gds-multi-select__chips",
                entry_class = "gds-multi-select__entry",
                compact = compact,
                disabled = disabled,
                invalid = invalid,
                placeholder = ph,
                label = label,
                labelled_by = labelled_by,
                on_shell_activate = UnsyncCallback::new(move |()| open.set(true)),
                entry_attrs = entry_attrs,
                trailing = AnyView::new(view! {
                    Icon(name = IconName::ChevronDown, size = 14.0, class = "gds-multi-select__chevron")
                }),
            )

            AnchoredPopover(
                anchor = anchor,
                open = open_bind,
                placement = Signal::stored_local(Placement::new(Side::Bottom, Align::Start)),
                focus_trap = false,
                label = label.unwrap_or(ph),
                class = "gds-multi-select__popover",
            ) {
                scroll(class = "gds-multi-select__scroll") {
                    column(class = "gds-multi-select__list", a11y:role = Role::ListBox) {
                        {move || {
                            let list = filtered.get();
                            let selected = chosen.get();
                            let active = active_idx.get().min(list.len().saturating_sub(1));
                            let create_opt = can_create_text();
                            if list.is_empty() && create_opt.is_none() {
                                return vec![AnyView::new(view! {
                                    box(class = "gds-multi-select__empty") {
                                        text(class = "gds-multi-select__empty-text") {
                                            {empty_sig.get()}
                                        }
                                    }
                                })];
                            }
                            let mut rows: Vec<AnyView> = list
                                .into_iter()
                                .enumerate()
                                .map(|(idx, opt)| {
                                    let is_selected = selected.iter().any(|v| v == &opt.value);
                                    let is_active = idx == active;
                                    let val = opt.value.clone();
                                    let lbl = opt.label.clone();
                                    let a11y_lbl = lbl.clone();
                                    let opt_disabled = opt.disabled;
                                    AnyView::new(view! {
                                        row(
                                            class = "gds-multi-select__item",
                                            attr:data-active = is_active.then(|| "true".to_owned()),
                                            attr:data-selected = is_selected.then(|| "true".to_owned()),
                                            attr:data-disabled = opt_disabled.then(|| "true".to_owned()),
                                            a11y:role = Role::ListBoxOption,
                                            a11y:label = a11y_lbl,
                                            a11y:selected = is_selected,
                                            a11y:disabled = opt_disabled,
                                            on:pointer_enter = move |_| active_idx.set(idx),
                                            on:pointer_down = |ev: &mut EventCx<'_, events::PointerDown>| {
                                                if ev.button == Some(PointerButton::Primary) {
                                                    ev.prevent_default();
                                                }
                                            },
                                            on:click = move |_| {
                                                if !opt_disabled {
                                                    toggle_value(val.clone());
                                                }
                                            },
                                        ) {
                                            box(class = "gds-multi-select__check", a11y:hidden = true) {
                                                {is_selected.then(|| AnyView::new(view! {
                                                    Icon(name = IconName::Check, size = 12.0)
                                                }))}
                                            }
                                            {opt.swatch_css.map(|css| AnyView::new(view! {
                                                box(
                                                    class = "gds-multi-select__swatch",
                                                    style:background-color = css,
                                                    a11y:hidden = true,
                                                ) {}
                                            }))}
                                            {opt.icon.map(|ic| AnyView::new(view! {
                                                Icon(name = ic, size = 14.0)
                                            }))}
                                            text(class = "gds-multi-select__item-label") { {lbl} }
                                        }
                                    })
                                })
                                .collect();
                            if let Some(created) = create_opt {
                                let create_active = rows.is_empty();
                                let add_val = created.clone();
                                let prompt = format!("+ Create \"{created}\"");
                                rows.push(AnyView::new(view! {
                                    row(
                                        class = "gds-multi-select__item gds-multi-select__item--create",
                                        attr:data-active = create_active.then(|| "true".to_owned()),
                                        a11y:role = Role::ListBoxOption,
                                        a11y:label = prompt.clone(),
                                        on:pointer_down = |ev: &mut EventCx<'_, events::PointerDown>| {
                                            if ev.button == Some(PointerButton::Primary) {
                                                ev.prevent_default();
                                            }
                                        },
                                        on:click = move |_| {
                                            toggle_value(add_val.clone());
                                            query.set(String::new());
                                        },
                                    ) {
                                        Icon(name = IconName::Plus, size = 13.0)
                                        text(class = "gds-multi-select__item-label") { {prompt} }
                                    }
                                }));
                            }
                            rows
                        }}
                    }
                }
            }
        }
    }
}
