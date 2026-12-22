//! Atomic JSON persistence for `VALARM` reminder states and compact notification-action targets.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use super::model::{EventUid, OccurrenceKey};
use super::reminders::{ReminderKey, ReminderScheduler, ReminderState};

/// Errors produced when reading or atomically writing `reminders.json`.
#[derive(Debug, thiserror::Error)]
pub enum ReminderStoreError {
    #[error("reminder state I/O error at {path}: {detail}")]
    Io { path: PathBuf, detail: String },
    #[error("reminder state JSON error at {path}: {detail}")]
    Json { path: PathBuf, detail: String },
}

/// Returns `$XDG_STATE_HOME/gds/calendar/reminders.json` (falling back to local data dir).
#[must_use]
pub fn default_reminder_state_path() -> Option<PathBuf> {
    ProjectDirs::from("io.github", "GanDesktop", "gds").map(|dirs| {
        dirs.state_dir()
            .unwrap_or_else(|| dirs.data_local_dir())
            .join("calendar/reminders.json")
    })
}

/// Encodes an [`OccurrenceKey`] into a compact, reversible ASCII token.
#[must_use]
pub fn encode_occurrence_key(key: OccurrenceKey) -> String {
    match key {
        OccurrenceKey::Date(d) => format!("D:{}", d.format("%Y%m%d")),
        OccurrenceKey::Floating(dt) => format!("F:{}", dt.format("%Y%m%dT%H%M%S")),
        OccurrenceKey::Instant(utc) => format!("Z:{}", utc.format("%Y%m%dT%H%M%SZ")),
    }
}

/// Decodes a token produced by [`encode_occurrence_key`].
#[must_use]
pub fn decode_occurrence_key(raw: &str) -> Option<OccurrenceKey> {
    if let Some(rest) = raw.strip_prefix("D:") {
        NaiveDate::parse_from_str(rest, "%Y%m%d")
            .ok()
            .map(OccurrenceKey::Date)
    } else if let Some(rest) = raw.strip_prefix("F:") {
        NaiveDateTime::parse_from_str(rest, "%Y%m%dT%H%M%S")
            .ok()
            .map(OccurrenceKey::Floating)
    } else if let Some(rest) = raw.strip_prefix("Z:") {
        let bare = rest.strip_suffix('Z')?;
        NaiveDateTime::parse_from_str(bare, "%Y%m%dT%H%M%S")
            .ok()
            .map(|dt| OccurrenceKey::Instant(dt.and_utc()))
    } else {
        None
    }
}

#[derive(Serialize, Deserialize)]
struct ReminderActionTarget {
    u: String,
    o: String,
    a: usize,
    m: i64,
}

#[derive(Serialize, Deserialize)]
struct OpenEventTarget {
    u: String,
    o: String,
}

/// Encodes a reminder key and snooze duration (minutes) for a notification button target.
#[must_use]
pub fn encode_reminder_action_target(key: &ReminderKey, snooze_minutes: i64) -> String {
    let payload = ReminderActionTarget {
        u: key.uid.as_str().to_owned(),
        o: encode_occurrence_key(key.occurrence),
        a: key.alarm_index,
        m: snooze_minutes,
    };
    serde_json::to_string(&payload).unwrap_or_default()
}

/// Decodes a target produced by [`encode_reminder_action_target`].
#[must_use]
pub fn decode_reminder_action_target(raw: &str) -> Option<(ReminderKey, i64)> {
    let payload: ReminderActionTarget = serde_json::from_str(raw).ok()?;
    let uid = EventUid::from_str(&payload.u).ok()?;
    let occurrence = decode_occurrence_key(&payload.o)?;
    Some((
        ReminderKey {
            uid,
            occurrence,
            alarm_index: payload.a,
        },
        payload.m,
    ))
}

/// Encodes an event UID and occurrence key for a notification default-action target.
#[must_use]
pub fn encode_open_event_target(uid: &EventUid, occ: OccurrenceKey) -> String {
    let payload = OpenEventTarget {
        u: uid.as_str().to_owned(),
        o: encode_occurrence_key(occ),
    };
    serde_json::to_string(&payload).unwrap_or_default()
}

