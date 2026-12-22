//! 12-month Year Overview grid and daily heat-density aggregation.
use super::layout::WeekStart;
use super::model::{EventStatus, OccurrenceSpan};
use super::recurrence::{DateWindow, EventOccurrence};
use chrono::{Datelike, Days, NaiveDate, Timelike, Weekday};
use std::collections::HashMap;

/// Toggle between the 12-card monthly heatmap grid and the continuous 12-row Big Year wall planner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum YearDisplayMode {
    #[default]
    Heatmap,
    BigYear,
}

/// One cell in a [`BigYearRow`] (weekday-aligned across 37 columns).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigYearCell {
    pub date: Option<NaiveDate>,
    pub is_today: bool,
    pub is_weekend: bool,
    pub event_count: usize,
    pub heat: HeatLevel,
    pub top_summary: Option<String>,
}

/// One calendar month row (`1..=12`) inside a [`BigYearGrid`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigYearRow {
    pub month: u32,
    pub first_day: NaiveDate,
    /// Always 37 weekday-aligned columns (max leading offset 6 + 31 days = 37).
    pub cells: Vec<BigYearCell>,
}

/// Continuous 12-row wall-planner grid aligned by weekday across all 12 months.
#[derive(Debug, Clone, PartialEq)]
pub struct BigYearGrid {
    pub year: i32,
    pub week_start: WeekStart,
    pub rows: Vec<BigYearRow>,
}

impl BigYearGrid {
    /// Builds a 12-row, 37-column weekday-aligned planner grid across `[YYYY-01-01, (YYYY+1)-01-01)`.
    #[must_use]
    pub fn build(
        occurrences: &[EventOccurrence],
        year: i32,
        week_start: WeekStart,
        today: NaiveDate,
    ) -> Self {
        let year_win = YearOverview::window(year);
        let year_last = NaiveDate::from_ymd_opt(year, 12, 31).unwrap_or(year_win.start);

        let mut day_counts: HashMap<NaiveDate, usize> = HashMap::new();
        let mut day_top_summary: HashMap<NaiveDate, String> = HashMap::new();

        for occ in occurrences {
            if occ.event.status == EventStatus::Cancelled || !year_win.overlaps(&occ.span) {
                continue;
            }
            let first = occ.span.first_day().max(year_win.start);
            let last = occ.span.last_day().min(year_last);
            let trimmed_summary = occ.event.summary.trim();
            let mut cur = first;
            while cur <= last {
                *day_counts.entry(cur).or_insert(0) += 1;
                if !trimmed_summary.is_empty() {
                    day_top_summary
                        .entry(cur)
                        .or_insert_with(|| trimmed_summary.to_owned());
                }
                let Some(next) = cur.succ_opt() else {
                    break;
                };
                cur = next;
            }
        }

        let ordered_weekdays = week_start.weekdays();
        let mut rows = Vec::with_capacity(12);
        for month in 1..=12u32 {
            let first_day = NaiveDate::from_ymd_opt(year, month, 1).unwrap_or(year_win.start);
            let offset = usize::try_from(
                (first_day - week_start.start_of_week(first_day))
                    .num_days()
                    .clamp(0, 6),
            )
            .unwrap_or(0);
            let next_first = if month == 12 {
                NaiveDate::from_ymd_opt(year + 1, 1, 1)
            } else {
                NaiveDate::from_ymd_opt(year, month + 1, 1)
            }
            .unwrap_or(first_day);
            let days_in_month =
                usize::try_from((next_first - first_day).num_days().max(0)).unwrap_or(0);

            let mut cells = Vec::with_capacity(37);
            for col in 0..37usize {
                let col_weekend = matches!(ordered_weekdays[col % 7], Weekday::Sat | Weekday::Sun);
                if col >= offset && col < offset + days_in_month {
                    let day_idx = u64::try_from(col - offset).unwrap_or(0);
                    let date = first_day
                        .checked_add_days(Days::new(day_idx))
                        .unwrap_or(first_day);
                    let count = day_counts.get(&date).copied().unwrap_or(0);
                    cells.push(BigYearCell {
                        date: Some(date),
                        is_today: date == today,
                        is_weekend: matches!(date.weekday(), Weekday::Sat | Weekday::Sun),
                        event_count: count,
                        heat: HeatLevel::from_count(count),
                        top_summary: day_top_summary.get(&date).cloned(),
                    });
                } else {
                    cells.push(BigYearCell {
                        date: None,
                        is_today: false,
                        is_weekend: col_weekend,
                        event_count: 0,
                        heat: HeatLevel::Empty,
                        top_summary: None,
                    });
                }
            }
            rows.push(BigYearRow {
                month,
                first_day,
                cells,
            });
        }

        Self {
            year,
            week_start,
            rows,
        }
    }
}

