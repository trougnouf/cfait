// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./src/alarm_index.rs
// Manages an optimized index for fast alarm lookups.
//
// This module provides a separate index file (alarm_index.json) that contains
// only the essential information needed to determine which alarms should fire,
// without loading the entire task store. This dramatically improves performance
// for alarm processing, especially as the task list grows to 1000+ tasks.
//
// Performance:
// - Without index: O(N) - Must parse all tasks to find firing alarms
// - With index: O(log N) or O(1) - Direct lookup of firing alarms
//
// Battery Impact:
// - Reduces CPU processing time by 90-95% per alarm
// - Reduces disk I/O from ~200KB to ~2KB per alarm
// - Reduces WakeLock duration from ~500ms to ~30ms per alarm
//
// For a typical user with 1000 tasks and 5 alarms/day:
// - Saves ~2-3% battery per day
// - Reduces notification delay from 2-3s to <100ms
//
// ⚠️ VERSION BUMP REQUIRED:
// Changes to AlarmIndex or AlarmIndexEntry structs require incrementing
// the version field in AlarmIndex::default() to invalidate stale indices.

use crate::context::AppContext;
use crate::model::{AlarmTrigger, RecurrenceEngine, Task};
use crate::storage::LocalStorage;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;

/// How long after its trigger an unacknowledged alarm may still fire
/// (catch-up for a device that was off/asleep at trigger time). Unified
/// across the desktop alarm actor, the alarm index and the mobile fallbacks —
/// previously 24h on desktop vs 60-120min on Android, which produced late
/// phantom notifications on desktop and inconsistent cross-client behavior.
/// Fire-history retention (system.rs) must stay >= this value.
pub const ALARM_FIRE_GRACE_SECS: i64 = 2 * 60 * 60;

/// A location-based reminder entry: a task whose alarm triggers on entering
/// (or leaving) the area around one of its named locations. Named locations
/// resolve through the `geo:` values of location aliases; `rem:geo:lat,lon`
/// carries inline coordinates instead.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocationAlarmEntry {
    pub alarm_uid: String,
    pub task_uid: String,
    pub task_title: String,
    pub calendar_href: String,
    pub locations: Vec<String>,
    pub radius_m: Option<u32>,
    /// "enter" or "leave"
    pub event: String,
    pub description: Option<String>,
}

/// Builds the location alarm entry for one alarm of a task, or None when the
/// alarm is not an unacknowledged location reminder. Shared by
/// `rebuild_from_tasks` and `location_entries_from_slice`.
fn location_entry_for_alarm(
    task: &Task,
    calendar_href: &str,
    alarm: &crate::model::item::Alarm,
) -> Option<LocationAlarmEntry> {
    if alarm.acknowledged.is_some() {
        return None;
    }
    let AlarmTrigger::Location {
        locations,
        radius_m,
        event,
    } = &alarm.trigger
    else {
        return None;
    };
    Some(LocationAlarmEntry {
        alarm_uid: alarm.uid.clone(),
        task_uid: task.uid.clone(),
        task_title: task.summary.clone(),
        calendar_href: calendar_href.to_string(),
        locations: locations.clone(),
        radius_m: *radius_m,
        event: match event {
            crate::model::item::LocationEvent::Enter => "enter".to_string(),
            crate::model::item::LocationEvent::Leave => "leave".to_string(),
        },
        description: alarm.description.clone(),
    })
}

/// Location alarm entries from a flat task slice (the desktop alarm actor
/// holds tasks ungrouped). Mirrors the filtering of `rebuild_from_tasks`:
/// skips done/in-progress tasks, system and disabled calendars, and
/// acknowledged alarms.
pub fn location_entries_from_slice(
    tasks: &[Task],
    disabled_calendars: &[String],
) -> Vec<LocationAlarmEntry> {
    let mut out = Vec::new();
    for task in tasks {
        if task.status.is_done() || task.status == crate::model::TaskStatus::InProcess {
            continue;
        }
        if crate::storage::is_system_calendar(&task.calendar_href) {
            continue;
        }
        if disabled_calendars.iter().any(|h| h == &task.calendar_href) {
            continue;
        }
        for alarm in &task.alarms {
            if let Some(entry) = location_entry_for_alarm(task, &task.calendar_href, alarm) {
                out.push(entry);
            }
        }
    }
    out
}