/// Decodes a target produced by [`encode_open_event_target`].
#[must_use]
pub fn decode_open_event_target(raw: &str) -> Option<(EventUid, OccurrenceKey)> {
    let payload: OpenEventTarget = serde_json::from_str(raw).ok()?;
    let uid = EventUid::from_str(&payload.u).ok()?;
    let occ = decode_occurrence_key(&payload.o)?;
    Some((uid, occ))
}

mod rfc3339_utc {
    use chrono::{DateTime, Utc};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(dt: &DateTime<Utc>, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&dt.to_rfc3339())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<DateTime<Utc>, D::Error> {
        let raw = String::deserialize(deserializer)?;
        DateTime::parse_from_rfc3339(&raw)
            .map(|dt| dt.with_timezone(&Utc))
            .map_err(serde::de::Error::custom)
    }
}

/// Serializable counterpart of [`ReminderState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PersistedReminderState {
    Notified,
    Dismissed,
    Snoozed {
        #[serde(with = "rfc3339_utc")]
        until: DateTime<Utc>,
    },
}

impl From<ReminderState> for PersistedReminderState {
    fn from(state: ReminderState) -> Self {
        match state {
            ReminderState::Notified => Self::Notified,
            ReminderState::Dismissed => Self::Dismissed,
            ReminderState::Snoozed { until } => Self::Snoozed { until },
        }
    }
}

impl From<PersistedReminderState> for ReminderState {
    fn from(state: PersistedReminderState) -> Self {
        match state {
            PersistedReminderState::Notified => Self::Notified,
            PersistedReminderState::Dismissed => Self::Dismissed,
            PersistedReminderState::Snoozed { until } => Self::Snoozed { until },
        }
    }
}

/// One persisted reminder state record with its last-modified wall-clock timestamp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedReminderEntry {
    pub uid: String,
    pub occurrence: String,
    pub alarm_index: usize,
    pub state: PersistedReminderState,
    #[serde(with = "rfc3339_utc")]
    pub updated_at: DateTime<Utc>,
}

/// Persisted snapshot of all known `VALARM` reminder states.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReminderStateStore {
    pub entries: Vec<PersistedReminderEntry>,
}

