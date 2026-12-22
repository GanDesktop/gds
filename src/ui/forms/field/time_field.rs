//! Segmented keyboard time editor (`09:30`, `09:30:15`, `09:30 PM`), modeled after GPUI Kit `TimeField`.

use chrono::{NaiveTime, Timelike as _};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RwSignal, Signal, UnsyncCallback};
use zgui::view::AttrName;
use zgui::vocab::{Key, NamedKey, PointerButton, Role};
use zgui::{component, view};
use zgui_ui_primitives::{Binding, Controllable};

use super::install_field_stylesheets;
use crate::ui::support::i18n_text_or;

/// Smallest unit edited by [`TimeField`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TimePrecision {
    #[default]
    Minute,
    Second,
}

impl TimePrecision {
    #[must_use]
    pub fn truncate(self, time: NaiveTime) -> NaiveTime {
        let sec = match self {
            Self::Minute => 0,
            Self::Second => time.second(),
        };
        NaiveTime::from_hms_opt(time.hour(), time.minute(), sec).unwrap_or(time)
    }
}

/// 24-hour (`00..=23`) vs 12-hour (`12..=11 AM/PM`) display and editing cycle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HourCycle {
    #[default]
    H23,
    H12,
}

/// One editable component of a [`TimeField`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimeSegment {
    Hour,
    Minute,
    Second,
    Period,
}

/// Pure, window-independent editing engine for [`TimeField`] (modeled after `gpui_base::TimeField`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentEditor {
    pub time: NaiveTime,
    pub precision: TimePrecision,
    pub hour_cycle: HourCycle,
    pub active: TimeSegment,
    pending_digit: Option<u32>,
}

impl SegmentEditor {
    #[must_use]
    pub fn new(time: NaiveTime, precision: TimePrecision, hour_cycle: HourCycle) -> Self {
        Self {
            time: precision.truncate(time),
            precision,
            hour_cycle,
            active: TimeSegment::Hour,
            pending_digit: None,
        }
    }

