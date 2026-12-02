use std::collections::HashMap;

use zgui::geom::{DevicePx, Point};
use zgui::prelude::*;
use zgui::reactive::{
    LocalStorage, Memo, RenderEffect, RwSignal, UnsyncCallback, on_cleanup_local,
};
use zgui::view::{
    AttrName, ClassName, CustomPropertyName, ScrollBehavior, ScrollTarget, ShowProps,
};
use zgui::vocab::{HasPopup, Key, Live, NamedKey, PointerButton, Role, UiState};
use zgui::{component, view};
use zgui_ui::{
    AnchoredSurfaceProps, InputGroupAddonAlign, InputGroupAddonProps, InputGroupProps, InputProps,
    OverlayState, Virtualize,
};
use zgui_ui_primitives::{Align, Binding, Controllable, Placement, Side};

use super::input::InputFieldProps;
use super::{install_field_stylesheets, quote_css_string};
use crate::app::Gds;
use crate::ui::icon::{IconName, IconProps};
use crate::ui::support::{i18n_text_or, node_scale};

const DEFAULT_CHOICE_ROW_HEIGHT: f32 = 32.0;
const MIN_CHOICE_ROW_HEIGHT: f32 = 28.0;
const POPUP_MAX_LIST_HEIGHT: f32 = 376.0;
const POPUP_OVERSCAN: usize = 3;
const PAGE_JUMP_ROWS: usize = 10;

fn choice_row_height() -> f32 {
    Gds::try_current().map_or(DEFAULT_CHOICE_ROW_HEIGHT, |gds| {
        gds.appearance()
            .typography()
            .scaled(DEFAULT_CHOICE_ROW_HEIGHT)
            .round()
            .max(MIN_CHOICE_ROW_HEIGHT)
    })
}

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

    #[must_use]
    pub fn matches_query(&self, query: &str) -> bool {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return true;
        }
        let label_lower = self.label.to_lowercase();
        let value_lower = self.value.to_lowercase();
        let keyword_lowers: Vec<String> = self
            .keywords
            .iter()
            .map(|term| term.to_lowercase())
            .collect();
        trimmed.split_whitespace().all(|token| {
            let needle = token.to_lowercase();
            label_lower.contains(&needle)
                || value_lower.contains(&needle)
                || keyword_lowers.iter().any(|term| term.contains(&needle))
        })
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ScrollRequest {
    None,
    Top,
    CenterIndex(usize),
    RevealIndex(usize),
}

#[derive(Clone, Copy)]
struct SearchChoiceState {
    surface: OverlayState,
    chosen: Controllable<String>,
    remembered: RwSignal<Option<(String, String)>, LocalStorage>,
    catalogue: Memo<SearchCatalogue>,
    filter: RwSignal<String, LocalStorage>,
    query_active: RwSignal<bool, LocalStorage>,
    filtered: Memo<Vec<usize>>,
    active_index: RwSignal<Option<usize>, LocalStorage>,
    resolved_active: Memo<Option<usize>>,
    active_node: RwSignal<Option<NodeRef>, LocalStorage>,
    scroll_req: RwSignal<ScrollRequest, LocalStorage>,
    row_size: Signal<f32, LocalStorage>,
    disabled: Signal<bool, LocalStorage>,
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
        let active_node: RwSignal<Option<NodeRef>, LocalStorage> = RwSignal::new_local(None);

        let surface = OverlayState::uncontrolled(
            false,
            Some(UnsyncCallback::new(move |open: bool| {
                if !open {
                    if filter.try_with_untracked(|text| !text.is_empty()) == Some(true) {
                        filter.try_set(String::new());
                    }
                    if query_active.try_get_untracked() == Some(true) {
                        query_active.try_set(false);
                    }
                    active_node.try_set(None);
                }
            })),
        );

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
        let active_index = RwSignal::new_local(Some(0));
        let resolved_active = Memo::new(move |_| {
            let len = filtered.with(Vec::len);
            if len == 0 {
                None
            } else {
                Some(active_index.get().unwrap_or(0).min(len - 1))
            }
        });
        let scroll_req = RwSignal::new_local(ScrollRequest::None);
        let row_size = Signal::derive_local(choice_row_height);

