//! Deterministic timeline drag-move, cell-drop, and duration-resize math.
//!
//! Converts pointer-derived target dates and minute offsets into snapped, DST-safe
//! `(EventDraft, EditScope)` payloads ready for [`super::CalendarStore::edit`].
use super::ics::zones::resolve_iana;
use super::model::{
    EditScope, EventDraft, EventTiming, OccurrenceSpan, RepeatPreset, resolve_local,
};
use super::recurrence::EventOccurrence;
use chrono::{DateTime, Duration, NaiveDate, NaiveTime, Timelike, Utc};
use chrono_tz::Tz;

pub const DEFAULT_SNAP_MINUTES: u16 = 5;
pub const MIN_EVENT_DURATION_MINUTES: u16 = 5;
pub const EXACT_SNAP_MINUTES: u16 = 1;
const MINUTES_PER_DAY: i32 = 1440;

/// Allowed UI snap-granularity presets (in minutes).
pub const SNAP_PRESETS: [u16; 5] = [1, 5, 10, 15, 30];

/// Continuous vertical timeline zoom scale and snap granularity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimelineScale {
    pub px_per_hour: f32,
    pub snap_minutes: u16,
}

impl TimelineScale {
    pub const MIN_PX_PER_HOUR: f32 = 32.0;
    pub const MAX_PX_PER_HOUR: f32 = 160.0;
    pub const DEFAULT_PX_PER_HOUR: f32 = 64.0;
    pub const ZOOM_STEP_PX: f32 = 16.0;

    #[must_use]
    pub fn new(px_per_hour: f32, snap_minutes: u16) -> Self {
        let px = if px_per_hour.is_finite() {
            px_per_hour.clamp(Self::MIN_PX_PER_HOUR, Self::MAX_PX_PER_HOUR)
        } else {
            Self::DEFAULT_PX_PER_HOUR
        };
        Self {
            px_per_hour: px,
            snap_minutes: snap_minutes.max(1),
        }
    }

    #[must_use]
    pub fn zoom_in(self) -> Self {
        Self::new(self.px_per_hour + Self::ZOOM_STEP_PX, self.snap_minutes)
    }

    #[must_use]
    pub fn zoom_out(self) -> Self {
        Self::new(self.px_per_hour - Self::ZOOM_STEP_PX, self.snap_minutes)
    }

    #[must_use]
    pub fn reset_zoom(self) -> Self {
        Self::new(Self::DEFAULT_PX_PER_HOUR, self.snap_minutes)
    }

    #[must_use]
    pub fn zoom_percent(self) -> u16 {
        ((self.px_per_hour / Self::DEFAULT_PX_PER_HOUR) * 100.0).round() as u16
    }

    #[must_use]
    pub fn minute_to_px(self, minute: u16) -> f32 {
        (f32::from(minute.min(1440)) / 60.0) * self.px_per_hour
    }

    #[must_use]
    pub fn px_to_minute(self, y_px: f32) -> i32 {
        if !y_px.is_finite() || self.px_per_hour <= 0.0 {
            return 0;
        }
        (((y_px / self.px_per_hour) * 60.0).round() as i32).clamp(0, MINUTES_PER_DAY)
    }

    #[must_use]
    pub fn total_height_px(self) -> f32 {
        24.0 * self.px_per_hour
    }

    /// Adaptive sub-hour guide ticks: clean hour lines only at default zoom (no forced 30m lock).
    #[must_use]
    pub fn sub_hour_ticks(self) -> &'static [u16] {
        if self.px_per_hour < 84.0 {
            &[]
        } else if self.px_per_hour < 124.0 {
            &[15, 30, 45]
        } else {
            &[10, 20, 30, 40, 50]
        }
    }
}

impl Default for TimelineScale {
    fn default() -> Self {
        Self::new(Self::DEFAULT_PX_PER_HOUR, DEFAULT_SNAP_MINUTES)
    }
}

/// Planned event timing from a timeline blank-space click or pointer drag-selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DragCreatePlan {
    pub date: NaiveDate,
    pub start_minute: u16,
    pub end_minute: u16,
    pub timing: EventTiming,
}

/// User intent when dragging or resizing an instance of a recurring series.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DragScopeChoice {
    /// Split/override only the dragged occurrence (default for recurring drags).
    #[default]
    SingleOccurrence,
    /// Shift the entire recurring series master.
    EntireSeries,
}

