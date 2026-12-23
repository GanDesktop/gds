use std::collections::HashMap;

use zgui::prelude::*;
use zgui::reactive::{
    LocalStorage, Memo, RenderEffect, RwSignal, Signal, UnsyncCallback, on_cleanup_local,
};
use zgui::view::{AttrName, ClassName, CustomPropertyName};
use zgui::vocab::{HasPopup, Key, NamedKey, PointerButton, Role, UiState};
use zgui::{component, view};
use zgui_ui::{
    AnchoredSurfaceProps, InputGroupAddonAlign, InputGroupAddonProps, InputGroupProps, InputProps,
};
use zgui_ui_primitives::{Align, Binding, Controllable, Placement, Side};

use super::input::InputFieldProps;
use super::virtual_dropdown::{
    VirtualDropdownListProps, VirtualDropdownRowProps, VirtualDropdownState,
};
use super::{clear_draft_signals, install_field_stylesheets, quote_css_string};
use crate::ui::icon::{IconName, IconProps};
use crate::ui::support::i18n_text_or;

const POPUP_MAX_LIST_HEIGHT: f32 = 376.0;
const PAGE_JUMP_ROWS: usize = 10;

/// Option entry for [`SearchChoiceField`], supporting display labels plus hidden search keywords.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchOption {
    pub value: String,
    pub label: String,
    pub keywords: Vec<String>,
}