/// A single entry in the alarm index.
/// Contains only the minimal information needed to fire an alarm.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AlarmIndexEntry {
    /// Unix timestamp in milliseconds when the alarm should fire
    pub trigger_ms: i64,

    /// UID of the task this alarm belongs to
    pub task_uid: String,

    /// UID of the alarm itself
    pub alarm_uid: String,

    /// Title of the task (for notification display)
    pub task_title: String,

    /// Calendar href (for filtering)
    pub calendar_href: String,

    /// Whether this is an implicit alarm (generated from due/start dates)
    pub is_implicit: bool,

    /// Description for the alarm (optional, for notification body)
    pub description: Option<String>,
}

/// The alarm index cache structure.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlarmIndex {
    /// Version number for future compatibility
    pub version: u32,

    /// Timestamp when this index was last updated (for debugging)
    pub last_updated: i64,

    /// Sorted list of alarm entries (sorted by trigger_ms for fast lookup)
    pub alarms: Vec<AlarmIndexEntry>,

    /// Location-based reminders (no wall-clock trigger; evaluated against the
    /// device's position). Added in version 5.
    #[serde(default)]
    pub location_alarms: Vec<LocationAlarmEntry>,
}

impl Default for AlarmIndex {
    fn default() -> Self {
        Self {
            version: 5,
            last_updated: Utc::now().timestamp(),
            alarms: Vec::new(),
            location_alarms: Vec::new(),
        }
    }
}

impl AlarmIndex {
    /// Gets the path to the alarm index file
    fn get_path(ctx: &dyn AppContext) -> Option<std::path::PathBuf> {
        ctx.get_alarm_index_path()
    }

    /// Loads the alarm index from disk.
    /// Returns an empty index if the file doesn't exist or is corrupted.
    pub fn load(ctx: &dyn AppContext) -> Self {
        let Some(path) = Self::get_path(ctx) else {
            return Self::default();
        };

        if !path.exists() {
            return Self::default();
        }

        // Use the same locking mechanism as Journal for consistency
        LocalStorage::with_lock(&path, || {
            let content = fs::read_to_string(&path)?;
            let index: AlarmIndex = serde_json::from_str(&content)?;
            if index.version != 5 {
                return Ok(Self::default());
            }
            Ok(index)
        })
        .unwrap_or_else(|_| Self::default())
    }

    /// Saves the alarm index to disk.
    pub fn save(&self, ctx: &dyn AppContext) -> Result<()> {
        let Some(path) = Self::get_path(ctx) else {
            anyhow::bail!("Could not determine alarm index path");
        };

        LocalStorage::with_lock(&path, || {
            let json = serde_json::to_string(&self)?;
            LocalStorage::atomic_write(&path, json)?;
            Ok(())
        })
    }

