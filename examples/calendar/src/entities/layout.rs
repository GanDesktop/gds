//! Conflict-free calendar view layouts (Month, Week, Day, Agenda) and search filtering.
//!
//! All geometry is pure data (column indices, lanes, minute ranges `0..=1440`) so UI views render
//! deterministically at any window tier and font scale without recomputing scheduling math.
use super::model::{CalendarId, EventStatus, OccurrenceSpan};
use super::recurrence::{DateWindow, EventOccurrence};
use chrono::{Datelike, Days, Duration, NaiveDate, NaiveTime, Timelike, Weekday};
use std::cmp::Reverse;

const MINUTES_PER_DAY: u16 = 1440;
/// Working-day window (`08:00`–`18:00`) used to highlight free focus blocks in [`DaySummary`].
const FOCUS_START_MINUTE: u16 = 8 * 60;
const FOCUS_END_MINUTE: u16 = 18 * 60;
const MIN_FREE_BLOCK_MINUTES: u16 = 30;

/// First day of the week displayed in Month and Week views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WeekStart {
    #[default]
    Monday,
    Sunday,
}

impl WeekStart {
    /// Column index (`0..7`) of `weekday` under this week start.
    #[must_use]
    pub fn column(self, weekday: Weekday) -> usize {
        let offset = match self {
            Self::Monday => weekday.num_days_from_monday(),
            Self::Sunday => weekday.num_days_from_sunday(),
        };
        usize::try_from(offset).unwrap_or(0)
    }

    /// The first calendar day of the week containing `date`.
    #[must_use]
    pub fn start_of_week(self, date: NaiveDate) -> NaiveDate {
        let back = u64::try_from(self.column(date.weekday())).unwrap_or(0);
        date.checked_sub_days(Days::new(back)).unwrap_or(date)
    }

    /// Ordered weekday headers (`[Mon..Sun]` or `[Sun..Sat]`).
    #[must_use]
    pub fn weekdays(self) -> [Weekday; 7] {
        match self {
            Self::Monday => [
                Weekday::Mon,
                Weekday::Tue,
                Weekday::Wed,
                Weekday::Thu,
                Weekday::Fri,
                Weekday::Sat,
                Weekday::Sun,
            ],
            Self::Sunday => [
                Weekday::Sun,
                Weekday::Mon,
                Weekday::Tue,
                Weekday::Wed,
                Weekday::Thu,
                Weekday::Fri,
                Weekday::Sat,
            ],
        }
    }
}

/// Horizontal bar spanning `column_span` consecutive day columns in a week row or all-day tray.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpanSegment {
    pub occurrence: EventOccurrence,
    pub start_column: usize,
    pub column_span: usize,
    pub lane: usize,
    pub continues_before: bool,
    pub continues_after: bool,
}

/// Single day cell inside a [`MonthWeek`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthDay {
    pub date: NaiveDate,
    pub in_month: bool,
    pub is_today: bool,
    /// Single-day timed occurrences on this day, sorted chronologically.
    pub timed: Vec<EventOccurrence>,
    /// Total non-cancelled occurrences touching this day (all-day, multi-day, and timed).
    pub busy: usize,
}

/// One 7-day row of a [`MonthGrid`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthWeek {
    pub iso_week: u32,
    pub days: Vec<MonthDay>,
    pub segments: Vec<SpanSegment>,
    pub lane_count: usize,
}

/// 6x7 (42-day) month calendar grid with deterministic spanning bar lanes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthGrid {
    /// First day of the displayed month (`YYYY-MM-01`).
    pub month: NaiveDate,
    pub week_start: WeekStart,
    pub weeks: Vec<MonthWeek>,
}

impl MonthGrid {
    /// The 42-day `[start, end_exclusive)` window covering all 6 rows of `month`.
    #[must_use]
    pub fn window(month: NaiveDate, week_start: WeekStart) -> DateWindow {
        let first = first_of_month(month);
        let grid_start = week_start.start_of_week(first);
        DateWindow::days_from(grid_start, 42)
    }