impl SearchOption {
    #[must_use]
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            keywords: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_keywords(mut self, keywords: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.keywords = keywords.into_iter().map(Into::into).collect();
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PreparedOption {
    option: SearchOption,
    label_lower: String,
    value_lower: String,
    keywords_lower: Vec<String>,
}

impl PreparedOption {
    fn new(option: SearchOption) -> Self {
        let label_lower = option.label.to_lowercase();
        let value_lower = option.value.to_lowercase();
        let keywords_lower = option
            .keywords
            .iter()
            .map(|term| term.to_lowercase())
            .collect();
        Self {
            option,
            label_lower,
            value_lower,
            keywords_lower,
        }
    }

    fn matches_tokens(&self, tokens: &[String]) -> bool {
        tokens.iter().all(|needle| {
            self.label_lower.contains(needle.as_str())
                || self.value_lower.contains(needle.as_str())
                || self
                    .keywords_lower
                    .iter()
                    .any(|term| term.contains(needle.as_str()))
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SearchCatalogue {
    entries: Vec<PreparedOption>,
    pub(super) labels: HashMap<String, String>,
}

impl SearchCatalogue {
    pub(super) fn from_options(options: Vec<SearchOption>) -> Self {
        let mut labels = HashMap::with_capacity(options.len());
        let mut entries = Vec::with_capacity(options.len());
        for option in options {
            labels
                .entry(option.value.clone())
                .or_insert_with(|| option.label.clone());
            entries.push(PreparedOption::new(option));
        }
        Self { entries, labels }
    }

    fn all(&self) -> Vec<usize> {
        (0..self.entries.len()).collect()
    }

    pub(super) fn filter(&self, query: &str) -> Vec<usize> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return self.all();
        }
        let tokens: Vec<String> = trimmed.split_whitespace().map(str::to_lowercase).collect();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.matches_tokens(&tokens))
            .map(|(index, _)| index)
            .collect()
    }
}

#[derive(Clone, Copy)]
struct SearchChoiceState {
    dropdown: VirtualDropdownState,
    chosen: Controllable<String>,
    remembered: RwSignal<Option<(String, String)>, LocalStorage>,
    catalogue: Memo<SearchCatalogue>,
    filter: RwSignal<String, LocalStorage>,
    query_active: RwSignal<bool, LocalStorage>,
    filtered: Memo<Vec<usize>>,
}

impl SearchChoiceState {
    fn new(
        value: Binding<String>,
        options: Signal<Vec<SearchOption>, LocalStorage>,
        on_change: Option<UnsyncCallback<String>>,
        disabled: Signal<bool, LocalStorage>,
    ) -> Self {
        let filter = RwSignal::new_local(String::new());
        let query_active = RwSignal::new_local(false);
        let chosen = Controllable::new(value, String::new(), on_change);
        let remembered = RwSignal::new_local(None);
        let catalogue = Memo::new(move |_| SearchCatalogue::from_options(options.get()));
        let filtered = Memo::new(move |_| {
            if !query_active.get() {
                catalogue.with(SearchCatalogue::all)
            } else {
                let query = filter.get();
                catalogue.with(|cat| cat.filter(&query))
            }
        });
        let count = Signal::derive_local(move || filtered.with(Vec::len));
        let dropdown = VirtualDropdownState::new(count, disabled, move || {
            clear_draft_signals(query_active, filter);
        });

        Self {
            dropdown,
            chosen,
            remembered,
            catalogue,
            filter,
            query_active,
            filtered,
        }
    }

    fn chosen_label(self) -> String {
        let current = self.chosen.get();
        self.catalogue
            .with(|cat| cat.labels.get(&current).cloned())
            .or_else(|| {
                self.remembered.with(|pair| {
                    pair.as_ref()
                        .and_then(|(val, label)| (*val == current).then(|| label.clone()))
                })
            })
            .unwrap_or_default()
    }

    fn display_text(self) -> String {
        if self.dropdown.surface.is_open() && self.query_active.get() {
            self.filter.get()
        } else {
            self.chosen_label()
        }
    }

    fn reset_query(self) {
        clear_draft_signals(self.query_active, self.filter);
    }

    fn set_typed_query(self, text: String) {
        if self.dropdown.disabled.get_untracked() {
            return;
        }
        self.filter.set(text);
        if !self.query_active.get_untracked() {
            self.query_active.set(true);
        }
        self.dropdown.reset_to_top();
        self.dropdown.surface.open();
    }

    fn open_on_chosen(self) {
        if self.dropdown.disabled.get_untracked() {
            return;
        }
        self.reset_query();
        let current = self.chosen.get_untracked();
        let target = self.filtered.with_untracked(|indices| {
            if indices.is_empty() {
                None
            } else {
                Some(self.catalogue.with_untracked(|cat| {
                    indices
                        .iter()
                        .position(|&idx| {
                            cat.entries
                                .get(idx)
                                .is_some_and(|entry| entry.option.value == current)
                        })
                        .unwrap_or(0)
                }))
            }
        });
        self.dropdown.open_at(target);
    }

    fn pick_index(self, index: usize) -> bool {
        if self.dropdown.disabled.get_untracked() {
            return false;
        }
        let picked = self.filtered.with_untracked(|indices| {
            let &cat_idx = indices.get(index)?;
            self.catalogue.with_untracked(|cat| {
                cat.entries
                    .get(cat_idx)
                    .map(|entry| (entry.option.value.clone(), entry.option.label.clone()))
            })
        });
        let Some((value, label)) = picked else {
            return false;
        };
        self.remembered.set(Some((value.clone(), label)));
        self.chosen.set(value);
        self.dropdown.surface.close();
        self.reset_query();
        true
    }

    fn handle_key_down(self, ev: &mut EventCx<'_, events::KeyDown>) {
        if self.dropdown.disabled.get_untracked() {
            return;
        }
        let open = self.dropdown.surface.is_open_untracked();
        let Key::Named(named) = &ev.key else {
            return;
        };
        if matches!(named, NamedKey::Tab) {
            if open {
                self.dropdown.surface.close();
                self.reset_query();
            }
            return;
        }
        if !ev.modifiers.is_empty() {
            return;
        }
        match named {
            NamedKey::ArrowDown => {
                ev.prevent_default();
                ev.stop_propagation();
                if open {
                    self.dropdown.step_wrap(1);
                } else {
                    self.open_on_chosen();
                }
            }
            NamedKey::ArrowUp => {
                ev.prevent_default();
                ev.stop_propagation();
                if open {
                    self.dropdown.step_wrap(-1);
                } else {
                    self.open_on_chosen();
                }
            }
            NamedKey::PageDown if open => {
                ev.prevent_default();
                ev.stop_propagation();
                self.dropdown.step_page(true, PAGE_JUMP_ROWS);
            }
            NamedKey::PageUp if open => {
                ev.prevent_default();
                ev.stop_propagation();
                self.dropdown.step_page(false, PAGE_JUMP_ROWS);
            }
            NamedKey::Home if open => {
                ev.prevent_default();
                ev.stop_propagation();
                self.dropdown.jump_end(false);
            }
            NamedKey::End if open => {
                ev.prevent_default();
                ev.stop_propagation();
                self.dropdown.jump_end(true);
            }
            NamedKey::Enter if open => {
                if let Some(index) = self.dropdown.resolved_active.get_untracked()
                    && self.pick_index(index)
                {
                    ev.prevent_default();
                    ev.stop_propagation();
                }
            }
            NamedKey::Escape if open => {
                ev.prevent_default();
                ev.stop_propagation();
                self.dropdown.surface.close();
                self.reset_query();
            }
            _ => {}
        }
    }
}

#[component]
fn SearchChoiceRow(state: SearchChoiceState, index: usize) -> impl IntoView {
    let entry = Memo::new(move |_| {
        let cat_idx = state.filtered.with(|indices| indices.get(index).copied())?;
        state.catalogue.with(|cat| {
            cat.entries
                .get(cat_idx)
                .map(|item| (item.option.value.clone(), item.option.label.clone()))
        })
    });
    let is_chosen = Memo::new(move |_| {
        let current = state.chosen.get();
        entry.with(|item| item.as_ref().is_some_and(|(val, _)| *val == current))
    });
    let label = Signal::derive_local(move || {
        entry.with(|item| {
            item.as_ref()
                .map_or_else(String::new, |(_, label)| label.clone())
        })
    });

    view! {
        VirtualDropdownRow(
            dropdown = state.dropdown,
            index = index,
            item_class = "gds-search-choice-item",
            chosen = is_chosen,
            a11y_label = label,
            on_pick = UnsyncCallback::new(move |idx| {
                state.pick_index(idx);
            }),
            attr:data-value = move || entry.with(|item| item.as_ref().map(|(val, _)| val.clone())),
        ) {
            text(class = "gds-search-choice-item__label") {
                {move || label.get()}
            }
        }
    }
}

#[component]
fn SearchChoicePopup(
    state: SearchChoiceState,
    empty_text: Signal<String, LocalStorage>,
) -> impl IntoView {
    view! {
        VirtualDropdownList(
            dropdown = state.dropdown,
            list_class = "gds-search-choice-list",
            items_class = "gds-search-choice-list__items",
            row_height_var = "gds-choice-row-height",
            max_list_height = POPUP_MAX_LIST_HEIGHT,
            empty_text = empty_text,
            render_row = UnsyncCallback::new(move |index: usize| {
                AnyView::new(view! { SearchChoiceRow(state = state, index = index) })
            }),
        )
    }
}

pub(super) fn default_search_empty_text() -> String {
    i18n_text_or("form-no-matches", "No matches")
}

/// Searchable choice combobox supporting matching on both visible labels and hidden keywords,
/// backed by a pre-normalized catalogue and virtualized popup list.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn SearchChoiceField(
    #[prop(into, optional)] value: Binding<String>,
    #[prop(into)] options: Signal<Vec<SearchOption>, LocalStorage>,
    #[prop(into, optional)] placeholder: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] empty_text: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] on_change: Option<UnsyncCallback<String>>,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] labelled_by: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_field_stylesheets();
    let empty_text = empty_text.unwrap_or_else(|| Signal::derive_local(default_search_empty_text));
    let state = SearchChoiceState::new(value, options, on_change, disabled);
    let surface = state.dropdown.surface.provide();
    crate::app::ui::register_transient_overlay(surface);
    let trigger = surface.trigger();

    let typed = Binding::controlled(
        Signal::derive_local(move || state.display_text()),
        move |text: String| state.set_typed_query(text),
    );

    let mut semantics = state.dropdown.combobox_a11y(move || state.display_text());
    if let Some(placeholder) = placeholder {
        semantics = semantics.placeholder(move || placeholder.get());
    }
    if let Some(text) = label {
        semantics = semantics.label(move || text.get());
    }
    if let Some(target) = labelled_by {
        semantics = semantics.labelled_by(target);
    }

    let mut own_input = Attrs::new()
        .class_toggle(ClassName::new("zui-input-group__field"), true)
        .class_toggle(ClassName::new("zui-combobox__input"), true)
        .class_toggle(ClassName::new("gds-search-choice-field__input"), true)
        .attribute(AttrName::new("data-state"), move || {
            Some(surface.state_name().to_owned())
        })
        .a11y_from(semantics);
    if let Some(placeholder) = placeholder {
        own_input = own_input.custom_property(
            CustomPropertyName::new("zui-field-placeholder"),
            move || Some(quote_css_string(&placeholder.get())),
        );
    }

    let on_pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
        if ev.button == Some(PointerButton::Primary)
            && !state.dropdown.disabled.get_untracked()
            && !surface.is_open_untracked()
        {
            state.open_on_chosen();
        }
    };
    let on_click = move |_: &mut EventCx<'_, events::Click>| {
        if !state.dropdown.disabled.get_untracked() && !surface.is_open_untracked() {
            state.open_on_chosen();
        }
    };
    let on_key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
        state.handle_key_down(ev);
    };

    let input_group = view! {
        InputGroup(
            disabled = disabled,
            class = "gds-search-choice-field",
        ) {
            Input(
                node_ref = trigger,
                value = typed,
                disabled = disabled,
                on:pointer_down = on_pointer_down,
                on:click = on_click,
                on:key_down = on_key_down,
                {..own_input},
                {..attrs},
                class = class,
            ) {}
            InputGroupAddon(
                align = InputGroupAddonAlign::InlineEnd,
                class = "gds-search-choice-field__addon",
                a11y:hidden = true,
            ) {
                Icon(name = IconName::ChevronDown, size = 16.0, class = "zui-combobox__mark")
            }
        }
    };

    let popup = view! {
        AnchoredSurface(
            state = surface,
            placement = {Placement::new(Side::Bottom, Align::Start)},
            offset = 4.0,
            role = {Role::ListBox},
            dismiss_on_outside_press = {true},
            class = "zui-combobox__list gds-search-choice-popup",
        ) {
            SearchChoicePopup(state = state, empty_text = empty_text)
        }
    };

    (input_group.into_view(), popup.into_view())
}