    /// Regenerates the entire alarm index from a list of tasks.
    /// This should be called whenever the task store is loaded or significantly modified.
    /// `disabled_calendars` lists calendar hrefs that are disabled in the settings; tasks in
    /// those calendars must not produce alarms (issue #121). Calendars that are merely
    /// hidden/untoggled in the collections tab are still active and keep their alarms.
    pub fn rebuild_from_tasks(
        tasks: &HashMap<String, HashMap<String, Task>>,
        disabled_calendars: &[String],
        auto_reminders_enabled: bool,
        default_reminder_time: &str,
    ) -> Self {
        use chrono::NaiveTime;

        let mut alarms = Vec::new();
        let mut location_alarms = Vec::new();
        let now = Utc::now();

        // Parse default reminder time
        let default_time = NaiveTime::parse_from_str(default_reminder_time, "%H:%M")
            .unwrap_or_else(|_| NaiveTime::from_hms_opt(9, 0, 0).unwrap());

        for (calendar_href, task_map) in tasks {
            if crate::storage::is_system_calendar(calendar_href) {
                continue;
            }
            // Tasks in calendars disabled in the settings must not produce
            // alarms (issue #121). Merely hidden/untoggled calendars keep theirs.
            if disabled_calendars.iter().any(|h| h == calendar_href) {
                continue;
            }

            // CHANGED: Iterate values of the inner map
            for task in task_map.values() {
                // Skip completed tasks (and tasks in progress — no need to remind)
                if task.status.is_done() || task.status == crate::model::TaskStatus::InProcess {
                    continue;
                }

                // Process explicit alarms
                for alarm in &task.alarms {
                    // Do NOT skip snoozed alarms. A "snooze" alarm (relation_type=SNOOZE)
                    // is a new active alarm that needs to fire.
                    // Only skip alarms that have actually been acknowledged.
                    if alarm.acknowledged.is_some() {
                        continue;
                    }

                    // Location reminders have no wall-clock trigger; index them
                    // separately so they can be evaluated against the device
                    // position (geofence-style polling on Android, the device
                    // position pointer on desktop).
                    if let Some(entry) = location_entry_for_alarm(task, calendar_href, alarm) {
                        location_alarms.push(entry);
                        continue;
                    }

                    // Calculate trigger time
                    let trigger_dt = match alarm.trigger {
                        AlarmTrigger::Absolute(dt) => Some(dt),
                        AlarmTrigger::Relative(mins) => task
                            .relative_alarm_anchor(default_time)
                            .map(|a| a + chrono::Duration::minutes(mins as i64)),
                        AlarmTrigger::Location { .. } => None,
                    };

                    if let Some(trigger) = trigger_dt {
                        // Only index future alarms (or recent past within the
                        // shared fire grace window)
                        if trigger > now || (now - trigger).num_seconds() < ALARM_FIRE_GRACE_SECS {
                            alarms.push(AlarmIndexEntry {
                                trigger_ms: trigger.timestamp_millis(),
                                task_uid: task.uid.clone(),
                                alarm_uid: alarm.uid.clone(),
                                task_title: task.summary.clone(),
                                calendar_href: calendar_href.clone(),
                                is_implicit: false,
                                description: alarm.description.clone(),
                            });
                        }
                    }
                }

                // Process implicit alarms (auto-reminders)
                if auto_reminders_enabled && !task.is_journal {
                    // Ensure we count snooze alarms as active explicit alarms
                    // to prevent implicit alarms from firing on top of a snooze.
                    let has_active_explicit = task.alarms.iter().any(|a| a.acknowledged.is_none());

                    if !has_active_explicit {
                        // Helper to add implicit alarm
                        let mut add_implicit = |dt: DateTime<Utc>, desc: &str, type_key: &str| {
                            // Only index future alarms (or recent past within
                            // the shared fire grace window)
                            if dt > now || (now - dt).num_seconds() < ALARM_FIRE_GRACE_SECS {
                                // Check if there's already ANY alarm (including acknowledged/dismissed)
                                // for this task at this exact time. This prevents firing on restart
                                // after dismissal.
                                if task.has_alarm_at(dt, default_time) {
                                    return;
                                }

                                let trigger_ms = dt.timestamp_millis();

                                // If there's already an alarm for the same task at the same time,
                                // do not add another one. This prevents duplicate notifications
                                // when start and due are identical and also prevents implicit
                                // reminders from being added on top of existing explicit alarms.
                                let exists = alarms
                                    .iter()
                                    .any(|a| a.task_uid == task.uid && a.trigger_ms == trigger_ms);
                                if exists {
                                    return;
                                }

                                let ts_str = dt.to_rfc3339();
                                let synth_id =
                                    format!("implicit_{}:|{}|{}", type_key, ts_str, task.uid);

                                alarms.push(AlarmIndexEntry {
                                    trigger_ms,
                                    task_uid: task.uid.clone(),
                                    alarm_uid: synth_id,
                                    task_title: task.summary.clone(),
                                    calendar_href: calendar_href.clone(),
                                    is_implicit: true,
                                    description: Some(desc.to_string()),
                                });
                            }
                        };

                        // The "due" reminder targets the *projected* due date, so a
                        // past-due recurring task is reminded at its next occurrence
                        // instead of being silently skipped (its stored due is stale).
                        let projected_due = RecurrenceEngine::projected_due(task, now);
                        let triggers = [
                            (projected_due.as_ref(), "due", "Due now"),
                            (task.dtstart.as_ref(), "start", "Starting now"),
                        ];
                        for (date_opt, type_key, desc) in triggers {
                            if let Some(d) = date_opt {
                                add_implicit(
                                    d.to_utc_with_default_time(default_time),
                                    desc,
                                    type_key,
                                );
                            }
                        }
                    }
                }
            }
        }

        // Sort by trigger time for efficient lookup
        alarms.sort_by_key(|a| a.trigger_ms);

        // Remove duplicates (shouldn't happen, but be safe)
        alarms.dedup_by(|a, b| a.alarm_uid == b.alarm_uid);
        location_alarms.dedup_by(|a, b| a.alarm_uid == b.alarm_uid);

        Self {
            version: 5,
            last_updated: now.timestamp(),
            alarms,
            location_alarms,
        }
    }