    #[must_use]
    pub fn segments(&self) -> &'static [TimeSegment] {
        use TimeSegment::{Hour, Minute, Period, Second};
        match (self.precision, self.hour_cycle) {
            (TimePrecision::Minute, HourCycle::H23) => &[Hour, Minute],
            (TimePrecision::Second, HourCycle::H23) => &[Hour, Minute, Second],
            (TimePrecision::Minute, HourCycle::H12) => &[Hour, Minute, Period],
            (TimePrecision::Second, HourCycle::H12) => &[Hour, Minute, Second, Period],
        }
    }

    #[must_use]
    pub fn bounds(&self, segment: TimeSegment) -> (u32, u32) {
        match (segment, self.hour_cycle) {
            (TimeSegment::Hour, HourCycle::H23) => (0, 23),
            (TimeSegment::Hour, HourCycle::H12) => (1, 12),
            (TimeSegment::Minute | TimeSegment::Second, _) => (0, 59),
            (TimeSegment::Period, _) => (0, 1),
        }
    }

    #[must_use]
    pub fn value(&self, segment: TimeSegment) -> u32 {
        let hour = self.time.hour();
        match (segment, self.hour_cycle) {
            (TimeSegment::Hour, HourCycle::H23) => hour,
            (TimeSegment::Hour, HourCycle::H12) => (hour + 11) % 12 + 1,
            (TimeSegment::Minute, _) => self.time.minute(),
            (TimeSegment::Second, _) => self.time.second(),
            (TimeSegment::Period, _) => hour / 12,
        }
    }

    #[must_use]
    pub fn display(&self, segment: TimeSegment) -> String {
        match segment {
            TimeSegment::Period => {
                if self.value(TimeSegment::Period) == 1 {
                    "PM".to_owned()
                } else {
                    "AM".to_owned()
                }
            }
            _ => format!("{:02}", self.value(segment)),
        }
    }

    pub fn select(&mut self, segment: TimeSegment) {
        if self.segments().contains(&segment) {
            self.active = segment;
            self.pending_digit = None;
        }
    }

    pub fn move_segment(&mut self, delta: isize) -> bool {
        let segs = self.segments();
        let cur = segs.iter().position(|&s| s == self.active).unwrap_or(0);
        let next = cur as isize + delta;
        if next >= 0 && (next as usize) < segs.len() {
            self.active = segs[next as usize];
            self.pending_digit = None;
            true
        } else {
            false
        }
    }

    fn set_segment_value(&mut self, segment: TimeSegment, raw: u32) {
        let (lo, hi) = self.bounds(segment);
        let clamped = raw.clamp(lo, hi);
        let mut h = self.time.hour();
        let mut m = self.time.minute();
        let mut s = self.time.second();
        match (segment, self.hour_cycle) {
            (TimeSegment::Hour, HourCycle::H23) => h = clamped,
            (TimeSegment::Hour, HourCycle::H12) => {
                let is_pm = h >= 12;
                let h12 = clamped % 12;
                h = if is_pm { h12 + 12 } else { h12 };
            }
            (TimeSegment::Minute, _) => m = clamped,
            (TimeSegment::Second, _) => s = clamped,
            (TimeSegment::Period, _) => {
                let h12 = h % 12;
                h = if clamped == 1 { h12 + 12 } else { h12 };
            }
        }
        if let Some(updated) = NaiveTime::from_hms_opt(h, m, s) {
            self.time = self.precision.truncate(updated);
        }
    }

    /// Steps the active segment up or down with wrap-around within its bounds.
    pub fn step(&mut self, delta: i32) {
        self.pending_digit = None;
        let (lo, hi) = self.bounds(self.active);
        let span = (hi - lo + 1) as i32;
        let offset = (self.value(self.active) - lo) as i32;
        let next = lo + (offset + delta).rem_euclid(span) as u32;
        self.set_segment_value(self.active, next);
    }

    /// Handles numeric digit entry (`0..=9`) with smart two-digit auto-advance.
    pub fn push_digit(&mut self, digit: u32) {
        if self.active == TimeSegment::Period || digit > 9 {
            return;
        }
        let (lo, hi) = self.bounds(self.active);
        if let Some(first) = self.pending_digit.take() {
            let combined = first * 10 + digit;
            let chosen = if (lo..=hi).contains(&combined) {
                combined
            } else {
                digit.max(lo)
            };
            self.set_segment_value(self.active, chosen);
            let _ = self.move_segment(1);
            return;
        }
        self.set_segment_value(self.active, digit.max(lo));
        if digit * 10 > hi {
            let _ = self.move_segment(1);
        } else {
            self.pending_digit = Some(digit);
        }
    }

    pub fn set_period(&mut self, pm: bool) {
        if self.hour_cycle == HourCycle::H12 {
            self.pending_digit = None;
            self.set_segment_value(TimeSegment::Period, u32::from(pm));
        }
    }

    pub fn clear_active(&mut self) {
        self.pending_digit = None;
        let (lo, _) = self.bounds(self.active);
        self.set_segment_value(self.active, lo);
    }
}

