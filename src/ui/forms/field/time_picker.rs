use chrono::NaiveTime;
use zgui::geom::{DevicePx, Point};
use zgui::prelude::*;
use zgui::reactive::{
    LocalStorage, Memo, RenderEffect, RwSignal, UnsyncCallback, on_cleanup_local,
};
use zgui::view::{
    AttrName, ClassName, CustomPropertyName, ScrollBehavior, ScrollTarget, ShowProps,
};
use zgui::vocab::{HasPopup, Key, NamedKey, PointerButton, Role, UiState};
use zgui::{component, view};
use zgui_ui::{
    AnchoredSurfaceProps, InputGroupAddonAlign, InputGroupAddonProps, InputGroupProps, InputProps,
    OverlayState, Virtualize,
};
use zgui_ui_primitives::{Align, Binding, Controllable, Placement, Side};

use super::datetime_model::{
    TimeSlotOption, build_time_slots, format_time_display, is_zh, nearest_time_slot_index,
    parse_flexible_time,
};
use super::install_field_stylesheets;
use crate::app::Gds;
use crate::ui::icon::{IconName, IconProps};
use crate::ui::support::{i18n_text_or, node_scale};

const DEFAULT_ROW_HEIGHT: f32 = 32.0;
const MIN_ROW_HEIGHT: f32 = 28.0;
const POPUP_MAX_LIST_HEIGHT: f32 = 312.0;
const POPUP_OVERSCAN: usize = 3;

fn prevent_trigger_blur(ev: &mut EventCx<'_, events::PointerDown>) {
    if ev.button == Some(PointerButton::Primary) {
        ev.prevent_default();
        ev.activate_now();
    }
}