impl ReminderStateStore {
    /// Loads reminder states from `path`; missing files yield an empty store.
    ///
    /// # Errors
    ///
    /// Returns [`ReminderStoreError::Io`] or [`ReminderStoreError::Json`] on failure.
    pub fn load(path: &Path) -> Result<Self, ReminderStoreError> {
        let raw = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(err) => {
                return Err(ReminderStoreError::Io {
                    path: path.to_path_buf(),
                    detail: err.to_string(),
                });
            }
        };
        serde_json::from_str(&raw).map_err(|err| ReminderStoreError::Json {
            path: path.to_path_buf(),
            detail: err.to_string(),
        })
    }

    /// Atomically writes reminder states to `path` via temp file + `fsync` + rename + dir `fsync`.
    ///
    /// # Errors
    ///
    /// Returns [`ReminderStoreError::Json`] or [`ReminderStoreError::Io`] on failure.
    pub fn save(&self, path: &Path) -> Result<(), ReminderStoreError> {
        let json = serde_json::to_string_pretty(self).map_err(|err| ReminderStoreError::Json {
            path: path.to_path_buf(),
            detail: err.to_string(),
        })?;
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| ReminderStoreError::Io {
                path: parent.to_path_buf(),
                detail: err.to_string(),
            })?;
        }
        let mut tmp =
            tempfile::NamedTempFile::new_in(parent).map_err(|err| ReminderStoreError::Io {
                path: parent.to_path_buf(),
                detail: err.to_string(),
            })?;
        tmp.write_all(json.as_bytes())
            .map_err(|err| ReminderStoreError::Io {
                path: path.to_path_buf(),
                detail: err.to_string(),
            })?;
        tmp.as_file()
            .sync_all()
            .map_err(|err| ReminderStoreError::Io {
                path: path.to_path_buf(),
                detail: err.to_string(),
            })?;
        tmp.persist(path).map_err(|err| ReminderStoreError::Io {
            path: path.to_path_buf(),
            detail: err.error.to_string(),
        })?;
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    }

    /// Captures all states currently held by `scheduler`, stamping `updated_at` to `now`.
    #[must_use]
    pub fn from_scheduler(scheduler: &ReminderScheduler, now: DateTime<Utc>) -> Self {
        let mut entries: Vec<PersistedReminderEntry> = scheduler
            .states()
            .iter()
            .map(|(key, &state)| PersistedReminderEntry {
                uid: key.uid.as_str().to_owned(),
                occurrence: encode_occurrence_key(key.occurrence),
                alarm_index: key.alarm_index,
                state: PersistedReminderState::from(state),
                updated_at: now,
            })
            .collect();
        entries.sort_by(|a, b| {
            (&a.uid, &a.occurrence, a.alarm_index).cmp(&(&b.uid, &b.occurrence, b.alarm_index))
        });
        Self { entries }
    }

    /// Restores every valid persisted entry into `scheduler`.
    pub fn apply_to_scheduler(&self, scheduler: &mut ReminderScheduler) {
        for entry in &self.entries {
            let (Ok(uid), Some(occurrence)) = (
                EventUid::from_str(&entry.uid),
                decode_occurrence_key(&entry.occurrence),
            ) else {
                continue;
            };
            scheduler.restore_state(
                ReminderKey {
                    uid,
                    occurrence,
                    alarm_index: entry.alarm_index,
                },
                ReminderState::from(entry.state),
            );
        }
    }

    /// Synchronizes `self` from `scheduler`, preserving `updated_at` for unchanged entries.
    pub fn sync_from_scheduler(&mut self, scheduler: &ReminderScheduler, now: DateTime<Utc>) {
        let previous = std::mem::take(&mut self.entries);
        let mut prev_map = std::collections::HashMap::with_capacity(previous.len());
        for entry in previous {
            prev_map.insert(
                (entry.uid, entry.occurrence, entry.alarm_index),
                (entry.state, entry.updated_at),
            );
        }
        let mut next: Vec<PersistedReminderEntry> = scheduler
            .states()
            .iter()
            .map(|(key, &raw_state)| {
                let uid = key.uid.as_str().to_owned();
                let occurrence = encode_occurrence_key(key.occurrence);
                let state = PersistedReminderState::from(raw_state);
                let updated_at =
                    match prev_map.get(&(uid.clone(), occurrence.clone(), key.alarm_index)) {
                        Some(&(prev_state, prev_ts)) if prev_state == state => prev_ts,
                        _ => now,
                    };
                PersistedReminderEntry {
                    uid,
                    occurrence,
                    alarm_index: key.alarm_index,
                    state,
                    updated_at,
                }
            })
            .collect();
        next.sort_by(|a, b| {
            (&a.uid, &a.occurrence, a.alarm_index).cmp(&(&b.uid, &b.occurrence, b.alarm_index))
        });
        self.entries = next;
    }

    /// Drops `Notified`/`Dismissed` entries with `updated_at < cutoff` and `Snoozed` entries with
    /// `until < cutoff`. Returns the number of pruned entries.
    pub fn prune_older_than(&mut self, cutoff: DateTime<Utc>) -> usize {
        let before = self.entries.len();
        self.entries.retain(|entry| match entry.state {
            PersistedReminderState::Notified | PersistedReminderState::Dismissed => {
                entry.updated_at >= cutoff
            }
            PersistedReminderState::Snoozed { until } => until >= cutoff,
        });
        before.saturating_sub(self.entries.len())
    }
}

#[cfg(test)]
mod tests {
    use super::super::reminders::ReminderConfig;
    use super::*;
    use chrono::Duration;