        let disable_watch = RenderEffect::new(move |_| {
            if disabled.get() && surface.is_open_untracked() {
                surface.close();
            }
        });
        on_cleanup_local(move || drop(disable_watch));

        Self {
            surface,
            chosen,
            remembered,
            catalogue,
            filter,
            query_active,
            filtered,
            active_index,
            resolved_active,
            active_node,
            scroll_req,
            row_size,
            disabled,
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
        if self.surface.is_open() && self.query_active.get() {
            self.filter.get()
        } else {
            self.chosen_label()
        }
    }

    fn reset_query(self) {
        if self.filter.try_with_untracked(|text| !text.is_empty()) == Some(true) {
            self.filter.try_set(String::new());
        }
        if self.query_active.try_get_untracked() == Some(true) {
            self.query_active.try_set(false);
        }
    }

    fn set_typed_query(self, text: String) {
        if self.disabled.get_untracked() {
            return;
        }
        self.filter.set(text);
        if !self.query_active.get_untracked() {
            self.query_active.set(true);
        }
        let has_any = self.filtered.with_untracked(|items| !items.is_empty());
        self.active_index.set(has_any.then_some(0));
        self.scroll_req.set(ScrollRequest::Top);
        self.surface.open();
    }

    fn open_on_chosen(self) {
        if self.disabled.get_untracked() {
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
        self.active_index.set(target);
        self.scroll_req
            .set(target.map_or(ScrollRequest::Top, ScrollRequest::CenterIndex));
        self.surface.open();
    }

    fn step_wrap(self, delta: isize) {
        let len = self.filtered.with_untracked(Vec::len);
        if len == 0 {
            return;
        }
        let next = match self.resolved_active.get_untracked() {
            Some(at) => (at as isize + delta).rem_euclid(len as isize) as usize,
            None if delta >= 0 => 0,
            None => len - 1,
        };
        self.active_index.set(Some(next));
        self.scroll_req.set(ScrollRequest::RevealIndex(next));
    }

    fn step_page(self, down: bool) {
        let len = self.filtered.with_untracked(Vec::len);
        if len == 0 {
            return;
        }
        let current = self.resolved_active.get_untracked().unwrap_or(0);
        let next = if down {
            current.saturating_add(PAGE_JUMP_ROWS).min(len - 1)
        } else {
            current.saturating_sub(PAGE_JUMP_ROWS)
        };
        self.active_index.set(Some(next));
        self.scroll_req.set(ScrollRequest::RevealIndex(next));
    }

    fn jump_end(self, last: bool) {
        let len = self.filtered.with_untracked(Vec::len);
        if len == 0 {
            return;
        }
        let next = if last { len - 1 } else { 0 };
        self.active_index.set(Some(next));
        self.scroll_req.set(ScrollRequest::RevealIndex(next));
    }

    fn pick_index(self, index: usize) -> bool {
        if self.disabled.get_untracked() {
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
        self.surface.close();
        self.reset_query();
        true
    }

    fn handle_key_down(self, ev: &mut EventCx<'_, events::KeyDown>) {
        if self.disabled.get_untracked() {
            return;
        }
        let open = self.surface.is_open_untracked();
        let Key::Named(named) = &ev.key else {
            return;
        };
        if matches!(named, NamedKey::Tab) {
            if open {
                self.surface.close();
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
                    self.step_wrap(1);
                } else {
                    self.open_on_chosen();
                }
            }
            NamedKey::ArrowUp => {
                ev.prevent_default();
                ev.stop_propagation();
                if open {
                    self.step_wrap(-1);
                } else {
                    self.open_on_chosen();
                }
            }
            NamedKey::PageDown if open => {
                ev.prevent_default();
                ev.stop_propagation();
                self.step_page(true);
            }
            NamedKey::PageUp if open => {
                ev.prevent_default();
                ev.stop_propagation();
                self.step_page(false);
            }
            NamedKey::Home if open => {
                ev.prevent_default();
                ev.stop_propagation();
                self.jump_end(false);
            }
            NamedKey::End if open => {
                ev.prevent_default();
                ev.stop_propagation();
                self.jump_end(true);
            }
            NamedKey::Enter if open => {
                if let Some(index) = self.resolved_active.get_untracked()
                    && self.pick_index(index)
                {
                    ev.prevent_default();
                    ev.stop_propagation();
                }
            }
            NamedKey::Escape if open => {
                ev.prevent_default();
                ev.stop_propagation();
                self.surface.close();
                self.reset_query();
            }
            _ => {}
        }
    }
}

#[component]
fn SearchChoiceRow(
    state: SearchChoiceState,
    index: usize,
    total: Signal<usize, LocalStorage>,
) -> impl IntoView {
    let row_ref = NodeRef::new();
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
    let is_active = Memo::new(move |_| state.resolved_active.get() == Some(index));

    let active_effect = RenderEffect::new(move |_| {
        if is_active.get() {
            if state.active_node.get_untracked() != Some(row_ref) {
                state.active_node.set(Some(row_ref));
            }
        } else if state.active_node.get_untracked() == Some(row_ref) {
            state.active_node.set(None);
        }
    });
    on_cleanup_local(move || {
        drop(active_effect);
        if state.active_node.try_get_untracked().flatten() == Some(row_ref) {
            state.active_node.try_set(None);
        }
    });

    let own = Attrs::new()
        .class_toggle(ClassName::new("zui-select__item"), true)
        .class_toggle(ClassName::new("gds-search-choice-item"), true)
        .attribute(AttrName::new("data-index"), Some(index.to_string()))
        .attribute(AttrName::new("data-value"), move || {
            entry.with(|item| item.as_ref().map(|(val, _)| val.clone()))
        })
        .attribute(AttrName::new("data-state"), move || {
            Some(
                if is_chosen.get() {
                    "checked"
                } else {
                    "unchecked"
                }
                .to_owned(),
            )
        })
        .attribute(AttrName::new("data-active"), move || {
            is_active.get().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-disabled"), move || {
            state.disabled.get().then(|| "true".to_owned())
        })
        .state(UiState::CHECKED, move || is_chosen.get())
        .state(UiState::DISABLED, move || state.disabled.get())
        .a11y_from(
            A11yBinding::new(Role::ListBoxOption)
                .label(move || {
                    entry.with(|item| {
                        item.as_ref()
                            .map_or_else(String::new, |(_, label)| label.clone())
                    })
                })
                .selected(move || is_chosen.get())
                .disabled(move || state.disabled.get())
                .step(move |a11y| {
                    let len = total.try_get().unwrap_or_default().max(index + 1);
                    a11y.set_position(index + 1, len)
                }),
        );

    view! {
        box(
            node_ref = row_ref,
            on:pointer_down = |ev: &mut EventCx<'_, events::PointerDown>| {
                if ev.button == Some(PointerButton::Primary) {
                    ev.prevent_default();
                    ev.activate_now();
                }
            },
            on:click = move |_| {
                state.pick_index(index);
            },
            on:pointer_enter = move |_| {
                if !state.disabled.get_untracked()
                    && state.active_index.get_untracked() != Some(index)
                {
                    state.active_index.set(Some(index));
                }
            },
            {..own}
        ) {
            box(class = "zui-select__indicator") {
                Show(when = move || is_chosen.get(), fallback = || ()) {
                    Icon(name = IconName::Check, size = 14.0)
                }
            }
            text(class = "gds-search-choice-item__label") {
                {move || {
                    entry.with(|item| {
                        item.as_ref()
                            .map_or_else(String::new, |(_, label)| label.clone())
                    })
                }}
            }
        }
    }
}