/// Keyboard-driven segmented time editor (`09:30` / `09:30:15` / `09:30 PM`).
#[allow(clippy::too_many_arguments)]
#[component]
pub fn TimeField(
    #[prop(into, optional)] value: Binding<NaiveTime>,
    #[prop(default = NaiveTime::from_hms_opt(9, 0, 0).unwrap_or(NaiveTime::MIN))]
    default_value: NaiveTime,
    #[prop(optional)] on_change: Option<UnsyncCallback<NaiveTime>>,
    #[prop(default = TimePrecision::Minute)] precision: TimePrecision,
    #[prop(into, default = Signal::stored_local(HourCycle::H23))] hour_cycle: Signal<
        HourCycle,
        LocalStorage,
    >,
    #[prop(default = false)] compact: bool,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] invalid: Signal<bool, LocalStorage>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_field_stylesheets();
    let field_ref = node_ref.unwrap_or_default();
    let chosen = Controllable::new(value, precision.truncate(default_value), on_change);
    let active_seg = RwSignal::new_local(TimeSegment::Hour);
    let pending_digit = RwSignal::new_local(None::<u32>);
    let focused = RwSignal::new_local(false);

    let snapshot_editor = move || {
        let mut ed = SegmentEditor::new(
            chosen.get_untracked(),
            precision,
            hour_cycle.get_untracked(),
        );
        ed.select(active_seg.get_untracked());
        ed.pending_digit = pending_digit.get_untracked();
        ed
    };
    let apply_editor = move |ed: SegmentEditor| {
        active_seg.set(ed.active);
        pending_digit.set(ed.pending_digit);
        if ed.time != chosen.get_untracked() {
            chosen.set(ed.time);
        }
    };

    let accessible =
        label.unwrap_or_else(|| Signal::derive_local(|| i18n_text_or("time-field", "Time")));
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
        })
        .a11y_from(
            A11yBinding::new(Role::Group)
                .label(move || accessible.get())
                .disabled(move || disabled.get()),
        );

    view! {
        control(
            node_ref = field_ref,
            class = "gds-time-field",
            tabindex = Focus::Sequential,
            {..own},
            class = class,
            {..attrs},
            on:focus_in = move |_| focused.set(true),
            on:focus_out = move |_| {
                focused.set(false);
                pending_digit.set(None);
            },
            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                if disabled.get_untracked() {
                    return;
                }
                let mut ed = snapshot_editor();
                match &ev.key {
                    Key::Named(NamedKey::ArrowUp) => {
                        ed.step(1);
                    }
                    Key::Named(NamedKey::ArrowDown) => {
                        ed.step(-1);
                    }
                    Key::Named(NamedKey::ArrowLeft) => {
                        ed.move_segment(-1);
                    }
                    Key::Named(NamedKey::ArrowRight) => {
                        ed.move_segment(1);
                    }
                    Key::Named(NamedKey::Backspace | NamedKey::Delete) => {
                        ed.clear_active();
                    }
                    Key::Character(ch) => {
                        if let Some(d) = ch.chars().next().and_then(|c| c.to_digit(10)) {
                            ed.push_digit(d);
                        } else if matches!(ch.as_str(), "a" | "A") {
                            ed.set_period(false);
                        } else if matches!(ch.as_str(), "p" | "P") {
                            ed.set_period(true);
                        } else {
                            return;
                        }
                    }
                    _ => return,
                }
                ev.prevent_default();
                ev.stop_propagation();
                apply_editor(ed);
            },
        ) {
            {move || {
                let ed = SegmentEditor::new(chosen.get(), precision, hour_cycle.get());
                let cur_seg = active_seg.get();
                let is_focused = focused.get();
                let segs = ed.segments();
                let mut parts: Vec<AnyView> = Vec::with_capacity(segs.len() * 2);
                for (idx, &seg) in segs.iter().enumerate() {
                    if idx > 0 && seg != TimeSegment::Period {
                        parts.push(AnyView::new(view! {
                            text(class = "gds-time-field__sep", a11y:hidden = true) { ":" }
                        }));
                    }
                    let txt = ed.display(seg);
                    let selected = is_focused && cur_seg == seg;
                    let is_period = seg == TimeSegment::Period;
                    parts.push(AnyView::new(view! {
                        text(
                            class = "gds-time-field__segment",
                            attr:data-selected = selected.then(|| "true".to_owned()),
                            attr:data-period = is_period.then(|| "true".to_owned()),
                            on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                                if ev.button == Some(PointerButton::Primary) && !disabled.get_untracked() {
                                    ev.stop_propagation();
                                    active_seg.set(seg);
                                    pending_digit.set(None);
                                    field_ref.focus();
                                }
                            },
                        ) {{txt}}
                    }));
                }
                parts
            }}
        }
    }
}