    /// Lays out `occurrences` across the 6x7 grid of `month`.
    #[must_use]
    pub fn build(
        occurrences: &[EventOccurrence],
        month: NaiveDate,
        week_start: WeekStart,
        today: NaiveDate,
    ) -> Self {
        let first = first_of_month(month);
        let target_year = first.year();
        let target_month = first.month();
        let grid_start = week_start.start_of_week(first);
        let mut weeks = Vec::with_capacity(6);

        for week_idx in 0..6u64 {
            let row_start = grid_start
                .checked_add_days(Days::new(week_idx * 7))
                .unwrap_or(grid_start);
            let mid_week = row_start
                .checked_add_days(Days::new(3))
                .unwrap_or(row_start);
            let iso_week = mid_week.iso_week().week();
            let (segments, lane_count) =
                pack_span_segments(occurrences, row_start, 7, is_month_span);

            let mut days = Vec::with_capacity(7);
            for col in 0..7u64 {
                let date = row_start
                    .checked_add_days(Days::new(col))
                    .unwrap_or(row_start);
                let mut timed: Vec<EventOccurrence> = occurrences
                    .iter()
                    .filter(|occ| !is_month_span(occ) && occ.span.covers(date))
                    .cloned()
                    .collect();
                timed.sort_by(compare_timed_occurrences);

                let busy = occurrences
                    .iter()
                    .filter(|occ| {
                        occ.event.status != EventStatus::Cancelled && occ.span.covers(date)
                    })
                    .count();

                days.push(MonthDay {
                    date,
                    in_month: date.year() == target_year && date.month() == target_month,
                    is_today: date == today,
                    timed,
                    busy,
                });
            }

            weeks.push(MonthWeek {
                iso_week,
                days,
                segments,
                lane_count,
            });
        }

        Self {
            month: first,
            week_start,
            weeks,
        }
    }
}

/// Positioned timed event block within a 24-hour [`DayColumn`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimedBlock {
    pub occurrence: EventOccurrence,
    pub start_minute: u16,
    pub end_minute: u16,
    /// Zero-based column within this block's overlap cluster.
    pub column_index: usize,
    /// Total simultaneous columns in this block's overlap cluster (`>= 1`).
    pub column_count: usize,
    pub continues_before: bool,
    pub continues_after: bool,
}

/// Single day's timed schedule with conflict-free sweep-line columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayColumn {
    pub date: NaiveDate,
    pub is_today: bool,
    pub blocks: Vec<TimedBlock>,
}

/// 7-day timeline with an all-day / multi-day header tray and 7 concurrent-column day tracks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeekTimeline {
    pub iso_week: u32,
    pub days: Vec<DayColumn>,
    pub all_day: Vec<SpanSegment>,
    pub all_day_lanes: usize,
}

impl WeekTimeline {
    #[must_use]
    pub fn window(anchor: NaiveDate, week_start: WeekStart) -> DateWindow {
        DateWindow::days_from(week_start.start_of_week(anchor), 7)
    }

    #[must_use]
    pub fn build(
        occurrences: &[EventOccurrence],
        anchor: NaiveDate,
        week_start: WeekStart,
        today: NaiveDate,
    ) -> Self {
        let start = week_start.start_of_week(anchor);
        let iso_week = start
            .checked_add_days(Days::new(3))
            .unwrap_or(start)
            .iso_week()
            .week();
        let (all_day, all_day_lanes) =
            pack_span_segments(occurrences, start, 7, is_timeline_all_day);
        let days = (0..7u64)
            .map(|offset| {
                let date = start.checked_add_days(Days::new(offset)).unwrap_or(start);
                build_day_column(occurrences, date, today)
            })
            .collect();
        Self {
            iso_week,
            days,
            all_day,
            all_day_lanes,
        }
    }
}

/// Half-open minute range within a day (`0..=1440`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MinuteRange {
    pub start: u16,
    pub end: u16,
}

impl MinuteRange {
    #[must_use]
    pub fn duration_minutes(self) -> u16 {
        self.end.saturating_sub(self.start)
    }
}

/// Aggregated summary metrics for Day view's header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaySummary {
    pub event_count: usize,
    pub scheduled_minutes: u32,
    pub free_blocks: Vec<MinuteRange>,
}

/// Spacious single-day timeline with all-day tray, overlap-free blocks, and focus summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayTimeline {
    pub column: DayColumn,
    pub all_day: Vec<SpanSegment>,
    pub all_day_lanes: usize,
    pub summary: DaySummary,
}

impl DayTimeline {
    #[must_use]
    pub fn build(occurrences: &[EventOccurrence], date: NaiveDate, today: NaiveDate) -> Self {
        let (all_day, all_day_lanes) =
            pack_span_segments(occurrences, date, 1, is_timeline_all_day);
        let column = build_day_column(occurrences, date, today);
        let summary = compute_day_summary(&all_day, &column);
        Self {
            column,
            all_day,
            all_day_lanes,
            summary,
        }
    }
}

/// How an occurrence's time should be presented on a particular agenda date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgendaTime {
    AllDay,
    Range { start: NaiveTime, end: NaiveTime },
    Starts(NaiveTime),
    Ends(NaiveTime),
    Continues,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgendaItem {
    pub occurrence: EventOccurrence,
    pub time: AgendaTime,
}