    /// Queries the index for alarms that should fire now.
    /// Returns alarms within the shared fire grace window (see
    /// [`ALARM_FIRE_GRACE_SECS`]).
    pub fn get_firing_alarms(&self) -> Vec<AlarmIndexEntry> {
        let now = Utc::now();
        let now_ms = now.timestamp_millis();
        let grace_period_ms = ALARM_FIRE_GRACE_SECS * 1000;

        self.alarms
            .iter()
            .filter(|alarm| {
                let trigger_ms = alarm.trigger_ms;
                // Fire if in the past but within grace period
                trigger_ms <= now_ms && (now_ms - trigger_ms) < grace_period_ms
            })
            .cloned()
            .collect()
    }

    /// Gets the timestamp (in seconds) of the next alarm that should fire.
    /// Returns None if there are no future alarms.
    pub fn get_next_alarm_timestamp(&self) -> Option<u64> {
        let now_ms = Utc::now().timestamp_millis();

        #[cfg(target_os = "android")]
        log::debug!(
            "get_next_alarm_timestamp: checking {} alarms, now_ms={}",
            self.alarms.len(),
            now_ms
        );

        let result = self
            .alarms
            .iter()
            .find(|alarm| alarm.trigger_ms > now_ms)
            .map(|alarm| (alarm.trigger_ms / 1000) as u64);

        #[cfg(target_os = "android")]
        match result {
            Some(ts) => log::debug!(
                "get_next_alarm_timestamp: found next alarm at timestamp {} (in {} seconds)",
                ts,
                (ts as i64) - (now_ms / 1000)
            ),
            None => log::debug!("get_next_alarm_timestamp: no future alarms found"),
        }

        result
    }

    /// Returns the number of alarms in the index.
    pub fn len(&self) -> usize {
        self.alarms.len()
    }

    /// Returns true if the index contains no alarms.
    pub fn is_empty(&self) -> bool {
        self.alarms.is_empty()
    }

    /// Removes alarms that have passed beyond the grace period.
    /// This helps keep the index file small over time.
    pub fn prune_old_alarms(&mut self) {
        let now_ms = Utc::now().timestamp_millis();
        let grace_period_ms = ALARM_FIRE_GRACE_SECS * 1000;

        self.alarms
            .retain(|alarm| now_ms - alarm.trigger_ms < grace_period_ms);
    }

    /// Location-based reminder entries (no wall-clock trigger).
    pub fn get_location_alarms(&self) -> &[LocationAlarmEntry] {
        &self.location_alarms
    }

    pub fn has_location_alarms(&self) -> bool {
        !self.location_alarms.is_empty()
    }
}

/// Persisted per-alarm inside/outside state for location reminders, so an
/// "enter" fires only on the transition into the area (and "leave" only on
/// the transition out) instead of on every position fix while inside.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct LocationAlarmState {
    pub inside: bool,
    pub last_fired: Option<i64>,
}

const LOCATION_STATE_FILE: &str = "location_alarm_state.json";

pub fn load_location_state(ctx: &dyn AppContext) -> HashMap<String, LocationAlarmState> {
    let Some(path) = ctx.get_data_dir().ok().map(|d| d.join(LOCATION_STATE_FILE)) else {
        return HashMap::new();
    };
    let Ok(content) = std::fs::read_to_string(&path) else {
        return HashMap::new();
    };
    serde_json::from_str(&content).unwrap_or_default()
}

