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

pub const DEFAULT_SNAP_MINUTES: u16 = 15;
pub const MIN_EVENT_DURATION_MINUTES: u16 = 15;
const MINUTES_PER_DAY: i32 = 1440;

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
        Self {
            date,
            start_minute,
            snap_minutes: DEFAULT_SNAP_MINUTES,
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
        Self {
            end_minute,
            snap_minutes: DEFAULT_SNAP_MINUTES,
            min_duration_minutes: MIN_EVENT_DURATION_MINUTES,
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

/// Plans a Week/Day timeline drag-move to `target`, preserving duration and native `TZID`
/// across cross-day moves and DST boundaries.
#[must_use]
pub fn plan_drag_move(
    occurrence: &EventOccurrence,
    target: MoveTarget,
    display: Tz,
    choice: DragScopeChoice,
) -> RescheduleResult {
    let duration = occurrence
        .event
        .timing
        .duration()
        .max(Duration::minutes(i64::from(MIN_EVENT_DURATION_MINUTES)));
    let snapped_start = snap_to_grid(target.start_minute, target.snap_minutes);
    // Keep start strictly inside the target day (`00:00..=23:45` at 15m grid) so the block begins on `target.date`.
    let max_start =
        u16::try_from(MINUTES_PER_DAY - i32::from(target.snap_minutes.max(1))).unwrap_or(1425);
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
            let dur = (*end - *start).max(Duration::minutes(i64::from(MIN_EVENT_DURATION_MINUTES)));
            let shifted_start = new_start_date.and_time(start.time());
            EventTiming::Floating {
                start: shifted_start,
                end: shifted_start + dur,
            }
        }
        EventTiming::Zoned { start, end, tzid } => {
            let dur = (*end - *start).max(Duration::minutes(i64::from(MIN_EVENT_DURATION_MINUTES)));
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