/// Target date and pointer minute offset (`0..=1440`) for a timeline drag-move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoveTarget {
    pub date: NaiveDate,
    pub start_minute: i32,
    pub snap_minutes: u16,
}

impl MoveTarget {
    #[must_use]
    pub fn snapped(date: NaiveDate, start_minute: i32) -> Self {
        Self::with_snap(date, start_minute, DEFAULT_SNAP_MINUTES)
    }

    #[must_use]
    pub fn with_snap(date: NaiveDate, start_minute: i32, snap_minutes: u16) -> Self {
        Self {
            date,
            start_minute,
            snap_minutes: snap_minutes.max(1),
        }
    }
}

/// Target bottom-edge minute offset for a timeline duration resize.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResizeTarget {
    pub end_minute: i32,
    pub snap_minutes: u16,
    pub min_duration_minutes: u16,
}

impl ResizeTarget {
    #[must_use]
    pub fn snapped(end_minute: i32) -> Self {
        Self::with_snap(end_minute, DEFAULT_SNAP_MINUTES)
    }

    #[must_use]
    pub fn with_snap(end_minute: i32, snap_minutes: u16) -> Self {
        let snap = snap_minutes.max(1);
        let min_duration_minutes = if snap == 1 {
            1
        } else {
            MIN_EVENT_DURATION_MINUTES
        };
        Self {
            end_minute,
            snap_minutes: snap,
            min_duration_minutes,
        }
    }
}

/// Ready-to-commit reschedule plan plus the live display-zone preview span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RescheduleResult {
    pub draft: EventDraft,
    pub scope: EditScope,
    pub preview_span: OccurrenceSpan,
}

/// Snaps a raw minute offset to the nearest multiple of `step`, clamped to `0..=1440`.
#[must_use]
pub fn snap_to_grid(minutes: i32, step: u16) -> u16 {
    let step_i32 = i32::from(step.max(1));
    let clamped = minutes.clamp(0, MINUTES_PER_DAY);
    let rounded = ((clamped + step_i32 / 2) / step_i32) * step_i32;
    u16::try_from(rounded.clamp(0, MINUTES_PER_DAY)).unwrap_or(1440)
}

/// Plans a timeline blank-space click or drag-select into a snapped [`EventTiming`] range.
#[must_use]
pub fn plan_drag_create(
    date: NaiveDate,
    anchor_minute: i32,
    current_minute: i32,
    dragged: bool,
    snap_minutes: u16,
    default_duration_minutes: u16,
    display: Tz,
) -> DragCreatePlan {
    let snap = snap_minutes.max(1);
    let min_dur = if snap <= 1 {
        1
    } else {
        MIN_EVENT_DURATION_MINUTES
    };
    let max_start = u16::try_from(MINUTES_PER_DAY - i32::from(min_dur)).unwrap_or(1435);
    let (start_minute, end_minute) = if !dragged {
        let start = snap_to_grid(anchor_minute, snap).min(max_start);
        let dur = default_duration_minutes.max(min_dur);
        let end = start.saturating_add(dur).min(1440);
        (start, end)
    } else {
        let lo = anchor_minute.min(current_minute);
        let hi = anchor_minute.max(current_minute);
        let start = snap_to_grid(lo, snap).min(max_start);
        let snapped_end = snap_to_grid(hi, snap);
        let end = snapped_end.max(start.saturating_add(min_dur)).min(1440);
        (start, end)
    };

    let start_dt = date.and_time(time_from_minutes(start_minute));
    let end_dt = if end_minute >= 1440 {
        date.succ_opt().unwrap_or(date).and_time(NaiveTime::MIN)
    } else {
        date.and_time(time_from_minutes(end_minute))
    };

    DragCreatePlan {
        date,
        start_minute,
        end_minute,
        timing: EventTiming::zoned(display, start_dt, end_dt),
    }
}