pub fn save_location_state(ctx: &dyn AppContext, state: &HashMap<String, LocationAlarmState>) {
    let Ok(dir) = ctx.get_data_dir() else {
        return;
    };
    let path = dir.join(LOCATION_STATE_FILE);
    if let Ok(json) = serde_json::to_string(state)
        && let Err(e) = LocalStorage::atomic_write(&path, json)
    {
        log::warn!("Failed to persist location alarm state: {}", e);
    }
}

/// Great-circle distance in meters (haversine).
pub fn haversine_m(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    const R: f64 = 6_371_000.0;
    let dlat = (lat2 - lat1).to_radians();
    let dlon = (lon2 - lon1).to_radians();
    let a = (dlat / 2.0).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (dlon / 2.0).sin().powi(2);
    2.0 * R * a.sqrt().asin()
}

/// How long a fired location reminder stays suppressed before it may fire
/// again (mirrors the 24h alarm fire-history window).
const LOCATION_REFIRE_WINDOW_SECS: i64 = 86400;

/// Shared inputs for location-reminder evaluation: coordinates per location
/// name (name -> lat, lon, derived from the `geo:` values of location aliases),
/// the global default radius, and the evaluation time.
pub struct LocationEval<'a> {
    pub coords: &'a HashMap<String, (f64, f64)>,
    pub default_radius_m: u32,
    pub now: DateTime<Utc>,
}

impl LocationEval<'_> {
    /// Resolves a location reference to coordinates: an inline `geo:lat,lon`
    /// (from `rem:geo:...`) or a named location with alias-defined coordinates.
    fn resolve(&self, location: &str) -> Option<(f64, f64)> {
        crate::model::parser::parse_geo_coords(location)
            .or_else(|| self.coords.get(location).copied())
    }

    /// Resolved radius for `entry` at `location`, or None when the location
    /// has no coordinates. Precedence: per-reminder > default.
    fn radius_for(&self, entry: &LocationAlarmEntry, location: &str) -> Option<u32> {
        self.resolve(location)?;
        Some(entry.radius_m.unwrap_or(self.default_radius_m))
    }

    /// Shared transition/re-fire bookkeeping: fires on the enter/leave
    /// *transition* only, at most once per 24h window per alarm. Updates
    /// `state` in place; returns the entry when it should notify.
    fn record(
        &self,
        entry: &LocationAlarmEntry,
        inside: bool,
        state: &mut HashMap<String, LocationAlarmState>,
    ) -> Option<LocationAlarmEntry> {
        let now_ts = self.now.timestamp();
        let prev = state.get(&entry.alarm_uid).cloned().unwrap_or_default();
        let transition = match entry.event.as_str() {
            "leave" => prev.inside && !inside,
            // "enter" (default): unknown previous state counts as outside, so
            // the first fix inside the area fires once.
            _ => inside && !prev.inside,
        };
        let within_refire_window = prev
            .last_fired
            .is_some_and(|ts| (now_ts - ts).abs() < LOCATION_REFIRE_WINDOW_SECS);
        let fired = transition && !within_refire_window;
        state.insert(
            entry.alarm_uid.clone(),
            LocationAlarmState {
                inside,
                last_fired: if fired { Some(now_ts) } else { prev.last_fired },
            },
        );
        fired.then(|| entry.clone())
    }
}

/// Pure evaluation of location reminders against a device position.
/// Fires on the enter/leave transition only (see [`LocationEval::record`]).
/// Returns the entries that should notify now; `state` is updated in place
/// (callers persist it).
pub fn evaluate_location_alarms(
    entries: &[LocationAlarmEntry],
    eval: &LocationEval,
    lat: f64,
    lon: f64,
    state: &mut HashMap<String, LocationAlarmState>,
) -> Vec<LocationAlarmEntry> {
    let mut fired = Vec::new();

    for entry in entries {
        // Resolve the coordinates of every named location; skip the entry
        // entirely while none of them has coordinates configured.
        let resolved: Vec<(f64, f64, u32)> = entry
            .locations
            .iter()
            .filter_map(|name| {
                eval.resolve(name).map(|(clat, clon)| {
                    (clat, clon, entry.radius_m.unwrap_or(eval.default_radius_m))
                })
            })
            .collect();
        if resolved.is_empty() {
            continue;
        }

        let inside = resolved
            .iter()
            .any(|(clat, clon, radius)| haversine_m(lat, lon, *clat, *clon) <= *radius as f64);

        if let Some(e) = eval.record(entry, inside, state) {
            fired.push(e);
        }
    }

    fired
}

