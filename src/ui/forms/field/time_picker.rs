use chrono::NaiveTime;
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Memo, RwSignal, Signal, UnsyncCallback};
use zgui::view::{AttrName, ClassName, ShowProps};
use zgui::vocab::{Key, NamedKey, PointerButton, Role};
use zgui::{component, view};
use zgui_ui::{
    AnchoredSurfaceProps, InputGroupAddonAlign, InputGroupAddonProps, InputGroupProps, InputProps,
};
use zgui_ui_primitives::{Align, Binding, Controllable, Placement, Side};

use super::datetime_model::{
    TimeSlotOption, build_time_slots, format_time_display, is_zh, nearest_time_slot_index,
    parse_flexible_time,
};
use super::virtual_dropdown::{
    VirtualDropdownListProps, VirtualDropdownRowProps, VirtualDropdownState,
};
use super::{clear_draft_signals, install_field_stylesheets, prevent_trigger_blur};
use crate::ui::icon::{IconName, IconProps};
use crate::ui::support::i18n_text_or;

const POPUP_MAX_LIST_HEIGHT: f32 = 312.0;

fn compact_key(text: &str) -> String {
    text.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

fn slot_matches_query(slot: &TimeSlotOption, query: &str) -> bool {
    let trimmed = query.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return true;
    }
    let label_lower = slot.label.to_ascii_lowercase();
    if label_lower.contains(&trimmed) {
        return true;
    }
    let compact_q = compact_key(&trimmed);
    !compact_q.is_empty() && compact_key(&label_lower).contains(&compact_q)
}

#[derive(Clone, Copy)]
struct TimePickerState {
    dropdown: VirtualDropdownState,
    chosen: Controllable<NaiveTime>,
    use_24h: Signal<bool, LocalStorage>,
    editing: RwSignal<bool, LocalStorage>,
    draft: RwSignal<String, LocalStorage>,
    slots: Memo<Vec<TimeSlotOption>>,
    filtered: Memo<Vec<usize>>,
}

impl TimePickerState {
    fn new(
        value: Binding<NaiveTime>,
        on_change: Option<UnsyncCallback<NaiveTime>>,
        use_24h: Signal<bool, LocalStorage>,
        step_minutes: u16,
        reference_start: Option<Signal<Option<NaiveTime>, LocalStorage>>,
        disabled: Signal<bool, LocalStorage>,
    ) -> Self {
        let editing = RwSignal::new_local(false);
        let draft = RwSignal::new_local(String::new());
        let default_time = NaiveTime::from_hms_opt(9, 0, 0).unwrap_or(NaiveTime::MIN);
        let chosen = Controllable::new(value, default_time, on_change);
        let slots = Memo::new(move |_| {
            let ref_start = reference_start.and_then(|sig| sig.get());
            build_time_slots(step_minutes, use_24h.get(), ref_start, is_zh())
        });
        let filtered = Memo::new(move |_| {
            if !editing.get() {
                slots.with(|list| (0..list.len()).collect())
            } else {
                let query = draft.get();
                slots.with(|list| {
                    list.iter()
                        .enumerate()
                        .filter(|(_, slot)| slot_matches_query(slot, &query))
                        .map(|(idx, _)| idx)
                        .collect()
                })
            }
        });
        let count = Signal::derive_local(move || filtered.with(Vec::len));
        let dropdown = VirtualDropdownState::new(count, disabled, move || {
            clear_draft_signals(editing, draft);
        });

        Self {
            dropdown,
            chosen,
            use_24h,
            editing,
            draft,
            slots,
            filtered,
        }
    }

    fn display_text(self) -> String {
        if self.editing.get() {
            self.draft.get()
        } else {
            format_time_display(self.chosen.get(), self.use_24h.get())
        }
    }

    fn clear_draft(self) {
        clear_draft_signals(self.editing, self.draft);
    }

    fn open_on_chosen(self) {
        if self.dropdown.disabled.get_untracked() {
            return;
        }
        self.clear_draft();
        let current = self.chosen.get_untracked();
        let target = self.slots.with_untracked(|list| {
            (!list.is_empty()).then(|| nearest_time_slot_index(list, current))
        });
        self.dropdown.open_at(target);
    }

