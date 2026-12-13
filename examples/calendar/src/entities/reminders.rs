//! `VALARM` reminder scheduler with dismiss/snooze tracking and suspend/resume clock-jump handling.
//!
//! Evaluates deadlines against wall-clock `DateTime<Utc>` (re-armed on `login1.PrepareForSleep`,
//! `timedate1`, and `CLOCK_REALTIME` jumps — never `CLOCK_MONOTONIC` alone) so suspend/resume
//! fires overdue alarms deterministically.
use super::model::{EventStatus, EventUid, OccurrenceKey};
use super::recurrence::{DateWindow, EventOccurrence};
use chrono::{DateTime, Days, Duration, Utc};
use chrono_tz::Tz;
use std::collections::HashMap;

/// Stable key identifying one `VALARM` firing for one event occurrence.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReminderKey {
    pub uid: EventUid,
    pub occurrence: OccurrenceKey,
    pub alarm_index: usize,
}

impl ReminderKey {
    /// Deterministic freedesktop notification ID (`gds-calendar:<uid>:<occ-utc>:<alarm-idx>`).
    #[must_use]
    pub fn notification_id(&self) -> String {
        let occ = match self.occurrence {
            OccurrenceKey::Date(d) => d.format("%Y%m%d").to_string(),
            OccurrenceKey::Floating(dt) => dt.format("%Y%m%dT%H%M%S").to_string(),
            OccurrenceKey::Instant(utc) => utc.format("%Y%m%dT%H%M%SZ").to_string(),
        };
        format!("gds-calendar:{}:{occ}:{}", self.uid, self.alarm_index)
    }
}

/// Persisted user/delivery state of one [`ReminderKey`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReminderState {
    Notified,
    Dismissed,
    Snoozed { until: DateTime<Utc> },
}

/// One scheduled or due reminder paired with the occurrence it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reminder {
    pub key: ReminderKey,
    pub fire_at: DateTime<Utc>,
    pub occurrence: EventOccurrence,
}

/// Wall-clock diagnostic reported on every [`ReminderScheduler::evaluate`] call so the host can
/// react to suspend/resume (`PrepareForSleep`) or NTP clock steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockCheck {
    FirstRun,
    Steady,
    JumpedForward(Duration),
    JumpedBackward(Duration),
}

/// Tunable horizon and grace parameters for [`ReminderScheduler`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReminderConfig {
    /// How far ahead to report `upcoming` reminders.
    pub lookahead: Duration,
    /// How far into the past an undismissed alarm remains due on first run or steady ticks.
    pub grace_past: Duration,
    /// Forward delta between ticks treated as a system suspend/resume or clock step.
    pub jump_threshold: Duration,
    /// Maximum past catch-up window after a forward clock jump.
    pub max_catchup: Duration,
}

impl Default for ReminderConfig {
    fn default() -> Self {
        Self {
            lookahead: Duration::hours(24),
            grace_past: Duration::hours(2),
            jump_threshold: Duration::minutes(5),
            max_catchup: Duration::hours(24),
        }
    }
}

/// Output of one reminder evaluation tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReminderPlan {
    pub due: Vec<Reminder>,
    pub upcoming: Vec<Reminder>,
    pub next_wakeup: Option<DateTime<Utc>>,
    pub clock: ClockCheck,
}

/// Pure, clock-injected scheduler for `VALARM` reminders.
#[derive(Debug, Clone)]
pub struct ReminderScheduler {
    config: ReminderConfig,
    states: HashMap<ReminderKey, ReminderState>,
    last_eval: Option<DateTime<Utc>>,
}

impl Default for ReminderScheduler {
    fn default() -> Self {
        Self::new(ReminderConfig::default())
    }
}

impl ReminderScheduler {
    #[must_use]
    pub fn new(config: ReminderConfig) -> Self {
        Self {
            config,
            states: HashMap::new(),
            last_eval: None,
        }
    }

    #[must_use]
    pub fn config(&self) -> ReminderConfig {
        self.config
    }