fn time_row_height() -> f32 {
    Gds::try_current().map_or(DEFAULT_ROW_HEIGHT, |gds| {
        gds.appearance()
            .typography()
            .scaled(DEFAULT_ROW_HEIGHT)
            .round()
            .max(MIN_ROW_HEIGHT)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimeScrollReq {
    None,
    Top,
    CenterIndex(usize),
    RevealIndex(usize),
}

fn time_scroll_offset(
    req: TimeScrollReq,
    row_height: f32,
    port_height: f32,
    current_y: f32,
) -> Option<f32> {
    match req {
        TimeScrollReq::None => None,
        TimeScrollReq::Top => (current_y > 0.5).then_some(0.0),
        TimeScrollReq::CenterIndex(index) => {
            let row_top = index as f32 * row_height;
            let centered = (row_top - (port_height - row_height) * 0.5).max(0.0);
            ((centered - current_y).abs() > 0.5).then_some(centered)
        }
        TimeScrollReq::RevealIndex(index) => {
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
    surface: OverlayState,
    chosen: Controllable<NaiveTime>,
    use_24h: Signal<bool, LocalStorage>,
    editing: RwSignal<bool, LocalStorage>,
    draft: RwSignal<String, LocalStorage>,
    slots: Memo<Vec<TimeSlotOption>>,
    filtered: Memo<Vec<usize>>,
    active_index: RwSignal<Option<usize>, LocalStorage>,
    resolved_active: Memo<Option<usize>>,
    active_node: RwSignal<Option<NodeRef>, LocalStorage>,
    scroll_req: RwSignal<TimeScrollReq, LocalStorage>,
    row_size: Signal<f32, LocalStorage>,
    disabled: Signal<bool, LocalStorage>,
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
        let active_node: RwSignal<Option<NodeRef>, LocalStorage> = RwSignal::new_local(None);

        let surface = OverlayState::uncontrolled(
            false,
            Some(UnsyncCallback::new(move |open: bool| {
                if !open {
                    if editing.try_get_untracked() == Some(true) {
                        editing.try_set(false);
                    }
                    if draft.try_with_untracked(|s| !s.is_empty()) == Some(true) {
                        draft.try_set(String::new());
                    }
                    active_node.try_set(None);
                }
            })),
        );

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
        let active_index = RwSignal::new_local(Some(0));
        let resolved_active = Memo::new(move |_| {
            let len = filtered.with(Vec::len);
            if len == 0 {
                None
            } else {
                Some(active_index.get().unwrap_or(0).min(len - 1))
            }
        });
        let scroll_req = RwSignal::new_local(TimeScrollReq::None);
        let row_size = Signal::derive_local(time_row_height);

        let disable_watch = RenderEffect::new(move |_| {
            if disabled.get() && surface.is_open_untracked() {
                surface.close();
            }
        });
        on_cleanup_local(move || drop(disable_watch));

        Self {
            surface,
            chosen,
            use_24h,
            editing,
            draft,
            slots,
            filtered,
            active_index,
            resolved_active,
            active_node,
            scroll_req,
            row_size,
            disabled,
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
        if self.editing.try_get_untracked() == Some(true) {
            self.editing.try_set(false);
        }
        if self.draft.try_with_untracked(|s| !s.is_empty()) == Some(true) {
            self.draft.try_set(String::new());
        }
    }

    fn open_on_chosen(self) {
        if self.disabled.get_untracked() {
            return;
        }
        self.clear_draft();
        let current = self.chosen.get_untracked();
        let target = self.slots.with_untracked(|list| {
            (!list.is_empty()).then(|| nearest_time_slot_index(list, current))
        });
        self.active_index.set(target);
        self.scroll_req
            .set(target.map_or(TimeScrollReq::Top, TimeScrollReq::CenterIndex));
        self.surface.open();
    }

    fn set_typed(self, text: String) {
        if self.disabled.get_untracked() {
            return;
        }
        self.draft.set(text);
        if !self.editing.get_untracked() {
            self.editing.set(true);
        }
        let has_any = self.filtered.with_untracked(|list| !list.is_empty());
        self.active_index.set(has_any.then_some(0));
        self.scroll_req.set(TimeScrollReq::Top);
        if !self.surface.is_open_untracked() {
            self.surface.open();
        }
    }

    fn commit_time(self, time: NaiveTime) {
        if self.disabled.get_untracked() {
            return;
        }
        self.chosen.set(time);
        self.clear_draft();
        self.surface.close();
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
        self.scroll_req.set(TimeScrollReq::RevealIndex(next));
    }

    fn handle_key_down(self, ev: &mut EventCx<'_, events::KeyDown>) {
        if self.disabled.get_untracked() {
            return;
        }
        let open = self.surface.is_open_untracked();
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
            NamedKey::Enter => {
                if editing && self.commit_draft_if_valid() {
                    ev.prevent_default();
                    ev.stop_propagation();
                } else if open
                    && let Some(idx) = self.resolved_active.get_untracked()
                    && self.pick_index(idx)
                {
                    ev.prevent_default();
                    ev.stop_propagation();
                } else if editing {
                    ev.prevent_default();
                    ev.stop_propagation();
                    self.clear_draft();
                    self.surface.close();
                }
            }
            NamedKey::Escape if open || editing => {
                ev.prevent_default();
                ev.stop_propagation();
                self.clear_draft();
                self.surface.close();
            }
            NamedKey::Tab if open => {
                if editing {
                    let _ = self.commit_draft_if_valid();
                }
                self.clear_draft();
                self.surface.close();
            }
            _ => {}
        }
    }
}

#[component]
fn TimePickerRow(
    state: TimePickerState,
    index: usize,
    total: Signal<usize, LocalStorage>,
) -> impl IntoView {
    let row_ref = NodeRef::new();
    let entry = Memo::new(move |_| {
        let slot_idx = state.filtered.with(|indices| indices.get(index).copied())?;
        state.slots.with(|list| list.get(slot_idx).cloned())
    });
    let is_chosen = Memo::new(move |_| {
        let current = state.chosen.get();
        entry.with(|item| item.as_ref().is_some_and(|slot| slot.time == current))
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
        .class_toggle(ClassName::new("gds-time-picker-item"), true)
        .attribute(AttrName::new("data-index"), Some(index.to_string()))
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
        .state(UiState::CHECKED, move || is_chosen.get())
        .a11y_from(
            A11yBinding::new(Role::ListBoxOption)
                .label(move || {
                    entry.with(|item| match item.as_ref() {
                        Some(slot) => match &slot.duration_hint {
                            Some(hint) => format!("{} ({hint})", slot.label),
                            None => slot.label.clone(),
                        },
                        None => String::new(),
                    })
                })
                .selected(move || is_chosen.get())
                .step(move |a11y| {
                    let len = total.try_get().unwrap_or_default().max(index + 1);
                    a11y.set_position(index + 1, len)
                }),
        );

    view! {
        box(
            node_ref = row_ref,
            on:pointer_down = prevent_trigger_blur,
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

#[component]
fn TimePickerPopup(state: TimePickerState) -> impl IntoView {
    let viewport = NodeRef::new();
    let scroll_pos = viewport.observe_scroll();
    let count = Signal::derive_local(move || state.filtered.with(Vec::len));
    let seen = Virtualize::new(viewport, count, state.row_size, POPUP_OVERSCAN);
    let window = Signal::derive_local(move || seen.window());

    let scroll_effect = RenderEffect::new(move |_| {
        let req = state.scroll_req.get();
        if req == TimeScrollReq::None || viewport.get().is_none() {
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

        if let Some(target_y) = time_scroll_offset(req, row_h, effective_port, cur_y) {
            viewport.scroll_to(
                ScrollTarget::Offset(Point::new(DevicePx(0.0), DevicePx(target_y * scale))),
                ScrollBehavior::Instant,
            );
        }
        if measured_port > 0.0 || matches!(req, TimeScrollReq::Top) {
            state.scroll_req.set(TimeScrollReq::None);
        }
    });
    on_cleanup_local(move || drop(scroll_effect));

    let list_attrs = Attrs::new()
        .custom_property(CustomPropertyName::new("gds-time-row-height"), move || {
            state.row_size.try_get().map(|size| format!("{size}px"))
        });

    view! {
        scroll(
            node_ref = viewport,
            class = "gds-time-picker-list",
            {..list_attrs}
        ) {
            column(
                class = "gds-time-picker-list__items",
                style:padding-top = move || window.try_get().map(|w| format!("{}px", w.lead)),
                style:padding-bottom = move || window.try_get().map(|w| format!("{}px", w.trail)),
            ) {
                for index in move || window.try_get().map(|w| w.indices()).unwrap_or_default(),
                    key = |index: &usize| *index
                {
                    TimePickerRow(state = state, index = index, total = count)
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
    let surface = state.surface.provide();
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
            A11yBinding::new(Role::ComboBox)
                .has_popup(HasPopup::Listbox)
                .expanded(move || surface.is_open())
                .controls(surface.content())
                .label(move || label_signal.get())
                .value(move || zgui::vocab::SharedString::from(state.display_text()))
                .active_descendant(move || {
                    state
                        .active_node
                        .get()
                        .and_then(|node_ref| node_ref.get())
                        .map_or(zgui::vocab::NodeId(0), |id| {
                            zgui::vocab::NodeId(id.as_u64())
                        })
                }),
        );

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
                    if state.disabled.get_untracked() {
                        return;
                    }
                    if surface.is_open_untracked() {
                        state.surface.close();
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
            TimePickerPopup(state = state)
        }
    };

    (input_group.into_view(), popup.into_view())
}