    #[test]
    fn occurrence_key_and_compact_targets_roundtrip() {
        let uid = EventUid::from_str("standup:room-1@gds.dev").unwrap();
        let keys = [
            OccurrenceKey::Date(NaiveDate::from_ymd_opt(2026, 12, 21).unwrap()),
            OccurrenceKey::Floating(
                NaiveDate::from_ymd_opt(2026, 12, 21)
                    .unwrap()
                    .and_hms_opt(9, 30, 0)
                    .unwrap(),
            ),
            OccurrenceKey::Instant(
                NaiveDate::from_ymd_opt(2026, 12, 21)
                    .unwrap()
                    .and_hms_opt(14, 45, 30)
                    .unwrap()
                    .and_utc(),
            ),
        ];

        for occ in keys {
            let encoded = encode_occurrence_key(occ);
            assert_eq!(decode_occurrence_key(&encoded), Some(occ));

            let open_target = encode_open_event_target(&uid, occ);
            assert_eq!(
                decode_open_event_target(&open_target),
                Some((uid.clone(), occ))
            );

            let key = ReminderKey {
                uid: uid.clone(),
                occurrence: occ,
                alarm_index: 2,
            };
            let action_target = encode_reminder_action_target(&key, 10);
            assert_eq!(
                decode_reminder_action_target(&action_target),
                Some((key, 10))
            );
        }

        assert_eq!(decode_occurrence_key("X:bad"), None);
        assert_eq!(decode_occurrence_key("Z:20261221T000000"), None);
        assert_eq!(decode_open_event_target("not-json"), None);
        assert_eq!(decode_reminder_action_target("{}"), None);
    }

    #[test]
    fn save_load_restore_and_prune_roundtrip() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("calendar/reminders.json");
        assert!(ReminderStateStore::load(&path).unwrap().entries.is_empty());

        let now = NaiveDate::from_ymd_opt(2026, 12, 21)
            .unwrap()
            .and_hms_opt(10, 0, 0)
            .unwrap()
            .and_utc();
        let k_notified = ReminderKey {
            uid: EventUid::from_str("ev-1@gds").unwrap(),
            occurrence: OccurrenceKey::Instant(now),
            alarm_index: 0,
        };
        let k_dismissed = ReminderKey {
            uid: EventUid::from_str("ev-2@gds").unwrap(),
            occurrence: OccurrenceKey::Date(now.date_naive()),
            alarm_index: 1,
        };
        let k_snoozed = ReminderKey {
            uid: EventUid::from_str("ev-3@gds").unwrap(),
            occurrence: OccurrenceKey::Floating(now.naive_utc()),
            alarm_index: 0,
        };
        let until = now + Duration::minutes(15);

        let mut sched = ReminderScheduler::new(ReminderConfig::default());
        sched.mark_notified(&k_notified);
        sched.dismiss(&k_dismissed);
        sched.snooze(&k_snoozed, until);

        let store = ReminderStateStore::from_scheduler(&sched, now);
        assert_eq!(store.entries.len(), 3);
        store.save(&path).unwrap();

        let loaded = ReminderStateStore::load(&path).unwrap();
        assert_eq!(loaded, store);

        let mut restored = ReminderScheduler::new(ReminderConfig::default());
        loaded.apply_to_scheduler(&mut restored);
        assert_eq!(restored.state(&k_notified), Some(ReminderState::Notified));
        assert_eq!(restored.state(&k_dismissed), Some(ReminderState::Dismissed));
        assert_eq!(
            restored.state(&k_snoozed),
            Some(ReminderState::Snoozed { until })
        );

        let mut prunable = loaded;
        // Cutoff after `now` but before `until`: prunes Notified & Dismissed, keeps Snoozed.
        assert_eq!(prunable.prune_older_than(now + Duration::minutes(1)), 2);
        assert_eq!(prunable.entries.len(), 1);
        assert_eq!(
            prunable.entries[0].state,
            PersistedReminderState::Snoozed { until }
        );
        // Cutoff after `until`: prunes remaining Snoozed entry.
        assert_eq!(prunable.prune_older_than(until + Duration::seconds(1)), 1);
        assert!(prunable.entries.is_empty());
    }
}