    fn set_typed(self, text: String) {
        if self.dropdown.disabled.get_untracked() {
            return;
        }
        self.draft.set(text);
        if !self.editing.get_untracked() {
            self.editing.set(true);
        }
        self.dropdown.reset_to_top();
        if !self.dropdown.surface.is_open_untracked() {
            self.dropdown.surface.open();
        }
    }

    fn commit_time(self, time: NaiveTime) {
        if self.dropdown.disabled.get_untracked() {
            return;
        }
        self.chosen.set(time);
        self.clear_draft();
        self.dropdown.surface.close();
    }

    fn pick_index(self, index: usize) -> bool {
        let picked = self.filtered.with_untracked(|indices| {
            let &slot_idx = indices.get(index)?;
            self.slots
                .with_untracked(|list| list.get(slot_idx).map(|s| s.time))
        });
        let Some(time) = picked else {
            return false;
        };
        self.commit_time(time);
        true
    }

    fn commit_draft_if_valid(self) -> bool {
        let raw = self.draft.get_untracked();
        if let Some(parsed) = parse_flexible_time(&raw) {
            self.commit_time(parsed);
            true
        } else {
            false
        }
    }

    fn handle_key_down(self, ev: &mut EventCx<'_, events::KeyDown>) {
        if self.dropdown.disabled.get_untracked() {
            return;
        }
        let open = self.dropdown.surface.is_open_untracked();
        let editing = self.editing.get_untracked();
        let Key::Named(named) = &ev.key else {
            return;
        };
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
            NamedKey::Enter => {
                if editing && self.commit_draft_if_valid() {
                    ev.prevent_default();
                    ev.stop_propagation();
                } else if open
                    && let Some(idx) = self.dropdown.resolved_active.get_untracked()
                    && self.pick_index(idx)
                {
                    ev.prevent_default();
                    ev.stop_propagation();
                } else if editing {
                    ev.prevent_default();
                    ev.stop_propagation();
                    self.clear_draft();
                    self.dropdown.surface.close();
                }
            }
            NamedKey::Escape if open || editing => {
                ev.prevent_default();
                ev.stop_propagation();
                self.clear_draft();
                self.dropdown.surface.close();
            }
            NamedKey::Tab if open => {
                if editing {
                    let _ = self.commit_draft_if_valid();
                }
                self.clear_draft();
                self.dropdown.surface.close();
            }
            _ => {}
        }
    }
}

#[component]
fn TimePickerRow(state: TimePickerState, index: usize) -> impl IntoView {
    let entry = Memo::new(move |_| {
        let slot_idx = state.filtered.with(|indices| indices.get(index).copied())?;
        state.slots.with(|list| list.get(slot_idx).cloned())
    });
    let is_chosen = Memo::new(move |_| {
        let current = state.chosen.get();
        entry.with(|item| item.as_ref().is_some_and(|slot| slot.time == current))
    });
    let a11y_label = Signal::derive_local(move || {
        entry.with(|item| match item.as_ref() {
            Some(slot) => match &slot.duration_hint {
                Some(hint) => format!("{} ({hint})", slot.label),
                None => slot.label.clone(),
            },
            None => String::new(),
        })
    });

    view! {
        VirtualDropdownRow(
            dropdown = state.dropdown,
            index = index,
            item_class = "gds-time-picker-item",
            chosen = is_chosen,
            a11y_label = a11y_label,
            on_pick = UnsyncCallback::new(move |idx| {
                state.pick_index(idx);
            }),
        ) {
            text(class = "gds-time-picker-item__label") {
                {move || entry.with(|item| item.as_ref().map_or_else(String::new, |s| s.label.clone()))}
            }
            Show(
                when = move || entry.with(|item| item.as_ref().is_some_and(|s| s.duration_hint.is_some())),
                fallback = || (),
            ) {
                text(class = "gds-time-picker-item__dur") {
                    {move || {
                        entry.with(|item| {
                            item.as_ref()
                                .and_then(|s| s.duration_hint.clone())
                                .unwrap_or_default()
                        })
                    }}
                }
            }
        }
    }
}