/// One chronological day section in the Agenda stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgendaGroup {
    pub date: NaiveDate,
    pub is_today: bool,
    pub items: Vec<AgendaItem>,
}

impl AgendaGroup {
    /// Groups occurrences by day across `window`, omitting empty days.
    #[must_use]
    pub fn build(
        occurrences: &[EventOccurrence],
        window: DateWindow,
        today: NaiveDate,
    ) -> Vec<Self> {
        let mut groups = Vec::new();
        for date in window.days() {
            let mut items = Vec::new();
            for occ in occurrences {
                if !occ.span.covers(date) {
                    continue;
                }
                let time = agenda_time_for_day(&occ.span, date);
                items.push(AgendaItem {
                    occurrence: occ.clone(),
                    time,
                });
            }
            if items.is_empty() {
                continue;
            }
            items.sort_by(|a, b| agenda_sort_key(a).cmp(&agenda_sort_key(b)));
            groups.push(Self {
                date,
                is_today: date == today,
                items,
            });
        }
        groups
    }
}

/// Filter criteria for searching events across collections and windows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventQuery {
    pub text: String,
    pub calendars: Option<Vec<CalendarId>>,
    pub categories: Vec<String>,
    pub window: Option<DateWindow>,
    pub include_cancelled: bool,
}

impl EventQuery {
    #[must_use]
    pub fn matches(&self, occurrence: &EventOccurrence) -> bool {
        if !self.include_cancelled && occurrence.event.status == EventStatus::Cancelled {
            return false;
        }
        if let Some(allowed) = &self.calendars
            && !allowed.contains(&occurrence.event.calendar_id)
        {
            return false;
        }
        if let Some(window) = self.window
            && !window.overlaps(&occurrence.span)
        {
            return false;
        }
        if !self.categories.is_empty() {
            let has_category = self.categories.iter().all(|wanted| {
                occurrence
                    .event
                    .categories
                    .iter()
                    .any(|cat| cat.eq_ignore_ascii_case(wanted))
            });
            if !has_category {
                return false;
            }
        }
        let terms: Vec<String> = self
            .text
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        if terms.is_empty() {
            return true;
        }
        let haystack: Vec<String> = occurrence
            .event
            .search_haystack()
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase)
            .collect();
        terms
            .iter()
            .all(|term| haystack.iter().any(|field| field.contains(term)))
    }
}

fn first_of_month(date: NaiveDate) -> NaiveDate {
    NaiveDate::from_ymd_opt(date.year(), date.month(), 1).unwrap_or(date)
}

fn is_month_span(occ: &EventOccurrence) -> bool {
    matches!(occ.span, OccurrenceSpan::AllDay { .. }) || occ.span.is_multi_day()
}

fn is_timeline_all_day(occ: &EventOccurrence) -> bool {
    match occ.span {
        OccurrenceSpan::AllDay { .. } => true,
        OccurrenceSpan::Timed { start, end } => {
            end.signed_duration_since(start) >= Duration::hours(24)
        }
    }
}