/// Plans a Week/Day timeline drag-move to `target`, preserving duration (down to 1 minute) and
/// native `TZID` across cross-day moves and DST boundaries.
#[must_use]
pub fn plan_drag_move(
    occurrence: &EventOccurrence,
    target: MoveTarget,
    display: Tz,
    choice: DragScopeChoice,
) -> RescheduleResult {
    let duration = occurrence.event.timing.duration().max(Duration::minutes(1));
    let snapped_start = snap_to_grid(target.start_minute, target.snap_minutes);
    // Keep start strictly inside the target day so the block begins on `target.date`.
    let max_start =
        u16::try_from(MINUTES_PER_DAY - i32::from(target.snap_minutes.max(1))).unwrap_or(1435);
    let start_min = snapped_start.min(max_start);

    let new_occurrence_timing = match &occurrence.event.timing {
        EventTiming::AllDay {
            start,
            end_exclusive,
        } => {
            let days = end_exclusive
                .signed_duration_since(*start)
                .max(Duration::days(1));
            EventTiming::AllDay {
                start: target.date,
                end_exclusive: target.date + days,
            }
        }
        EventTiming::Floating { .. } => {
            let wall_start = target.date.and_time(time_from_minutes(start_min));
            EventTiming::Floating {
                start: wall_start,
                end: wall_start + duration,
            }
        }
        EventTiming::Zoned {
            start: orig_start,
            tzid,
            ..
        } => {
            let display_wall = target.date.and_time(time_from_minutes(start_min));
            let new_start_utc = resolve_local(display, display_wall).with_timezone(&Utc);
            build_native_zoned(tzid, *orig_start.offset(), new_start_utc, duration)
        }
    };

    finalize_reschedule(occurrence, new_occurrence_timing, display, choice)
}

/// Plans a Month-grid cell drag-drop onto `new_start_date`, preserving all-day span or timed
/// wall-clock start time in the event's native timezone (DST-safe!).
#[must_use]
pub fn plan_cell_move(
    occurrence: &EventOccurrence,
    new_start_date: NaiveDate,
    display: Tz,
    choice: DragScopeChoice,
) -> RescheduleResult {
    let new_occurrence_timing = match &occurrence.event.timing {
        EventTiming::AllDay {
            start,
            end_exclusive,
        } => {
            let days = end_exclusive
                .signed_duration_since(*start)
                .max(Duration::days(1));
            EventTiming::AllDay {
                start: new_start_date,
                end_exclusive: new_start_date + days,
            }
        }
        EventTiming::Floating { start, end } => {
            let dur = (*end - *start).max(Duration::minutes(1));
            let shifted_start = new_start_date.and_time(start.time());
            EventTiming::Floating {
                start: shifted_start,
                end: shifted_start + dur,
            }
        }
        EventTiming::Zoned { start, end, tzid } => {
            let dur = (*end - *start).max(Duration::minutes(1));
            if let Some(native_tz) = resolve_iana(tzid) {
                let native_time = start.with_timezone(&native_tz).time();
                let new_start_native =
                    resolve_local(native_tz, new_start_date.and_time(native_time));
                let new_end_utc = new_start_native.with_timezone(&Utc) + dur;
                EventTiming::Zoned {
                    start: new_start_native.fixed_offset(),
                    end: new_end_utc.with_timezone(&native_tz).fixed_offset(),
                    tzid: tzid.clone(),
                }
            } else {
                let offset = *start.offset();
                let shifted_start = new_start_date
                    .and_time(start.time())
                    .and_local_timezone(offset)
                    .earliest()
                    .unwrap_or(*start);
                EventTiming::Zoned {
                    start: shifted_start,
                    end: shifted_start + dur,
                    tzid: tzid.clone(),
                }
            }
        }
    };

    finalize_reschedule(occurrence, new_occurrence_timing, display, choice)
}