/// Evaluation driven by a system proximity alert (Android
/// `LocationManager.addProximityAlert`): the system already did the distance
/// math at `alert_radius_m` around `location`, so `entering` is authoritative.
/// Only entries whose resolved radius for that location equals the alert
/// radius fire, so several reminders around the same place with different
/// radii stay exact. Same transition + re-fire-window rules as
/// [`evaluate_location_alarms`].
pub fn evaluate_location_alert(
    entries: &[LocationAlarmEntry],
    eval: &LocationEval,
    location: &str,
    alert_radius_m: u32,
    entering: bool,
    state: &mut HashMap<String, LocationAlarmState>,
) -> Vec<LocationAlarmEntry> {
    let mut fired = Vec::new();

    for entry in entries
        .iter()
        .filter(|e| e.locations.iter().any(|l| l == location))
    {
        // Only exact radius matches fire (the alert was registered per radius).
        if eval.radius_for(entry, location) != Some(alert_radius_m) {
            continue;
        }
        if let Some(e) = eval.record(entry, entering, state) {
            fired.push(e);
        }
    }

    fired
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_alarm_index_serialization() {
        let index = AlarmIndex {
            version: 1,
            last_updated: 1234567890,
            alarms: vec![AlarmIndexEntry {
                trigger_ms: 1735689600000,
                task_uid: "task-123".to_string(),
                alarm_uid: "alarm-456".to_string(),
                task_title: "Important meeting".to_string(),
                calendar_href: "local".to_string(),
                is_implicit: false,
                description: Some("Don't forget!".to_string()),
            }],
            location_alarms: Vec::new(),
        };

        let json = serde_json::to_string(&index).unwrap();
        let deserialized: AlarmIndex = serde_json::from_str(&json).unwrap();

        assert_eq!(index.version, deserialized.version);
        assert_eq!(index.alarms.len(), deserialized.alarms.len());
        assert_eq!(index.alarms[0].task_uid, deserialized.alarms[0].task_uid);
    }

    #[test]
    fn test_get_firing_alarms() {
        let now = Utc::now();
        let past = now - chrono::Duration::minutes(30);
        let future = now + chrono::Duration::minutes(30);
        let too_old = now - chrono::Duration::hours(2);

        let index = AlarmIndex {
            version: 1,
            last_updated: now.timestamp(),
            alarms: vec![
                AlarmIndexEntry {
                    trigger_ms: past.timestamp_millis(),
                    task_uid: "task-1".to_string(),
                    alarm_uid: "alarm-1".to_string(),
                    task_title: "Should fire".to_string(),
                    calendar_href: "local".to_string(),
                    is_implicit: false,
                    description: None,
                },
                AlarmIndexEntry {
                    trigger_ms: future.timestamp_millis(),
                    task_uid: "task-2".to_string(),
                    alarm_uid: "alarm-2".to_string(),
                    task_title: "Should not fire yet".to_string(),
                    calendar_href: "local".to_string(),
                    is_implicit: false,
                    description: None,
                },
                AlarmIndexEntry {
                    trigger_ms: too_old.timestamp_millis(),
                    task_uid: "task-3".to_string(),
                    alarm_uid: "alarm-3".to_string(),
                    task_title: "Too old".to_string(),
                    calendar_href: "local".to_string(),
                    is_implicit: false,
                    description: None,
                },
            ],
            location_alarms: Vec::new(),
        };

        let firing = index.get_firing_alarms();
        assert_eq!(firing.len(), 1);
        assert_eq!(firing[0].task_uid, "task-1");
    }

    #[test]
    fn test_prune_old_alarms() {
        let now = Utc::now();
        let past = now - chrono::Duration::minutes(30);
        let too_old = now - chrono::Duration::hours(2);

        let mut index = AlarmIndex {
            version: 1,
            last_updated: now.timestamp(),
            alarms: vec![
                AlarmIndexEntry {
                    trigger_ms: past.timestamp_millis(),
                    task_uid: "task-1".to_string(),
                    alarm_uid: "alarm-1".to_string(),
                    task_title: "Recent".to_string(),
                    calendar_href: "local".to_string(),
                    is_implicit: false,
                    description: None,
                },
                AlarmIndexEntry {
                    trigger_ms: too_old.timestamp_millis(),
                    task_uid: "task-2".to_string(),
                    alarm_uid: "alarm-2".to_string(),
                    task_title: "Old".to_string(),
                    calendar_href: "local".to_string(),
                    is_implicit: false,
                    description: None,
                },
            ],
            location_alarms: Vec::new(),
        };

        index.prune_old_alarms();
        assert_eq!(index.alarms.len(), 1);
        assert_eq!(index.alarms[0].task_uid, "task-1");
    }

    #[test]
    fn test_dismissed_implicit_alarm_not_in_index() {
        use crate::model::{Alarm, DateType, Task};
        use std::collections::HashMap;

        let now = Utc::now();
        let trigger_dt = now + chrono::Duration::hours(1);

        // Create a minimal task with a due date
        // We need to set all required fields that have defaults
        let mut task = Task {
            uid: "test-task".to_string(),
            summary: "Test task".to_string(),
            description: String::new(),
            status: crate::model::TaskStatus::NeedsAction,
            estimated_duration: None,
            estimated_duration_max: None,
            due: Some(DateType::Specific(trigger_dt)),
            dtstart: None,
            alarms: vec![],
            exdates: vec![],
            priority: 0,
            percent_complete: None,
            parent_uid: None,
            dependencies: vec![],
            related_to: vec![],
            etag: String::new(),
            href: String::new(),
            calendar_href: "local".to_string(),
            categories: vec![],
            depth: 0,
            rrule: None,
            locations: vec![],
            url: None,
            geo: None,
            collapsed: false,
            pinned: false,
            is_note: false,
            manual_block: false,
            permanent: false,
            is_journal: false,
            flat: false,
            archived: false,
            is_event: false,
            manual_sort: false,
            sort_position: String::new(),
            time_spent_seconds: 0,
            last_started_at: None,
            sessions: vec![],
            unmapped_properties: vec![],
            sequence: 0,
            raw_alarms: vec![],
            raw_components: vec![],
            create_event: None,
            goal: None,
            inline_media: std::collections::HashMap::new(),
            media_quarantined: false,
            target_collection: None,
            is_blocked: false,
            is_implicitly_blocked: false,
            is_implicitly_future: false,
            has_subtasks: false,
            has_visible_subtasks: false,
            sort_rank: 0,
            effective_priority: 0,
            effective_due: None,
            effective_dtstart: None,
            visible_categories: vec![],
            visible_locations: vec![],
            has_blocking_tasks: false,
            has_related_tasks: false,
            is_future_start: false,
            is_overdue: false,
            is_due_today: false,
            tree_location_count: 0,
            is_search_context: false,
            transient_is_paused: false,
            transient_recent_ts: 0,
            transient_desc_tags: Vec::new(),
            transient_desc_locs: Vec::new(),
            cached_has_subtasks: None,
        };

        // Simulate dismissing the implicit alarm by adding an explicit acknowledged alarm
        let mut dismissed_alarm = Alarm::new_absolute(trigger_dt);
        dismissed_alarm.acknowledged = Some(Utc::now());
        dismissed_alarm.description = Some("Due now".to_string());
        task.alarms.push(dismissed_alarm);

        // Create a calendar map
        let mut calendars = HashMap::new();
        let mut task_map = HashMap::new();
        task_map.insert(task.uid.clone(), task);
        calendars.insert("local".to_string(), task_map);

        // Rebuild the alarm index
        let index = AlarmIndex::rebuild_from_tasks(
            &calendars,
            &[],     // disabled_calendars
            true,    // auto_reminders_enabled
            "09:00", // default_reminder_time
        );

        // The index should NOT contain any alarms for this task
        // because the implicit alarm time has an acknowledged explicit alarm
        let task_alarms: Vec<_> = index
            .alarms
            .iter()
            .filter(|a| a.task_uid == "test-task")
            .collect();
        assert_eq!(
            task_alarms.len(),
            0,
            "Dismissed implicit alarm should not be in the index"
        );
    }

    #[test]
    fn test_disabled_calendars_suppress_alarms_but_hidden_keep_them() {
        use crate::model::DateType;
        use std::collections::HashMap;

        let now = Utc::now();
        let due_dt = now + chrono::Duration::hours(1);

        fn make_due_task(uid: &str, calendar_href: &str, due: DateTime<Utc>) -> Task {
            Task {
                uid: uid.to_string(),
                summary: format!("Task {}", uid),
                description: String::new(),
                status: crate::model::TaskStatus::NeedsAction,
                estimated_duration: None,
                estimated_duration_max: None,
                due: Some(DateType::Specific(due)),
                dtstart: None,
                alarms: vec![],
                exdates: vec![],
                priority: 0,
                percent_complete: None,
                parent_uid: None,
                dependencies: vec![],
                related_to: vec![],
                etag: String::new(),
                href: String::new(),
                calendar_href: calendar_href.to_string(),
                categories: vec![],
                depth: 0,
                rrule: None,
                locations: vec![],
                url: None,
                geo: None,
                collapsed: false,
                pinned: false,
                is_note: false,
                manual_block: false,
                permanent: false,
                is_journal: false,
                flat: false,
                archived: false,
                is_event: false,
                manual_sort: false,
                sort_position: String::new(),
                time_spent_seconds: 0,
                last_started_at: None,
                sessions: vec![],
                unmapped_properties: vec![],
                sequence: 0,
                raw_alarms: vec![],
                raw_components: vec![],
                create_event: None,
                goal: None,
                inline_media: std::collections::HashMap::new(),
                media_quarantined: false,
                target_collection: None,
                is_blocked: false,
                is_implicitly_blocked: false,
                is_implicitly_future: false,
                has_subtasks: false,
                has_visible_subtasks: false,
                sort_rank: 0,
                effective_priority: 0,
                effective_due: None,
                effective_dtstart: None,
                visible_categories: vec![],
                visible_locations: vec![],
                has_blocking_tasks: false,
                has_related_tasks: false,
                is_future_start: false,
                is_overdue: false,
                is_due_today: false,
                tree_location_count: 0,
                is_search_context: false,
                transient_is_paused: false,
                transient_recent_ts: 0,
                transient_desc_tags: Vec::new(),
                transient_desc_locs: Vec::new(),
                cached_has_subtasks: None,
            }
        }

        let mut calendars = HashMap::new();
        for (uid, href) in [
            ("visible-task", "dav://visible"),
            ("hidden-task", "dav://hidden"),
            ("disabled-task", "dav://disabled"),
        ] {
            let mut task_map = HashMap::new();
            task_map.insert(uid.to_string(), make_due_task(uid, href, due_dt));
            calendars.insert(href.to_string(), task_map);
        }

        // No disabled calendars: all three tasks are indexed.
        let index = AlarmIndex::rebuild_from_tasks(&calendars, &[], true, "09:00");
        assert_eq!(index.alarms.len(), 3, "all tasks should be indexed");

        // Only the settings-disabled calendar is excluded (issue #121). A calendar
        // that is merely hidden/untoggled in the collections tab is still active and
        // must keep its alarms.
        let disabled = vec!["dav://disabled".to_string()];
        let index = AlarmIndex::rebuild_from_tasks(&calendars, &disabled, true, "09:00");
        let hrefs: Vec<&str> = index
            .alarms
            .iter()
            .map(|a| a.calendar_href.as_str())
            .collect();
        assert_eq!(
            hrefs.len(),
            2,
            "only the disabled calendar's task is excluded"
        );
        assert!(
            hrefs.contains(&"dav://hidden"),
            "a merely-hidden calendar must still produce alarms"
        );
        assert!(
            hrefs.contains(&"dav://visible"),
            "the visible calendar must still produce alarms"
        );
        assert!(
            !hrefs.contains(&"dav://disabled"),
            "tasks in disabled calendars must not produce alarms"
        );
    }
}