fn pack_span_segments(
    occurrences: &[EventOccurrence],
    row_start: NaiveDate,
    columns: usize,
    predicate: impl Fn(&EventOccurrence) -> bool,
) -> (Vec<SpanSegment>, usize) {
    let col_u64 = u64::try_from(columns).unwrap_or(1);
    let row_end = row_start
        .checked_add_days(Days::new(col_u64.saturating_sub(1)))
        .unwrap_or(row_start);

    struct Candidate {
        occurrence: EventOccurrence,
        start_col: usize,
        end_col: usize,
        continues_before: bool,
        continues_after: bool,
    }

    let mut candidates = Vec::new();
    for occ in occurrences {
        if !predicate(occ) {
            continue;
        }
        let first = occ.span.first_day();
        let last = occ.span.last_day();
        if last < row_start || first > row_end {
            continue;
        }
        let clamped_start = first.max(row_start);
        let clamped_end = last.min(row_end);
        let start_col = usize::try_from(clamped_start.signed_duration_since(row_start).num_days())
            .unwrap_or(0)
            .min(columns.saturating_sub(1));
        let end_col = usize::try_from(clamped_end.signed_duration_since(row_start).num_days())
            .unwrap_or(start_col)
            .min(columns.saturating_sub(1));
        candidates.push(Candidate {
            occurrence: occ.clone(),
            start_col,
            end_col,
            continues_before: first < row_start,
            continues_after: last > row_end,
        });
    }

    // Earlier start first, then longer spans first so multi-day bars pack tightly without gaps.
    candidates.sort_by(|a, b| {
        let span_a = a.end_col - a.start_col + 1;
        let span_b = b.end_col - b.start_col + 1;
        let all_day_a = !matches!(a.occurrence.span, OccurrenceSpan::AllDay { .. });
        let all_day_b = !matches!(b.occurrence.span, OccurrenceSpan::AllDay { .. });
        (
            a.start_col,
            Reverse(span_a),
            all_day_a,
            &a.occurrence.event.summary,
            a.occurrence.event.uid.as_str(),
        )
            .cmp(&(
                b.start_col,
                Reverse(span_b),
                all_day_b,
                &b.occurrence.event.summary,
                b.occurrence.event.uid.as_str(),
            ))
    });

    let mut lane_occupancy: Vec<Vec<bool>> = Vec::new();
    let mut segments = Vec::with_capacity(candidates.len());

    for cand in candidates {
        let lane = lane_occupancy
            .iter()
            .position(|cols| {
                cols[cand.start_col..=cand.end_col]
                    .iter()
                    .all(|used| !*used)
            })
            .unwrap_or_else(|| {
                lane_occupancy.push(vec![false; columns]);
                lane_occupancy.len() - 1
            });
        for used in &mut lane_occupancy[lane][cand.start_col..=cand.end_col] {
            *used = true;
        }
        segments.push(SpanSegment {
            occurrence: cand.occurrence,
            start_column: cand.start_col,
            column_span: cand.end_col - cand.start_col + 1,
            lane,
            continues_before: cand.continues_before,
            continues_after: cand.continues_after,
        });
    }

    let lane_count = lane_occupancy.len();
    (segments, lane_count)
}

fn build_day_column(
    occurrences: &[EventOccurrence],
    date: NaiveDate,
    today: NaiveDate,
) -> DayColumn {
    struct RawBlock {
        occurrence: EventOccurrence,
        start_minute: u16,
        end_minute: u16,
        overlap_end: u16,
        continues_before: bool,
        continues_after: bool,
    }

    let mut raw = Vec::new();
    for occ in occurrences {
        if is_timeline_all_day(occ) || !occ.span.covers(date) {
            continue;
        }
        let OccurrenceSpan::Timed { start, end } = occ.span else {
            continue;
        };
        let continues_before = start.date_naive() < date;
        let continues_after = occ.span.last_day() > date;
        let start_minute = if continues_before {
            0
        } else {
            minute_of_day(start.time())
        };
        let end_minute = if continues_after || end.date_naive() > date {
            MINUTES_PER_DAY
        } else {
            minute_of_day(end.time())
        };
        // Treat zero-minute milestones as occupying 1 minute for clustering without colliding with
        // an adjacent meeting that starts exactly at `end_minute`.
        let overlap_end = end_minute
            .max(start_minute.saturating_add(1))
            .min(MINUTES_PER_DAY);
        raw.push(RawBlock {
            occurrence: occ.clone(),
            start_minute,
            end_minute,
            overlap_end,
            continues_before,
            continues_after,
        });
    }

    raw.sort_by(|a, b| {
        (
            a.start_minute,
            Reverse(a.overlap_end),
            &a.occurrence.event.summary,
            a.occurrence.event.uid.as_str(),
        )
            .cmp(&(
                b.start_minute,
                Reverse(b.overlap_end),
                &b.occurrence.event.summary,
                b.occurrence.event.uid.as_str(),
            ))
    });

    // Sweep-line partition into connected overlap clusters, then greedy column assignment per cluster.
    let mut blocks = Vec::with_capacity(raw.len());
    let mut cursor = 0usize;
    while cursor < raw.len() {
        let cluster_start = cursor;
        let mut cluster_end_minute = raw[cursor].overlap_end;
        cursor += 1;
        while cursor < raw.len() && raw[cursor].start_minute < cluster_end_minute {
            cluster_end_minute = cluster_end_minute.max(raw[cursor].overlap_end);
            cursor += 1;
        }

        let mut col_ends: Vec<u16> = Vec::new();
        let mut assigned: Vec<(usize, usize)> = Vec::with_capacity(cursor - cluster_start);
        for (offset, item) in raw[cluster_start..cursor].iter().enumerate() {
            let col = col_ends
                .iter()
                .position(|&end| end <= item.start_minute)
                .unwrap_or_else(|| {
                    col_ends.push(0);
                    col_ends.len() - 1
                });
            col_ends[col] = item.overlap_end;
            assigned.push((cluster_start + offset, col));
        }

        let column_count = col_ends.len().max(1);
        for (idx, column_index) in assigned {
            let item = &raw[idx];
            blocks.push(TimedBlock {
                occurrence: item.occurrence.clone(),
                start_minute: item.start_minute,
                end_minute: item.end_minute,
                column_index,
                column_count,
                continues_before: item.continues_before,
                continues_after: item.continues_after,
            });
        }
    }

    DayColumn {
        date,
        is_today: date == today,
        blocks,
    }
}