pub(super) fn target_scroll_offset(
    req: ScrollRequest,
    row_height: f32,
    port_height: f32,
    current_y: f32,
) -> Option<f32> {
    match req {
        ScrollRequest::None => None,
        ScrollRequest::Top => (current_y > 0.5).then_some(0.0),
        ScrollRequest::CenterIndex(index) => {
            let row_top = index as f32 * row_height;
            let centered = (row_top - (port_height - row_height) * 0.5).max(0.0);
            ((centered - current_y).abs() > 0.5).then_some(centered)
        }
        ScrollRequest::RevealIndex(index) => {
            let row_top = index as f32 * row_height;
            let row_bottom = row_top + row_height;
            if row_top < current_y {
                Some(row_top)
            } else if row_bottom > current_y + port_height {
                Some((row_bottom - port_height).max(0.0))
            } else {
                None
            }
        }
    }
}

#[component]
fn SearchChoicePopup(
    state: SearchChoiceState,
    empty_text: Signal<String, LocalStorage>,
) -> impl IntoView {
    let viewport = NodeRef::new();
    let scroll_pos = viewport.observe_scroll();
    let count = Signal::derive_local(move || state.filtered.with(Vec::len));
    let is_empty = Memo::new(move |_| count.get() == 0);
    let seen = Virtualize::new(viewport, count, state.row_size, POPUP_OVERSCAN);
    let window = Signal::derive_local(move || seen.window());

    let scroll_effect = RenderEffect::new(move |_| {
        let req = state.scroll_req.get();
        if req == ScrollRequest::None || viewport.get().is_none() {
            return;
        }
        let pos = scroll_pos.get();
        let scale = node_scale(&viewport);
        let row_h = state.row_size.get_untracked().max(1.0);
        let measured_port = pos.scrollport.height.0 / scale;
        let cur_y = pos.offset.y.0 / scale;
        let effective_port = if measured_port > 0.0 {
            measured_port
        } else {
            POPUP_MAX_LIST_HEIGHT
        };

        if let Some(target_y) = target_scroll_offset(req, row_h, effective_port, cur_y) {
            viewport.scroll_to(
                ScrollTarget::Offset(Point::new(DevicePx(0.0), DevicePx(target_y * scale))),
                ScrollBehavior::Instant,
            );
        }
        if measured_port > 0.0 || matches!(req, ScrollRequest::Top) {
            state.scroll_req.set(ScrollRequest::None);
        }
    });
    on_cleanup_local(move || drop(scroll_effect));

    let list_attrs = Attrs::new().custom_property(
        CustomPropertyName::new("gds-choice-row-height"),
        move || state.row_size.try_get().map(|size| format!("{size}px")),
    );

    view! {
        Show(when = move || !is_empty.get(), fallback = || ()) {
            scroll(
                node_ref = viewport,
                class = "gds-search-choice-list",
                {..list_attrs.clone()}
            ) {
                column(
                    class = "gds-search-choice-list__items",
                    style:padding-top = move || window.try_get().map(|w| format!("{}px", w.lead)),
                    style:padding-bottom = move || window.try_get().map(|w| format!("{}px", w.trail)),
                ) {
                    for index in move || window.try_get().map(|w| w.indices()).unwrap_or_default(),
                        key = |index: &usize| *index
                    {
                        SearchChoiceRow(state = state, index = index, total = count)
                    }
                }
            }
        }
        Show(when = move || is_empty.get(), fallback = || ()) {
            box(
                class = "zui-combobox__empty",
                a11y:live = Live::Polite,
            ) {
                {move || empty_text.get()}
            }
        }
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
    let surface = state.surface.provide();
    crate::app::ui::register_transient_overlay(surface);
    let trigger = surface.trigger();

    let typed = Binding::controlled(
        Signal::derive_local(move || state.display_text()),
        move |text: String| state.set_typed_query(text),
    );

    let mut semantics = A11yBinding::new(Role::ComboBox)
        .has_popup(HasPopup::Listbox)
        .expanded(move || surface.is_open())
        .controls(surface.content())
        .value(move || zgui::vocab::SharedString::from(state.display_text()))
        .active_descendant(move || {
            state
                .active_node
                .get()
                .and_then(|node_ref| node_ref.get())
                .map_or(zgui::vocab::NodeId(0), |id| {
                    zgui::vocab::NodeId(id.as_u64())
                })
        });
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
            && !state.disabled.get_untracked()
            && !surface.is_open_untracked()
        {
            state.open_on_chosen();
        }
    };
    let on_click = move |_: &mut EventCx<'_, events::Click>| {
        if !state.disabled.get_untracked() && !surface.is_open_untracked() {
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
    let surface = state.surface.provide();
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