/// Five-level activity heat tier for Year heatmap day cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum HeatLevel {
    #[default]
    Empty,
    Light,
    Moderate,
    Busy,
    Peak,
}

impl HeatLevel {
    #[must_use]
    pub fn from_count(count: usize) -> Self {
        match count {
            0 => Self::Empty,
            1 => Self::Light,
            2 => Self::Moderate,
            3..=4 => Self::Busy,
            _ => Self::Peak,
        }
    }

    /// Stylo CSS class suffix (`heat-empty` .. `heat-peak`) mapped to primary-tint tokens.
    #[must_use]
    pub fn as_css_class(self) -> &'static str {
        match self {
            Self::Empty => "heat-empty",
            Self::Light => "heat-light",
            Self::Moderate => "heat-moderate",
            Self::Busy => "heat-busy",
            Self::Peak => "heat-peak",
        }
    }
}

/// One cell in a [`YearMonth`] 6x7 mini-grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct YearDay {
    pub date: NaiveDate,
    pub in_month: bool,
    pub is_today: bool,
    pub event_count: usize,
    pub heat: HeatLevel,
}

/// One calendar month (`1..=12`) inside a [`YearOverview`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YearMonth {
    /// 1-based month number (`1..=12`).
    pub month: u32,
    pub first_day: NaiveDate,
    /// Always 42 cells (`6 x 7`) aligned to the overview's [`WeekStart`].
    pub days: Vec<YearDay>,
    /// Number of active occurrences touching at least one in-month day.
    pub event_count: usize,
}

/// Annual summary metrics displayed in the Year view header.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct YearSummary {
    pub total_events: usize,
    pub scheduled_minutes: u32,
    pub scheduled_hours: f32,
    /// 1-based busiest month (`1..=12`), or `None` when the year has no events.
    pub busiest_month: Option<u32>,
}

/// Complete 12-month heatmap overview for a single Gregorian year.
#[derive(Debug, Clone, PartialEq)]
pub struct YearOverview {
    pub year: i32,
    pub week_start: WeekStart,
    pub months: Vec<YearMonth>,
    pub summary: YearSummary,
}

impl YearOverview {
    /// Half-open `[YYYY-01-01, (YYYY+1)-01-01)` window covering the full year.
    #[must_use]
    pub fn window(year: i32) -> DateWindow {
        let start = NaiveDate::from_ymd_opt(year, 1, 1).unwrap_or(NaiveDate::MIN);
        let end = NaiveDate::from_ymd_opt(year + 1, 1, 1).unwrap_or(start);
        DateWindow::new(start, end)
    }