fn compute_day_summary(all_day: &[SpanSegment], column: &DayColumn) -> DaySummary {
    let active_all_day = all_day
        .iter()
        .filter(|s| s.occurrence.event.status != EventStatus::Cancelled)
        .count();
    let mut busy_intervals: Vec<(u16, u16)> = Vec::new();
    let mut active_timed = 0usize;
    for block in &column.blocks {
        if block.occurrence.event.status == EventStatus::Cancelled {
            continue;
        }
        active_timed += 1;
        if block.end_minute > block.start_minute {
            busy_intervals.push((block.start_minute, block.end_minute));
        }
    }
    busy_intervals.sort_unstable();

    let mut merged: Vec<(u16, u16)> = Vec::new();
    for (start, end) in busy_intervals {
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }

    let scheduled_minutes: u32 = merged
        .iter()
        .map(|(s, e)| u32::from(e.saturating_sub(*s)))
        .sum();

    let mut free_blocks = Vec::new();
    let mut free_cursor = FOCUS_START_MINUTE;
    for (start, end) in merged {
        if end <= FOCUS_START_MINUTE {
            continue;
        }
        if start >= FOCUS_END_MINUTE {
            break;
        }
        let clamped_start = start.max(FOCUS_START_MINUTE);
        let clamped_end = end.min(FOCUS_END_MINUTE);
        if clamped_start > free_cursor && clamped_start - free_cursor >= MIN_FREE_BLOCK_MINUTES {
            free_blocks.push(MinuteRange {
                start: free_cursor,
                end: clamped_start,
            });
        }
        free_cursor = free_cursor.max(clamped_end);
    }
    if FOCUS_END_MINUTE > free_cursor && FOCUS_END_MINUTE - free_cursor >= MIN_FREE_BLOCK_MINUTES {
        free_blocks.push(MinuteRange {
            start: free_cursor,
            end: FOCUS_END_MINUTE,
        });
    }

    DaySummary {
        event_count: active_all_day + active_timed,
        scheduled_minutes,
        free_blocks,
    }
}

fn minute_of_day(time: NaiveTime) -> u16 {
    let mins = time.hour() * 60 + time.minute();
    u16::try_from(mins)
        .unwrap_or(MINUTES_PER_DAY)
        .min(MINUTES_PER_DAY)
}

fn timed_sort_key(occ: &EventOccurrence) -> (NaiveTime, NaiveTime, &str, &str) {
    match occ.span {
        OccurrenceSpan::Timed { start, end } => (
            start.time(),
            end.time(),
            occ.event.summary.as_str(),
            occ.event.uid.as_str(),
        ),
        OccurrenceSpan::AllDay { .. } => (
            NaiveTime::MIN,
            NaiveTime::MIN,
            occ.event.summary.as_str(),
            occ.event.uid.as_str(),
        ),
    }
}

fn compare_timed_occurrences(a: &EventOccurrence, b: &EventOccurrence) -> std::cmp::Ordering {
    timed_sort_key(a).cmp(&timed_sort_key(b))
}

fn agenda_time_for_day(span: &OccurrenceSpan, date: NaiveDate) -> AgendaTime {
    match span {
        OccurrenceSpan::AllDay { .. } => AgendaTime::AllDay,
        OccurrenceSpan::Timed { start, end } => {
            let starts_today = start.date_naive() == date;
            let ends_today = span.last_day() == date;
            match (starts_today, ends_today) {
                (true, true) => AgendaTime::Range {
                    start: start.time(),
                    end: end.time(),
                },
                (true, false) => AgendaTime::Starts(start.time()),
                (false, true) => AgendaTime::Ends(end.time()),
                (false, false) => AgendaTime::Continues,
            }
        }
    }
}

fn agenda_sort_key(item: &AgendaItem) -> (u8, NaiveTime, &str, &str) {
    let (bucket, time) = match item.time {
        AgendaTime::AllDay => (0, NaiveTime::MIN),
        AgendaTime::Continues => (1, NaiveTime::MIN),
        AgendaTime::Ends(t) => (2, t),
        AgendaTime::Range { start, .. } | AgendaTime::Starts(start) => (3, start),
    };
    (
        bucket,
        time,
        item.occurrence.event.summary.as_str(),
        item.occurrence.event.uid.as_str(),
    )
}