/// Editable time combobox with flexible minute-level typing, a virtualized scrollable slot
/// listbox, and optional Google Calendar / Notion-style relative duration hints.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn TimePickerField(
    #[prop(into)] value: Binding<NaiveTime>,
    #[prop(optional)] on_change: Option<UnsyncCallback<NaiveTime>>,
    #[prop(into, default = Signal::stored_local(true))] use_24h: Signal<bool, LocalStorage>,
    #[prop(default = 15)] step_minutes: u16,
    #[prop(into, optional)] reference_start: Option<Signal<Option<NaiveTime>, LocalStorage>>,
    #[prop(default = false)] compact: bool,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_field_stylesheets();
    let state = TimePickerState::new(
        value,
        on_change,
        use_24h,
        step_minutes,
        reference_start,
        disabled,
    );
    let surface = state.dropdown.surface.provide();
    crate::app::ui::register_transient_overlay(surface);
    let trigger = surface.trigger();

    let typed = Binding::controlled(
        Signal::derive_local(move || state.display_text()),
        move |text: String| state.set_typed(text),
    );
    let label_signal =
        label.unwrap_or_else(|| Signal::derive_local(|| i18n_text_or("form-time-label", "Time")));

    let own_group = Attrs::new()
        .attribute(
            AttrName::new("data-compact"),
            compact.then(|| "true".to_owned()),
        )
        .attribute(AttrName::new("data-disabled"), move || {
            disabled.get().then(|| "true".to_owned())
        });
    let own_input = Attrs::new()
        .class_toggle(ClassName::new("zui-input-group__field"), true)
        .class_toggle(ClassName::new("zui-combobox__input"), true)
        .class_toggle(ClassName::new("gds-time-picker-field__input"), true)
        .attribute(AttrName::new("data-state"), move || {
            Some(surface.state_name().to_owned())
        })
        .a11y_from(
            state
                .dropdown
                .combobox_a11y(move || state.display_text())
                .label(move || label_signal.get()),
        );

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
    let on_focus_out = move |_: &mut EventCx<'_, events::FocusOut>| {
        if state.editing.get_untracked() && !state.commit_draft_if_valid() {
            state.clear_draft();
        }
    };

    let input_group = view! {
        InputGroup(
            disabled = disabled,
            class = "gds-time-picker-field",
            {..own_group},
        ) {
            InputGroupAddon(
                align = InputGroupAddonAlign::InlineStart,
                class = "gds-time-picker-field__lead",
                a11y:hidden = true,
            ) {
                Icon(name = IconName::Clock, size = 14.0)
            }
            Input(
                node_ref = trigger,
                value = typed,
                disabled = disabled,
                on:pointer_down = on_pointer_down,
                on:click = on_click,
                on:key_down = on_key_down,
                on:focus_out = on_focus_out,
                {..own_input},
                {..attrs},
                class = class,
            ) {}
            InputGroupAddon(
                align = InputGroupAddonAlign::InlineEnd,
                class = "gds-time-picker-field__trail",
                a11y:hidden = true,
                on:pointer_down = prevent_trigger_blur,
                on:click = move |_| {
                    if state.dropdown.disabled.get_untracked() {
                        return;
                    }
                    if surface.is_open_untracked() {
                        state.dropdown.surface.close();
                    } else {
                        state.open_on_chosen();
                    }
                },
            ) {
                Icon(name = IconName::ChevronDown, size = 14.0)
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
            class = "zui-combobox__list gds-time-picker-popup",
        ) {
            VirtualDropdownList(
                dropdown = state.dropdown,
                list_class = "gds-time-picker-list",
                items_class = "gds-time-picker-list__items",
                row_height_var = "gds-time-row-height",
                max_list_height = POPUP_MAX_LIST_HEIGHT,
                render_row = UnsyncCallback::new(move |index: usize| {
                    AnyView::new(view! { TimePickerRow(state = state, index = index) })
                }),
            )
        }
    };

    (input_group.into_view(), popup.into_view())
}