    /// Aggregates `occurrences` into 12 `6x7` heatmaps and annual summary statistics.
    #[must_use]
    pub fn build(
        occurrences: &[EventOccurrence],
        year: i32,
        week_start: WeekStart,
        today: NaiveDate,
    ) -> Self {
        let year_win = Self::window(year);
        let year_last = NaiveDate::from_ymd_opt(year, 12, 31).unwrap_or(year_win.start);

        let mut day_counts: HashMap<NaiveDate, usize> = HashMap::new();
        let mut day_intervals: HashMap<NaiveDate, Vec<(u16, u16)>> = HashMap::new();
        let mut month_event_counts = [0usize; 12];
        let mut total_events = 0usize;

        for occ in occurrences {
            if occ.event.status == EventStatus::Cancelled || !year_win.overlaps(&occ.span) {
                continue;
            }
            total_events += 1;

            let first = occ.span.first_day().max(year_win.start);
            let last = occ.span.last_day().min(year_last);
            let mut touched_months = [false; 12];

            let mut cur = first;
            while cur <= last {
                *day_counts.entry(cur).or_insert(0) += 1;
                let month_idx = usize::try_from(cur.month().saturating_sub(1)).unwrap_or(0);
                if month_idx < 12 {
                    touched_months[month_idx] = true;
                }
                if let OccurrenceSpan::Timed { start, end } = occ.span {
                    let s_min = if start.date_naive() < cur {
                        0
                    } else {
                        u16::try_from(start.hour() * 60 + start.minute()).unwrap_or(0)
                    };
                    let e_min = if occ.span.last_day() > cur || end.date_naive() > cur {
                        1440
                    } else {
                        u16::try_from(end.hour() * 60 + end.minute()).unwrap_or(1440)
                    };
                    if e_min > s_min {
                        day_intervals.entry(cur).or_default().push((s_min, e_min));
                    }
                }
                let Some(next) = cur.succ_opt() else {
                    break;
                };
                cur = next;
            }

            for (idx, touched) in touched_months.iter().enumerate() {
                if *touched {
                    month_event_counts[idx] += 1;
                }
            }
        }

        let mut scheduled_minutes = 0u32;
        for mut intervals in day_intervals.into_values() {
            intervals.sort_unstable();
            let mut merged: Vec<(u16, u16)> = Vec::new();
            for (s, e) in intervals {
                if let Some(last) = merged.last_mut()
                    && s <= last.1
                {
                    last.1 = last.1.max(e);
                } else {
                    merged.push((s, e));
                }
            }
            for (s, e) in merged {
                scheduled_minutes =
                    scheduled_minutes.saturating_add(u32::from(e.saturating_sub(s)));
            }
        }

        let mut months = Vec::with_capacity(12);
        for month_num in 1..=12u32 {
            let first_day = NaiveDate::from_ymd_opt(year, month_num, 1).unwrap_or(year_win.start);
            let grid_start = week_start.start_of_week(first_day);
            let mut days = Vec::with_capacity(42);
            for offset in 0..42u64 {
                let date = grid_start
                    .checked_add_days(Days::new(offset))
                    .unwrap_or(grid_start);
                let in_month = date.year() == year && date.month() == month_num;
                let count = if in_month {
                    day_counts.get(&date).copied().unwrap_or(0)
                } else {
                    0
                };
                days.push(YearDay {
                    date,
                    in_month,
                    is_today: date == today,
                    event_count: count,
                    heat: HeatLevel::from_count(count),
                });
            }
            let idx = usize::try_from(month_num - 1).unwrap_or(0);
            months.push(YearMonth {
                month: month_num,
                first_day,
                days,
                event_count: month_event_counts[idx],
            });
        }

        let busiest_month = month_event_counts
            .iter()
            .enumerate()
            .filter(|(_, count)| **count > 0)
            .max_by(|(idx_a, count_a), (idx_b, count_b)| {
                count_a.cmp(count_b).then(idx_b.cmp(idx_a))
            })
            .and_then(|(idx, _)| u32::try_from(idx + 1).ok());

        let scheduled_hours = (scheduled_minutes as f32) / 60.0;
        Self {
            year,
            week_start,
            months,
            summary: YearSummary {
                total_events,
                scheduled_minutes,
                scheduled_hours,
                busiest_month,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::{CalendarEvent, CalendarId, EventTiming, EventUid};
    use super::*;
    use std::sync::Arc;

    fn all_day_occ(
        uid: &str,
        summary: &str,
        date: NaiveDate,
        status: EventStatus,
    ) -> EventOccurrence {
        let timing = EventTiming::AllDay {
            start: date,
            end_exclusive: date.succ_opt().unwrap(),
        };
        let mut event = CalendarEvent::new(
            uid.parse::<EventUid>().unwrap(),
            CalendarId::slugify("work"),
            summary,
            timing,
        );
        event.status = status;
        EventOccurrence {
            key: event.timing.key(),
            span: OccurrenceSpan::AllDay {
                start: date,
                end_exclusive: date.succ_opt().unwrap(),
            },
            event: Arc::new(event),
        }
    }

    #[test]
    fn big_year_grid_aligns_12_months_to_37_weekday_columns() {
        let day = NaiveDate::from_ymd_opt(2026, 2, 14).unwrap();
        let occs = vec![
            all_day_occ("cancelled", "Skip Me", day, EventStatus::Cancelled),
            all_day_occ("first", "Design Review", day, EventStatus::Confirmed),
            all_day_occ("second", "Release Sync", day, EventStatus::Confirmed),
        ];

        for year in [2026, 2028] {
            let expected_feb = if year == 2028 { 29 } else { 28 };
            for ws in [WeekStart::Monday, WeekStart::Sunday] {
                let grid = BigYearGrid::build(&occs, year, ws, day);
                assert_eq!(grid.rows.len(), 12);
                for row in &grid.rows {
                    assert_eq!(row.cells.len(), 37);
                    let valid: Vec<_> = row.cells.iter().filter(|c| c.date.is_some()).collect();
                    if row.month == 2 {
                        assert_eq!(valid.len(), expected_feb);
                    } else if row.month == 12 {
                        assert_eq!(valid.len(), 31);
                    }
                    let first_pos = row
                        .cells
                        .iter()
                        .position(|c| c.date == Some(row.first_day))
                        .unwrap();
                    assert_eq!(first_pos, ws.column(row.first_day.weekday()));
                }
            }
        }

        let grid = BigYearGrid::build(&occs, 2026, WeekStart::Monday, day);
        let feb = &grid.rows[1];
        let cell = feb.cells.iter().find(|c| c.date == Some(day)).unwrap();
        assert!(cell.is_today);
        assert!(cell.is_weekend);
        assert_eq!(cell.event_count, 2);
        assert_eq!(cell.heat, HeatLevel::Moderate);
        assert_eq!(cell.top_summary.as_deref(), Some("Design Review"));
    }
}