/// Plans a timeline bottom-edge resize to `target.end_minute`, clamping duration to at least
/// `target.min_duration_minutes`.
#[must_use]
pub fn plan_duration_resize(
    occurrence: &EventOccurrence,
    target: ResizeTarget,
    display: Tz,
    choice: DragScopeChoice,
) -> RescheduleResult {
    let min_dur = target.min_duration_minutes.max(1);
    let new_occurrence_timing = match &occurrence.event.timing {
        EventTiming::AllDay {
            start,
            end_exclusive,
        } => {
            let days = end_exclusive
                .signed_duration_since(*start)
                .max(Duration::days(1));
            EventTiming::AllDay {
                start: *start,
                end_exclusive: *start + days,
            }
        }
        EventTiming::Floating { .. } | EventTiming::Zoned { .. } => {
            let occ_timing = occurrence
                .event
                .timing
                .shifted_to(occurrence.key)
                .unwrap_or_else(|| occurrence.event.timing.clone());
            let start_display = match occ_timing.in_zone(display) {
                OccurrenceSpan::Timed { start, .. } => start,
                OccurrenceSpan::AllDay { start, .. } => {
                    resolve_local(display, start.and_time(NaiveTime::MIN))
                }
            };
            let start_min =
                u16::try_from(start_display.hour() * 60 + start_display.minute()).unwrap_or(0);
            let snapped_end = snap_to_grid(target.end_minute, target.snap_minutes);
            let clamped_end = snapped_end
                .max(start_min.saturating_add(min_dur))
                .min(u16::try_from(MINUTES_PER_DAY).unwrap_or(1440));
            let new_duration = Duration::minutes(i64::from(
                clamped_end.saturating_sub(start_min).max(min_dur),
            ));

            match occ_timing {
                EventTiming::Floating { start, .. } => EventTiming::Floating {
                    start,
                    end: start + new_duration,
                },
                EventTiming::Zoned { start, tzid, .. } => build_native_zoned(
                    &tzid,
                    *start.offset(),
                    start.with_timezone(&Utc),
                    new_duration,
                ),
                EventTiming::AllDay {
                    start,
                    end_exclusive,
                } => EventTiming::AllDay {
                    start,
                    end_exclusive,
                },
            }
        }
    };

    finalize_reschedule(occurrence, new_occurrence_timing, display, choice)
}

fn finalize_reschedule(
    occurrence: &EventOccurrence,
    new_occurrence_timing: EventTiming,
    display: Tz,
    choice: DragScopeChoice,
) -> RescheduleResult {
    let mut draft = EventDraft::from_event(&occurrence.event);
    let preview_span = new_occurrence_timing.in_zone(display);

    let scope = if occurrence.is_recurring() {
        match choice {
            DragScopeChoice::SingleOccurrence => {
                draft.timing = new_occurrence_timing;
                draft.repeat = RepeatPreset::None;
                EditScope::Occurrence(occurrence.key)
            }
            DragScopeChoice::EntireSeries => {
                // Apply the same start delta and new duration onto the series master's timing.
                let old_occ_start = occurrence.span.start_utc(display);
                let new_occ_start = preview_span.start_utc(display);
                let delta = new_occ_start - old_occ_start;
                let new_dur = new_occurrence_timing.duration();
                draft.timing = shift_master_timing(&occurrence.event.timing, delta, new_dur);
                EditScope::Series
            }
        }
    } else {
        draft.timing = new_occurrence_timing;
        EditScope::Series
    };

    RescheduleResult {
        draft,
        scope,
        preview_span,
    }
}

fn shift_master_timing(
    master: &EventTiming,
    delta: Duration,
    new_duration: Duration,
) -> EventTiming {
    match master {
        EventTiming::AllDay { start, .. } => {
            let shift_days = Duration::days(delta.num_days());
            let new_start = *start + shift_days;
            EventTiming::AllDay {
                start: new_start,
                end_exclusive: new_start + new_duration.max(Duration::days(1)),
            }
        }
        EventTiming::Floating { start, .. } => {
            let new_start = *start + delta;
            EventTiming::Floating {
                start: new_start,
                end: new_start + new_duration,
            }
        }
        EventTiming::Zoned { start, tzid, .. } => {
            let new_start_utc = start.with_timezone(&Utc) + delta;
            build_native_zoned(tzid, *start.offset(), new_start_utc, new_duration)
        }
    }
}

fn build_native_zoned(
    tzid: &str,
    fallback_offset: chrono::FixedOffset,
    start_utc: DateTime<Utc>,
    duration: Duration,
) -> EventTiming {
    let end_utc = start_utc + duration;
    if let Some(native_tz) = resolve_iana(tzid) {
        EventTiming::Zoned {
            start: start_utc.with_timezone(&native_tz).fixed_offset(),
            end: end_utc.with_timezone(&native_tz).fixed_offset(),
            tzid: tzid.to_owned(),
        }
    } else {
        EventTiming::Zoned {
            start: start_utc.with_timezone(&fallback_offset),
            end: end_utc.with_timezone(&fallback_offset),
            tzid: tzid.to_owned(),
        }
    }
}

fn time_from_minutes(minutes: u16) -> NaiveTime {
    let clamped = minutes.min(1439);
    let hour = u32::from(clamped / 60);
    let minute = u32::from(clamped % 60);
    NaiveTime::from_hms_opt(hour, minute, 0).unwrap_or(NaiveTime::MIN)
}