/// Compact choice trigger with search and keyboard navigation inside the popup.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn SearchChoiceButton(
    #[prop(into)] value: Binding<String>,
    #[prop(into)] options: Signal<Vec<SearchOption>, LocalStorage>,
    #[prop(into)] label: Signal<String, LocalStorage>,
    #[prop(into)] search_label: Signal<String, LocalStorage>,
    #[prop(into)] empty_text: Signal<String, LocalStorage>,
    #[prop(into)] placeholder: Signal<String, LocalStorage>,
    #[prop(default = Placement::new(Side::Left, Align::Start))] placement: Placement,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(optional)] on_change: Option<UnsyncCallback<String>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_field_stylesheets();
    let state = SearchChoiceState::new(value, options, on_change, disabled);
    let surface = state.dropdown.surface.provide();
    crate::app::ui::register_transient_overlay(surface);
    let trigger = surface.trigger();
    let search = NodeRef::new();
    let focus = RenderEffect::new(move |previous: Option<bool>| {
        let ready = surface.is_open() && search.get().is_some();
        if ready && previous != Some(true) {
            search.focus();
        }
        ready
    });
    on_cleanup_local(move || drop(focus));
    let chosen = Memo::new(move |_| {
        let name = state.chosen_label();
        if name.is_empty() {
            placeholder.get()
        } else {
            name
        }
    });
    let query = Binding::controlled(
        Signal::derive_local(move || state.filter.get()),
        move |text| state.set_typed_query(text),
    );
    let trigger_attrs = Attrs::new()
        .attribute(AttrName::new("data-disabled"), move || {
            disabled.get().then(|| "true".to_owned())
        })
        .state(UiState::DISABLED, move || disabled.get())
        .a11y_from(
            A11yBinding::new(Role::Button)
                .label(move || label.get())
                .description(move || chosen.get())
                .disabled(move || disabled.get())
                .expanded(move || surface.is_open())
                .has_popup(HasPopup::Dialog),
        );
    view! {
        control(
            node_ref = trigger,
            class = "gds-search-choice-button",
            class = class,
            tabindex = Focus::Sequential,
            on:click = move |_| {
                if disabled.get_untracked() {
                    return;
                }
                if surface.is_open_untracked() {
                    surface.close();
                } else {
                    trigger.focus();
                    state.open_on_chosen();
                }
            },
            {..trigger_attrs},
            {..attrs}
        ) {
            text(class = "gds-search-choice-button__value") {{move || chosen.get()}}
            Icon(name = IconName::ChevronDown, size = 10.)
        }
        AnchoredSurface(
            state = surface,
            placement = placement,
            offset = 4.,
            role = Role::Dialog,
            trap = zgui::view::FocusTrapOptions::MODAL,
            dismiss_on_outside_press = true,
            class = "zui-combobox__list gds-search-choice-popup",
        ) {
            box(class = "gds-search-choice-popup__search") {
                InputField(
                    node_ref = search,
                    value = query,
                    compact = true,
                    leading_icon = IconName::Search,
                    label = search_label,
                    placeholder = search_label,
                    on:key_down = move |ev| state.handle_key_down(ev),
                )
            }
            column(a11y:role = Role::ListBox, class = "gds-search-choice-button__options") {
                SearchChoicePopup(state = state, empty_text = empty_text)
            }
        }
    }
}