    /// Date window that should be expanded before calling [`Self::evaluate`].
    #[must_use]
    pub fn window(&self, now: DateTime<Utc>, display: Tz) -> DateWindow {
        let today = now.with_timezone(&display).date_naive();
        let lookahead_days =
            u64::try_from(self.config.lookahead.num_days().max(0)).unwrap_or(1) + 2;
        let start = today.checked_sub_days(Days::new(2)).unwrap_or(today);
        let end = today
            .checked_add_days(Days::new(lookahead_days))
            .unwrap_or(today);
        DateWindow::new(start, end)
    }

    /// Computes due and upcoming reminders at `now`, handling forward/backward system clock jumps.
    pub fn evaluate(
        &mut self,
        occurrences: &[EventOccurrence],
        display: Tz,
        now: DateTime<Utc>,
    ) -> ReminderPlan {
        let (clock, due_since) = match self.last_eval {
            None => (ClockCheck::FirstRun, now - self.config.grace_past),
            Some(prev) if now < prev => (
                ClockCheck::JumpedBackward(prev - now),
                now - self.config.grace_past,
            ),
            Some(prev) if now - prev > self.config.jump_threshold => {
                let jump = now - prev;
                let catchup_floor =
                    (now - self.config.max_catchup).max(prev - self.config.grace_past);
                (ClockCheck::JumpedForward(jump), catchup_floor)
            }
            Some(_) => (ClockCheck::Steady, now - self.config.grace_past),
        };
        self.last_eval = Some(now);

        let horizon = now + self.config.lookahead;
        let mut due = Vec::new();
        let mut upcoming = Vec::new();

        for occ in occurrences {
            if occ.event.status == EventStatus::Cancelled {
                continue;
            }
            for (alarm_index, trigger) in occ.event.alarms.iter().enumerate() {
                let key = ReminderKey {
                    uid: occ.event.uid.clone(),
                    occurrence: occ.key,
                    alarm_index,
                };
                let base_fire = trigger.fire_at(&occ.span, display);
                let effective_fire = match self.states.get(&key).copied() {
                    Some(ReminderState::Dismissed) => continue,
                    Some(ReminderState::Notified) => {
                        // If the system clock stepped backwards before the alarm's fire time,
                        // clear Notified so the reminder fires again when that time arrives.
                        if matches!(clock, ClockCheck::JumpedBackward(_)) && base_fire > now {
                            self.states.remove(&key);
                            base_fire
                        } else {
                            continue;
                        }
                    }
                    Some(ReminderState::Snoozed { until }) => until,
                    None => base_fire,
                };

                let reminder = Reminder {
                    key,
                    fire_at: effective_fire,
                    occurrence: occ.clone(),
                };
                if effective_fire <= now && effective_fire >= due_since {
                    due.push(reminder);
                } else if effective_fire > now && effective_fire <= horizon {
                    upcoming.push(reminder);
                }
            }
        }

        due.sort_by(|a, b| reminder_sort_key(a).cmp(&reminder_sort_key(b)));
        upcoming.sort_by(|a, b| reminder_sort_key(a).cmp(&reminder_sort_key(b)));
        let next_wakeup = upcoming.first().map(|r| r.fire_at);

        ReminderPlan {
            due,
            upcoming,
            next_wakeup,
            clock,
        }
    }

    /// Records that a desktop notification was dispatched for `key` so it does not re-fire.
    pub fn mark_notified(&mut self, key: &ReminderKey) {
        self.states.insert(key.clone(), ReminderState::Notified);
    }

    pub fn dismiss(&mut self, key: &ReminderKey) {
        self.states.insert(key.clone(), ReminderState::Dismissed);
    }

    pub fn snooze(&mut self, key: &ReminderKey, until: DateTime<Utc>) {
        self.states
            .insert(key.clone(), ReminderState::Snoozed { until });
    }

    #[must_use]
    pub fn state(&self, key: &ReminderKey) -> Option<ReminderState> {
        self.states.get(key).copied()
    }

    #[must_use]
    pub fn states(&self) -> &HashMap<ReminderKey, ReminderState> {
        &self.states
    }

    pub fn restore_state(&mut self, key: ReminderKey, state: ReminderState) {
        self.states.insert(key, state);
    }
}

fn reminder_sort_key(r: &Reminder) -> (DateTime<Utc>, &str, usize) {
    (r.fire_at, r.key.uid.as_str(), r.key.alarm_index)
}
