// SPDX-License-Identifier: GPL-3.0-or-later
// File: src/model/item.rs
/*
This file contains the core Task data model used across clients (TUI, GUI, Mobile).
It defines the in-memory representation of a Task and related helper types (Alarm,
DateType, etc.).

Notes / rationale:
- The Task struct is intentionally a compact, serde-friendly representation that maps
  closely to VTODO/ICS fields. Additional transient fields (sorting flags, derived
  attributes) are marked `#[serde(skip)]` because they are runtime-only.
- Time-tracking fields (time_spent_seconds, last_started_at, sessions) track
  lightweight local work sessions. The recycle/advance logic commits running time
  before creating history snapshots for recurring tasks.
- Many helpers in this module are thin wrappers delegating to adapter/recurrence
  modules so higher-level logic stays testable and encapsulated.
*/

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

fn default_uid() -> String {
    Uuid::new_v4().to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarListEntry {
    pub name: String,
    pub href: String,
    pub color: Option<String>,
    #[serde(default)]
    pub supports_vjournal: Option<bool>,
    #[serde(default)]
    pub supports_vevent: Option<bool>,
}

/// The collection a journal (VJOURNAL) entry should be written to.
///
/// Servers reject VJOURNAL components on collections whose supported
/// calendar component set does not include them (e.g. a VTODO-only
/// calendar), so writing to the plain active collection would queue an
/// upload the server refuses. When the requested collection does not
/// support VJOURNAL, redirect to the default calendar if it supports it,
/// else the first visible collection that does, else the local calendar.
/// Local collections always qualify: they are cfait's own storage.
pub fn resolve_journal_target(
    requested: &str,
    calendars: &[CalendarListEntry],
    default_calendar: Option<&str>,
    hidden: &[String],
    disabled: &[String],
) -> String {
    let supports = |href: &str| {
        href.starts_with("local://")
            || calendars
                .iter()
                .any(|c| c.href == href && c.supports_vjournal.unwrap_or(false))
    };
    let usable = |href: &str| supports(href) && !crate::storage::is_system_calendar(href);
    let visible =
        |href: &str| !hidden.iter().any(|h| h == href) && !disabled.iter().any(|h| h == href);

    if usable(requested) {
        return requested.to_string();
    }
    if let Some(default) = default_calendar
        && usable(default)
        && visible(default)
    {
        return default.to_string();
    }
    if let Some(c) = calendars
        .iter()
        .find(|c| usable(&c.href) && visible(&c.href))
    {
        return c.href.clone();
    }
    crate::storage::LOCAL_CALENDAR_HREF.to_string()
}

/// The collection a new item should be written to when no explicit
/// collection was given (CLI `add`, `import`, ...).
///
/// The configured `default_calendar` wins when set; otherwise the first
/// visible, non-disabled, non-system collection in the user's collection
/// ordering (optionally by size) is used; otherwise the local default
/// calendar. Returns the raw target (a name or HREF) — callers still
/// resolve it against the live cache and validate the result.
pub fn resolve_default_target(
    calendars: &[CalendarListEntry],
    default_calendar: Option<&str>,
    hidden: &[String],
    disabled: &[String],
    collection_order: &[String],
    sort_by_size: bool,
    sizes: &HashMap<String, usize>,
) -> String {
    if let Some(default) = default_calendar {
        return default.to_string();
    }
    let mut cals = calendars.to_vec();
    cals.sort_by(|a, b| {
        if sort_by_size {
            crate::model::compare_calendars_with_size(
                &a.href,
                &a.name,
                sizes.get(&a.href).copied().unwrap_or(0),
                &b.href,
                &b.name,
                sizes.get(&b.href).copied().unwrap_or(0),
                collection_order,
            )
        } else {
            crate::model::compare_calendars(&a.href, &a.name, &b.href, &b.name, collection_order)
        }
    });
    cals.into_iter()
        .find(|c| {
            !hidden.contains(&c.href)
                && !disabled.contains(&c.href)
                && !crate::storage::is_system_calendar(&c.href)
        })
        .map(|c| c.href)
        .unwrap_or_else(|| crate::storage::LOCAL_CALENDAR_HREF.to_string())
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub enum TaskStatus {
    NeedsAction,
    InProcess,
    Completed,
    Cancelled,
}

impl TaskStatus {
    pub fn is_done(&self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled)
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct RawProperty {
    pub key: String,
    pub value: String,
    pub params: Vec<(String, String)>,
}

/// A minimal work-session record for time tracking.
/// start/end are Unix timestamps (seconds since epoch).
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkSession {
    pub start: i64,
    pub end: i64,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value")]
pub enum DateType {
    AllDay(NaiveDate),
    Specific(DateTime<Utc>),
    Month(i32, u32), // Year, Month
    Year(i32),       // Year
}

pub fn safe_local_to_utc(date: NaiveDate, time: NaiveTime) -> DateTime<Utc> {
    let ndt = date.and_time(time);
    match ndt.and_local_timezone(Local) {
        chrono::LocalResult::Single(dt) => dt.with_timezone(&Utc),
        // Ambiguous local time (DST fall-back): keep the earlier, daylight-savings occurrence.
        chrono::LocalResult::Ambiguous(dt1, _) => dt1.with_timezone(&Utc),
        chrono::LocalResult::None => {
            // Time falls in a DST gap. Resolve by advancing the time by 1 hour (which is usually valid),
            // then subtracting 1 hour in UTC. This maps the invalid local time to the UTC time just before the jump.
            let shifted = ndt + chrono::Duration::hours(1);
            match shifted.and_local_timezone(Local) {
                chrono::LocalResult::Single(dt2) | chrono::LocalResult::Ambiguous(dt2, _) => {
                    dt2.with_timezone(&Utc) - chrono::Duration::hours(1)
                }
                chrono::LocalResult::None => {
                    // Extremely rare fallback (e.g. 2-hour gap): Give up and use UTC.
                    chrono::TimeZone::from_utc_datetime(&Utc, &ndt)
                }
            }
        }
    }
}

impl DateType {
    pub fn to_date_naive(&self) -> NaiveDate {
        match self {
            DateType::AllDay(d) => *d,
            DateType::Specific(dt) => dt.with_timezone(&Local).date_naive(),
            DateType::Month(y, m) => NaiveDate::from_ymd_opt(*y, *m, 1).unwrap(),
            DateType::Year(y) => NaiveDate::from_ymd_opt(*y, 1, 1).unwrap(),
        }
    }

    pub fn end_date_naive(&self) -> NaiveDate {
        match self {
            DateType::Month(y, m) => {
                let next_m = if *m == 12 { 1 } else { *m + 1 };
                let next_y = if *m == 12 { *y + 1 } else { *y };
                NaiveDate::from_ymd_opt(next_y, next_m, 1)
                    .unwrap()
                    .pred_opt()
                    .unwrap()
            }
            DateType::Year(y) => NaiveDate::from_ymd_opt(*y, 12, 31).unwrap(),
            _ => self.to_date_naive(),
        }
    }

    /// For sorting/comparison: snap fuzzy dates to the LAST second of the period
    pub fn to_comparison_time(&self) -> DateTime<Utc> {
        match self {
            DateType::Specific(dt) => *dt,
            _ => safe_local_to_utc(
                self.end_date_naive(),
                chrono::NaiveTime::from_hms_opt(23, 59, 59).unwrap(),
            ),
        }
    }

    /// For start date logic: snap fuzzy dates to the FIRST second of the period
    pub fn to_start_comparison_time(&self) -> DateTime<Utc> {
        match self {
            DateType::Specific(dt) => *dt,
            _ => safe_local_to_utc(
                self.to_date_naive(),
                chrono::NaiveTime::from_hms_opt(0, 0, 0).unwrap(),
            ),
        }
    }

    pub fn format_smart(&self) -> String {
        self.format_smart_with(crate::model::calendar::calendar_system())
    }

    /// [`format_smart`] with an explicit calendar system (used by tests so
    /// they never mutate the process-global setting).
    pub fn format_smart_with(&self, sys: crate::config::CalendarSystem) -> String {
        use chrono::Timelike;
        match self {
            DateType::AllDay(d) => crate::model::calendar::format_ymd(*d, sys),
            DateType::Specific(dt) => {
                let local = dt.with_timezone(&Local);
                if local.hour() == 0 && local.minute() == 0 && local.second() == 0 {
                    crate::model::calendar::format_ymd(local.date_naive(), sys)
                } else {
                    format!(
                        "{} {}",
                        crate::model::calendar::format_ymd(local.date_naive(), sys),
                        local.format("%H:%M")
                    )
                }
            }
            // Fuzzy month/year dates are Gregorian-anchored and can't be
            // represented in other systems; emit them with the `@g:` prefix
            // so they still round-trip through the parser in any mode.
            DateType::Month(y, m) => {
                if sys == crate::config::CalendarSystem::Gregorian {
                    format!("{:04}-{:02}", y, m)
                } else {
                    format!("g:{:04}-{:02}", y, m)
                }
            }
            DateType::Year(y) => {
                if sys == crate::config::CalendarSystem::Gregorian {
                    format!("{:04}", y)
                } else {
                    format!("g:{:04}", y)
                }
            }
        }
    }

    pub fn format_display(&self) -> String {
        self.format_display_with(crate::model::calendar::calendar_system())
    }

    /// [`format_display`] with an explicit calendar system (used by tests so
    /// they never mutate the process-global setting).
    pub fn format_display_with(&self, sys: crate::config::CalendarSystem) -> String {
        let now = Local::now().date_naive();
        let target_date = self.to_date_naive();
        let days_diff = (target_date - now).num_days();

        let date_part = if days_diff == 0 {
            rust_i18n::t!("parser_today")
                .split(',')
                .next()
                .unwrap_or("today")
                .to_string()
        } else if days_diff == 1 {
            rust_i18n::t!("parser_tomorrow")
                .split(',')
                .next()
                .unwrap_or("tomorrow")
                .to_string()
        } else if days_diff == -1 {
            rust_i18n::t!("parser_yesterday")
                .split(',')
                .next()
                .unwrap_or("yesterday")
                .to_string()
        } else {
            match self {
                // Fuzzy month/year dates are Gregorian-anchored; under a
                // non-Gregorian system they carry the same `g:` marker as
                // serialization (format_smart_with), so a row never shows a
                // bare Gregorian string that reads as a local-system date.
                DateType::Month(y, m) => {
                    return if sys == crate::config::CalendarSystem::Gregorian {
                        format!("{:04}-{:02}", y, m)
                    } else {
                        format!("g:{:04}-{:02}", y, m)
                    };
                }
                DateType::Year(y) => {
                    return if sys == crate::config::CalendarSystem::Gregorian {
                        format!("{:04}", y)
                    } else {
                        format!("g:{:04}", y)
                    };
                }
                _ => crate::model::calendar::format_ymd(target_date, sys),
            }
        };

        match self {
            DateType::Specific(dt) => {
                use chrono::Timelike;
                let local = dt.with_timezone(&Local);
                if local.hour() == 0 && local.minute() == 0 && local.second() == 0 {
                    date_part
                } else {
                    format!("{} {}", date_part, local.format("%H:%M"))
                }
            }
            _ => date_part,
        }
    }

    pub fn to_utc_with_default_time(&self, default_time: NaiveTime) -> DateTime<Utc> {
        match self {
            DateType::Specific(dt) => *dt,
            _ => safe_local_to_utc(self.to_date_naive(), default_time),
        }
    }
}

impl Ord for DateType {
    fn cmp(&self, other: &Self) -> Ordering {
        // Always compare based on the calculated comparison timestamps
        self.to_comparison_time().cmp(&other.to_comparison_time())
    }
}

impl PartialOrd for DateType {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Whether a location-based reminder fires on entering or leaving the area.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub enum LocationEvent {
    Enter,
    Leave,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub enum AlarmTrigger {
    Relative(i32),           // relative minutes offset (negative for before)
    Absolute(DateTime<Utc>), // explicit timestamp
    /// Location-based reminder (`rem:@@loc[:leave][:Nm]`). Resolved against the
    /// coordinates configured for each location name; not stored as a VALARM
    /// trigger (RFC 5545 has no geo trigger) but as an X-CFAIT-LOC-ALARM
    /// property on the VTODO.
    Location {
        locations: Vec<String>,
        radius_m: Option<u32>,
        event: LocationEvent,
    },
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct Alarm {
    #[serde(default = "default_uid")]
    pub uid: String,
    pub action: String,
    pub trigger: AlarmTrigger,
    pub description: Option<String>,
    pub acknowledged: Option<DateTime<Utc>>,
    pub related_to_uid: Option<String>,
    pub relation_type: Option<String>,
}

impl Alarm {
    pub fn new_relative(minutes_before: u32) -> Self {
        Self {
            uid: default_uid(),
            action: "DISPLAY".to_string(),
            trigger: AlarmTrigger::Relative(-(minutes_before as i32)),
            description: None,
            acknowledged: None,
            related_to_uid: None,
            relation_type: None,
        }
    }

    pub fn new_absolute(dt: DateTime<Utc>) -> Self {
        Self {
            uid: default_uid(),
            action: "DISPLAY".to_string(),
            trigger: AlarmTrigger::Absolute(dt),
            description: None,
            acknowledged: None,
            related_to_uid: None,
            relation_type: None,
        }
    }

    pub fn new_location(
        locations: Vec<String>,
        radius_m: Option<u32>,
        event: LocationEvent,
    ) -> Self {
        Self {
            uid: default_uid(),
            action: "DISPLAY".to_string(),
            trigger: AlarmTrigger::Location {
                locations,
                radius_m,
                event,
            },
            description: None,
            acknowledged: None,
            related_to_uid: None,
            relation_type: None,
        }
    }

    pub fn is_snooze(&self) -> bool {
        self.relation_type.as_deref() == Some("SNOOZE")
    }

    /// Location names targeted by a location-based reminder, if any.
    pub fn location_trigger(&self) -> Option<(&[String], Option<u32>, LocationEvent)> {
        match &self.trigger {
            AlarmTrigger::Location {
                locations,
                radius_m,
                event,
            } => Some((locations, *radius_m, *event)),
            _ => None,
        }
    }
}

fn deserialize_locations<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StringOrVec {
        String(Option<String>),
        Vec(Vec<String>),
    }
    match StringOrVec::deserialize(deserializer)? {
        StringOrVec::String(Some(s)) => Ok(vec![s]),
        StringOrVec::String(None) => Ok(vec![]),
        StringOrVec::Vec(v) => Ok(v),
    }
}

fn deserialize_date_option<'de, D>(deserializer: D) -> Result<Option<DateType>, D::Error>
where
    D: Deserializer<'de>,
{
    // Backwards-compatible deserializer: accept either the new DateType form or legacy RFC datetimes.
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum DateTypeOrLegacy {
        New(DateType),
        Legacy(DateTime<Utc>),
    }

    let v: Option<DateTypeOrLegacy> = Option::deserialize(deserializer)?;
    match v {
        Some(DateTypeOrLegacy::New(d)) => Ok(Some(d)),
        Some(DateTypeOrLegacy::Legacy(d)) => {
            // Convert legacy DateTime to AllDay when it's a pure midnight, otherwise Specific.
            let midnight = NaiveTime::from_hms_opt(0, 0, 0).unwrap();
            if d.time() == midnight {
                Ok(Some(DateType::AllDay(d.date_naive())))
            } else {
                Ok(Some(DateType::Specific(d)))
            }
        }
        None => Ok(None),
    }
}

/// Etag placeholder set on tasks that must be re-fetched from the server.
pub const PENDING_REFRESH_ETAG: &str = "pending_refresh";

/// Virtual state used to represent placeholder/virtual rows in flattened lists.
/// Primary in-memory Task model. Fields map closely to VTODO/ICS semantics.
/// Transient/display fields (is_blocked, sort_rank...) are skipped during serialization.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub uid: String,
    pub summary: String,
    pub description: String,
    pub status: TaskStatus,
    pub estimated_duration: Option<u32>,
    #[serde(default)]
    pub estimated_duration_max: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_date_option")]
    pub due: Option<DateType>,
    #[serde(default, deserialize_with = "deserialize_date_option")]
    pub dtstart: Option<DateType>,
    #[serde(default)]
    pub alarms: Vec<Alarm>,
    #[serde(default)]
    pub exdates: Vec<DateType>,
    pub priority: u8,
    pub percent_complete: Option<u8>,
    pub parent_uid: Option<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub related_to: Vec<String>,
    pub etag: String,
    pub href: String,
    pub calendar_href: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub depth: usize,
    pub rrule: Option<String>,
    #[serde(
        default,
        alias = "location",
        deserialize_with = "deserialize_locations"
    )]
    pub locations: Vec<String>,
    pub url: Option<String>,
    pub geo: Option<String>,
    #[serde(default)]
    pub collapsed: bool,
    /// When `true`, task is pinned to the top of the list, overriding normal sorting.
    #[serde(default)]
    pub pinned: bool,
    /// When `true`, task acts as a structural note or header (hides checkbox).
    /// Invariant: never `true` when `is_journal` is `true` — journals are
    /// non-actionable on their own and never carry the note flag.
    #[serde(default)]
    pub is_note: bool,
    /// When `true`, task is explicitly marked as blocked without relying on dependencies.
    #[serde(default)]
    pub manual_block: bool,
    /// When `true`, the task acts as an endless tracker and logs time instead of completing.
    #[serde(default)]
    pub permanent: bool,
    /// When `true`, this item represents a VJOURNAL note rather than a VTODO task.
    #[serde(default)]
    pub is_journal: bool,
    /// When `true`, the task stays a `VTODO` but its description is parsed
    /// like a journal page: Markdown headers and plain list items stay as
    /// document text instead of being extracted into subtasks.
    #[serde(default)]
    pub flat: bool,
    /// When `true`, a wiki page is listed in the journal tab's Archive
    /// section instead of the Pages section. Pages whose parent task is
    /// completed are archived automatically; this flag is the manual override.
    #[serde(default)]
    pub archived: bool,
    /// When `true`, this item is serialized as a VEVENT (hidden settings
    /// object fallback). Only used for the settings object.
    #[serde(default)]
    pub is_event: bool,
    /// When `true`, this task's children are ordered by their `sort_position`
    /// keys (fractional indexing) instead of the standard sort.
    #[serde(default)]
    pub manual_sort: bool,
    /// Fractional-index key ordering this task among its siblings under a
    /// manually-sorted parent. Empty when the task is unpositioned.
    #[serde(default)]
    pub sort_position: String,

    // Time-tracking fields:
    // - `time_spent_seconds` accumulates committed seconds of work for this task.
    // - `last_started_at` is an optional unix timestamp when the timer was last started.
    // - `sessions` contains history of committed WorkSession entries.
    #[serde(default)]
    pub time_spent_seconds: u64,
    #[serde(default)]
    pub last_started_at: Option<i64>,
    #[serde(default)]
    pub sessions: Vec<WorkSession>,

    #[serde(default)]
    pub unmapped_properties: Vec<RawProperty>,
    #[serde(default)]
    pub sequence: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raw_alarms: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raw_components: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create_event: Option<bool>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<crate::config::Goal>,

    /// Original `data:` URI payloads extracted from the description during
    /// `from_ics`, preserved for lossless round-tripping. The description
    /// itself contains short `cfait-media://UUID` placeholders that map
    /// to entries in this map. On `to_ics`, each placeholder is replaced
    /// with its original payload — so editing text *around* a placeholder
    /// preserves the image, while deleting the placeholder drops it.
    /// Payloads above the inline cap are spilled to disk (see `model::media`).
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub inline_media: HashMap<String, crate::model::media::MediaPayload>,
    /// Set at ingest when an attachment exceeded `max_attachment_bytes` and
    /// was not retained. Every write path refuses such items, so the server
    /// copy is never overwritten with a stripped description. Only ever set,
    /// never cleared here; a fresh parse from the server recomputes it.
    #[serde(default)]
    pub media_quarantined: bool,

    // Transient UI/runtime fields (not serialized)
    #[serde(skip)]
    pub target_collection: Option<String>,
    #[serde(skip)]
    pub is_blocked: bool,
    #[serde(skip)]
    pub is_implicitly_blocked: bool,
    #[serde(skip)]
    pub is_implicitly_future: bool,
    #[serde(skip)]
    pub has_subtasks: bool,
    #[serde(skip)]
    pub has_visible_subtasks: bool,
    #[serde(skip)]
    pub sort_rank: u8,
    #[serde(skip)]
    pub effective_priority: u8,
    #[serde(skip)]
    pub effective_due: Option<DateType>,
    #[serde(skip)]
    pub effective_dtstart: Option<DateType>,
    #[serde(skip)]
    pub visible_categories: Vec<String>,
    #[serde(skip)]
    pub visible_locations: Vec<String>,
    #[serde(skip)]
    pub has_blocking_tasks: bool,
    #[serde(skip)]
    pub has_related_tasks: bool,
    #[serde(skip)]
    pub is_future_start: bool,
    #[serde(skip)]
    pub is_overdue: bool,
    #[serde(skip)]
    pub is_due_today: bool,
    #[serde(skip)]
    pub tree_location_count: usize,
    #[serde(skip)]
    pub is_search_context: bool,
    #[serde(skip)]
    pub transient_is_paused: bool,
    #[serde(skip)]
    pub transient_recent_ts: i64,
    #[serde(skip)]
    pub transient_desc_tags: Vec<String>,
    #[serde(skip)]
    pub transient_desc_locs: Vec<String>,
    #[serde(skip)]
    pub cached_has_subtasks: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SortKey {
    pub rank: u8,
    pub prio: u8,
    pub due: Option<DateType>,
    pub start: Option<DateType>,
    pub is_overdue: bool,
    pub is_paused: bool,
    pub is_note: bool,
    pub is_archived: bool,
}

/// Ordering class within the bottom rank (8): non-archived notes/journals
/// stay above completed tasks; archived ones sink below them.
/// 0 = non-archived note-like, 1 = completed task, 2 = archived note-like.
pub fn bottom_rank_class(is_note: bool, is_archived: bool) -> u8 {
    if is_note {
        if is_archived { 2 } else { 0 }
    } else {
        1
    }
}

/// Options to parameterize a comparison operation. Using a struct keeps the
/// signature of `compare_with_cutoff` manageable as the comparison logic
/// supports multiple global settings.
pub struct CompareOptions {
    pub cutoff: Option<DateTime<Utc>>,
    pub urgent_days: u32,
    pub urgent_prio: u8,
    pub default_priority: u8,
    pub start_grace_period_days: u32,
    pub sort_standard_by_priority: bool,
    pub sort_preset: crate::config::SortPreset,
    pub paused_sort_behavior: crate::config::PausedSortBehavior,
    pub sort_tiebreak_recent: bool,
    pub default_reminder_time: NaiveTime,
}

/// Comparison helper for sort policies. The ordering decision tree is centralized here
/// to make ranking behavior deterministic and easy to test.
///
/// `sort_standard_by_priority`: when `true`, ranks 4 and 5 are merged into a single group
/// sorted by priority first, then by due date (tasks without a date follow tasks with the
/// same priority that have a date).  When `false` (the default) rank 4 and 5 are kept
/// separate and sorted date-first within rank 4.
pub fn compare_sortkeys(
    a: &SortKey,
    b: &SortKey,
    default_prio: u8,
    sort_standard_by_priority: bool,
    sort_preset: crate::config::SortPreset,
    paused_sort_behavior: crate::config::PausedSortBehavior,
) -> Ordering {
    let effective_rank = |rank: u8| {
        if sort_standard_by_priority && rank == 5 {
            4
        } else {
            rank
        }
    };

    let rank_a = effective_rank(a.rank);
    let rank_b = effective_rank(b.rank);

    if rank_a != rank_b {
        return rank_a.cmp(&rank_b);
    }

    let rank = rank_a;

    if paused_sort_behavior == crate::config::PausedSortBehavior::Top && matches!(rank, 4 | 5) {
        let paused_cmp = b.is_paused.cmp(&a.is_paused);
        if paused_cmp != Ordering::Equal {
            return paused_cmp;
        }
    }
    let norm_prio = |p: u8| if p == 0 { default_prio } else { p };
    let compare_dates = |d1: &Option<DateType>, d2: &Option<DateType>| -> Ordering {
        match (d1, d2) {
            (Some(a), Some(b)) => a.cmp(b),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        }
    };

    let is_priority_first = match rank {
        1..=3 => {
            let urgent_rank = match sort_preset {
                crate::config::SortPreset::UrgentStartedDue => 1,
                crate::config::SortPreset::UrgentDueStarted => 1,
                crate::config::SortPreset::StartedUrgentDue => 2,
            };
            rank == urgent_rank
        }
        4 => sort_standard_by_priority,
        5 | 6 => true,
        7 => false,
        _ => true,
    };

    let base_cmp = if is_priority_first {
        norm_prio(a.prio)
            .cmp(&norm_prio(b.prio))
            .then_with(|| b.is_overdue.cmp(&a.is_overdue))
            .then_with(|| compare_dates(&a.due, &b.due))
    } else {
        b.is_overdue.cmp(&a.is_overdue).then_with(|| {
            if a.is_overdue && b.is_overdue {
                norm_prio(a.prio)
                    .cmp(&norm_prio(b.prio))
                    .then_with(|| compare_dates(&a.due, &b.due))
            } else {
                if rank == 7 {
                    let s1 = a.start.as_ref().map(|d| d.to_start_comparison_time());
                    let s2 = b.start.as_ref().map(|d| d.to_start_comparison_time());
                    s1.cmp(&s2).then(norm_prio(a.prio).cmp(&norm_prio(b.prio)))
                } else {
                    compare_dates(&a.due, &b.due).then(norm_prio(a.prio).cmp(&norm_prio(b.prio)))
                }
            }
        })
    };

    if base_cmp != Ordering::Equal {
        return base_cmp;
    }

    if paused_sort_behavior == crate::config::PausedSortBehavior::Tiebreak {
        let paused_cmp = b.is_paused.cmp(&a.is_paused);
        if paused_cmp != Ordering::Equal {
            return paused_cmp;
        }
    }

    // Tie-break: notes go below actionable tasks
    let note_cmp = a.is_note.cmp(&b.is_note);
    if note_cmp != Ordering::Equal {
        return note_cmp;
    }

    Ordering::Equal
}

impl Task {
    /// Notes and journal pages are both non-actionable: they render without a
    /// checkbox, never complete, and never run timers.
    pub fn is_note_like(&self) -> bool {
        self.is_note || self.is_journal
    }

    pub fn to_sort_key(&self) -> SortKey {
        SortKey {
            rank: self.sort_rank,
            prio: self.effective_priority,
            due: self.effective_due.clone(),
            start: self.effective_dtstart.clone(),
            is_overdue: self.is_overdue,
            is_paused: self.transient_is_paused,
            is_note: self.is_note_like(),
            is_archived: self.archived,
        }
    }

    pub fn get_effective_goal(&self) -> Option<crate::config::Goal> {
        if let Some(g) = &self.goal {
            return Some(g.clone());
        }
        if let Some(rrule) = &self.rrule {
            let mut freq = "";
            let mut interval = 1;
            for part in rrule.split(';') {
                if let Some(v) = part.strip_prefix("FREQ=") {
                    freq = v;
                } else if let Some(v) = part.strip_prefix("INTERVAL=") {
                    interval = v.parse().unwrap_or(1);
                }
            }
            let unit = match freq {
                "DAILY" => crate::config::IntervalUnit::Days,
                "WEEKLY" => crate::config::IntervalUnit::Weeks,
                "MONTHLY" => crate::config::IntervalUnit::Months,
                "YEARLY" => crate::config::IntervalUnit::Years,
                _ => return None,
            };
            return Some(crate::config::Goal {
                goal_type: crate::config::GoalType::Count,
                target: 1,
                interval: crate::config::Interval {
                    amount: interval,
                    unit,
                },
            });
        }
        None
    }

    /// Whether this task's own `goal:` is listed in the Goals tab. Done tasks
    /// (completed/cancelled) and history snapshots of recurring tasks are
    /// excluded: once its single task is done, the goal no longer tracks
    /// anything in the Goals tab (the task row itself still shows its badge).
    pub fn goal_in_goals_tab(&self) -> bool {
        !self.status.is_done()
            && !self
                .unmapped_properties
                .iter()
                .any(|p| p.key == "X-CFAIT-HISTORY-OF")
    }

    /// Whether the description is parsed as a flat document (journal rules):
    /// Markdown headers and plain list items stay prose instead of being
    /// extracted into subtasks. True for journal pages (`is:page`) and for
    /// tasks tagged `is:flat` / `is:doc`.
    pub fn is_flat_doc(&self) -> bool {
        self.is_journal || self.flat
    }

    pub fn has_extractable_subtasks(&self) -> bool {
        if let Some(cached) = self.cached_has_subtasks {
            return cached;
        }
        crate::model::extractor::has_extractable_subtasks(&self.description, self.is_flat_doc())
    }

    /// Returns the first openable link associated with this task.
    ///
    /// Scans the description line by line for the first `http://`, `https://`
    /// or `mailto:` link (markdown `[text](url)` or bare URLs), falling back to
    /// the explicit `url` field when the description holds none. Wiki links
    /// (`[[Task]]`) and inline-media placeholders are ignored.
    pub fn first_url(&self) -> Option<String> {
        use crate::model::parser::{InlineElement, parse_inline_markdown};
        for line in self.description.lines() {
            for el in parse_inline_markdown(line) {
                if let InlineElement::Link { url, .. } = el
                    && (url.starts_with("http://")
                        || url.starts_with("https://")
                        || url.starts_with("mailto:"))
                {
                    return Some(url.to_string());
                }
            }
        }
        self.url.clone()
    }

    pub fn is_relative_recurrence(&self) -> bool {
        self.unmapped_properties
            .iter()
            .any(|p| p.key == "X-CFAIT-RECUR-FROM-COMPLETION")
    }

    /// A recurring task whose start was auto-anchored to its due date
    /// (marked with X-CFAIT-ANCHORED-START, e.g. `@date rec:...`) carries an
    /// *anchor* start: it exists to give the RRULE a DTSTART (RFC 5545
    /// requires one). Such a start is not a scheduling constraint, so the
    /// task must not be treated as "starting in the future" for
    /// readiness/deferral purposes — it is ranked by its due date like a
    /// plain `@date` task. An explicit `^@date rec:...` has no marker and
    /// keeps its deferral semantics.
    pub fn has_anchored_recurrence_start(&self) -> bool {
        self.rrule.is_some()
            && self
                .unmapped_properties
                .iter()
                .any(|p| p.key == "X-CFAIT-ANCHORED-START")
            && self.dtstart.as_ref().is_some_and(|s| {
                self.due
                    .as_ref()
                    .is_some_and(|d| s.to_date_naive() == d.to_date_naive())
            })
    }

    pub fn inherit_metadata_if_pending(&mut self, other: &Task) {
        if (self.etag.is_empty() || self.etag == PENDING_REFRESH_ETAG)
            && !other.etag.is_empty()
            && other.etag != PENDING_REFRESH_ETAG
        {
            self.etag = other.etag.clone();
            self.href = other.href.clone();
        }
    }

    fn parse_ics_datetime(v: &str) -> Option<DateTime<Utc>> {
        if v.contains('T') {
            NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%SZ")
                .ok()
                .map(|ndt| Utc.from_utc_datetime(&ndt))
                .or_else(|| {
                    NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S")
                        .ok()
                        .map(|ndt| Utc.from_utc_datetime(&ndt))
                })
                .or_else(|| {
                    DateTime::parse_from_rfc3339(v)
                        .ok()
                        .map(|dt| dt.with_timezone(&Utc))
                })
        } else {
            None
        }
    }

    pub fn created_date(&self) -> Option<DateTime<Utc>> {
        self.unmapped_properties
            .iter()
            .find(|p| p.key == "CREATED")
            .and_then(|p| Self::parse_ics_datetime(p.value.trim()))
    }

    pub fn last_modified_date(&self) -> Option<DateTime<Utc>> {
        self.unmapped_properties
            .iter()
            .find(|p| p.key == "LAST-MODIFIED")
            .or_else(|| self.unmapped_properties.iter().find(|p| p.key == "DTSTAMP"))
            .and_then(|p| Self::parse_ics_datetime(p.value.trim()))
    }

    /// Cheap existence check for CREATED / LAST-MODIFIED / DTSTAMP properties
    /// without parsing the values (unlike `created_date()` / `last_modified_date()`).
    pub fn has_created_or_modified_date(&self) -> bool {
        self.unmapped_properties
            .iter()
            .any(|p| p.key == "CREATED" || p.key == "LAST-MODIFIED" || p.key == "DTSTAMP")
    }

    /// Backfill `CREATED` / `LAST-MODIFIED` from `DTSTAMP` (or `CREATED`) when
    /// missing. `DTSTAMP` itself is always rewritten on ICS serialization (RFC
    /// 5545), while `CREATED` / `LAST-MODIFIED` round-trip — so this is what
    /// makes imported created/modified times survive export and sync. Used by
    /// `cfait import --with-timestamps`.
    pub fn backfill_timestamps_from_dtstamp(&mut self) {
        let get = |props: &[RawProperty], key: &str| {
            props.iter().find(|p| p.key == key).map(|p| p.value.clone())
        };
        let Some(source) = get(&self.unmapped_properties, "DTSTAMP")
            .or_else(|| get(&self.unmapped_properties, "CREATED"))
        else {
            return;
        };
        for key in ["CREATED", "LAST-MODIFIED"] {
            if get(&self.unmapped_properties, key).is_none() {
                self.unmapped_properties.push(RawProperty {
                    key: key.to_string(),
                    value: source.clone(),
                    params: vec![],
                });
            }
        }
    }

    /// Return the explicit COMPLETED date parsed from unmapped properties, if present.
    pub fn completion_date(&self) -> Option<DateTime<Utc>> {
        self.unmapped_properties
            .iter()
            .find(|p| p.key == "COMPLETED")
            .and_then(|p| {
                let v = p.value.trim();
                Self::parse_ics_datetime(v).or_else(|| {
                    NaiveDate::parse_from_str(v, "%Y%m%d")
                        .ok()
                        .and_then(|nd| nd.and_hms_opt(0, 0, 0))
                        .map(|ndt| Utc.from_utc_datetime(&ndt))
                })
            })
    }

    /// Set (or clear) the COMPLETED date property and ensure status aligns.
    pub fn set_completion_date(&mut self, dt: Option<DateTime<Utc>>) {
        // Remove existing COMPLETED prop
        self.unmapped_properties.retain(|p| p.key != "COMPLETED");

        if let Some(date) = dt {
            // If we're setting a completion date, ensure task is in a done state.
            if !self.status.is_done() {
                self.status = TaskStatus::Completed;
            }

            let val = date.format("%Y%m%dT%H%M%SZ").to_string();
            self.unmapped_properties.push(RawProperty {
                key: "COMPLETED".to_string(),
                value: val,
                params: vec![],
            });
        }
    }

    /// Safely add a work session and update the total tracked time.
    pub fn add_session(&mut self, session: WorkSession) {
        let dur = (session.end - session.start).max(0) as u64;
        self.time_spent_seconds = self.time_spent_seconds.saturating_add(dur);
        self.sessions.push(session);
        self.sessions.sort_by_key(|s| s.start);
    }

    /// Safely remove a work session by index and update the total tracked time.
    pub fn remove_session(&mut self, idx: usize) {
        if idx < self.sessions.len() {
            let session = self.sessions.remove(idx);
            let dur = (session.end - session.start).max(0) as u64;
            self.time_spent_seconds = self.time_spent_seconds.saturating_sub(dur);
        }
    }

    /// Construct a new task from smart-syntax input. This is a thin constructor that
    /// initializes fields and delegates parsing to the smart-input parser.
    pub fn new(
        input: &str,
        aliases: &HashMap<String, Vec<String>>,
        default_reminder_time: Option<NaiveTime>,
    ) -> Self {
        let mut task = Self {
            uid: Uuid::new_v4().to_string(),
            summary: String::new(),
            description: String::new(),
            status: TaskStatus::NeedsAction,
            estimated_duration: None,
            estimated_duration_max: None,
            due: None,
            dtstart: None,
            alarms: Vec::new(),
            exdates: Vec::new(),
            priority: 0,
            percent_complete: None,
            parent_uid: None,
            dependencies: Vec::new(),
            related_to: Vec::new(),
            etag: String::new(),
            href: String::new(),
            calendar_href: String::new(),
            categories: Vec::new(),
            depth: 0,
            rrule: None,
            locations: Vec::new(),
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
            sessions: Vec::new(),
            unmapped_properties: Vec::new(),
            sequence: 0,
            raw_alarms: Vec::new(),
            raw_components: Vec::new(),
            create_event: None,
            goal: None,
            inline_media: HashMap::new(),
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
            visible_categories: Vec::new(),
            visible_locations: Vec::new(),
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
        task.apply_smart_input(input, aliases, default_reminder_time);
        task
    }

    pub fn apply_smart_input(
        &mut self,
        input: &str,
        aliases: &HashMap<String, Vec<String>>,
        default_reminder_time: Option<NaiveTime>,
    ) {
        // Delegate to parser module to keep the model focused on state.
        super::parser::apply_smart_input(self, input, aliases, default_reminder_time);
    }

    pub fn extract_transient_metadata(&mut self, aliases: &HashMap<String, Vec<String>>) {
        self.transient_desc_tags.clear();
        self.transient_desc_locs.clear();
        self.cached_has_subtasks = Some(crate::model::extractor::has_extractable_subtasks(
            &self.description,
            self.is_flat_doc(),
        ));
        if !self.is_flat_doc() {
            return;
        }
        let (tags, locs) =
            crate::model::parser::extract_tags_and_locations(&self.description, aliases);
        self.transient_desc_tags = tags;
        self.transient_desc_locs = locs;
    }

    /// Calculate a compact base rank used by the multi-stage sort algorithm.
    /// The numeric rank selects a priority class; lower is more urgent.
    /// The mapping balances urgency, start-time grace, blocking and completion.
    ///
    /// The `effectively_blocked` argument signals whether the task is blocked
    /// either explicitly (is_blocked) or implicitly (inherited from ancestors).
    #[allow(clippy::too_many_arguments)]
    pub fn calculate_base_rank(
        &self,
        cutoff: Option<DateTime<Utc>>,
        urgent_days: u32,
        urgent_prio: u8,
        start_grace_period_days: u32,
        effectively_blocked: bool,
        sort_preset: crate::config::SortPreset,
        default_reminder_time: NaiveTime,
    ) -> u8 {
        // Trash items are bottom-most
        if self.calendar_href == crate::storage::LOCAL_TRASH_HREF {
            return 9;
        }

        // Completed items go below active ones
        if self.status.is_done() {
            return 8;
        }

        // Pinning is an explicit user override: even a note-like item keeps
        // rank 0 (the main-list filter shows pinned journals precisely so they
        // can sit at the top).
        if self.pinned {
            return 0;
        }

        // Note-like items (notes, journal pages) are non-actionable: they must
        // never sort above an actionable task, so they always rank with the
        // completed items (8) — regardless of priority or dates. Rank
        // propagation from an actionable child can still lift a note-like
        // parent afterwards (see the propagation resolver in store), except
        // when the parent is pinned, which keeps rank 0.
        if self.is_note_like() {
            return 8;
        }

        let now = Utc::now();

        // De-prioritize future or blocked tasks, but ONLY if they are not already ongoing.
        if self.status != TaskStatus::InProcess {
            // Tasks that start significantly in the future are deferred in ranking.
            if let Some(start) = &self.effective_dtstart {
                let start_time = start.to_start_comparison_time();
                let grace_threshold = now + chrono::Duration::days(start_grace_period_days as i64);
                if start_time > grace_threshold
                    && !self.has_active_or_recent_alarm(default_reminder_time)
                    && !self.has_anchored_recurrence_start()
                {
                    return 7;
                }
            }

            // Effectively blocked tasks are deprioritized below normal tasks.
            if effectively_blocked {
                return 6;
            }
        }

        let is_urgent = self.effective_priority > 0 && self.effective_priority <= urgent_prio;
        let is_due_soon = self.effective_due.as_ref().is_some_and(|due| {
            due.to_comparison_time() <= now + chrono::Duration::days(urgent_days as i64)
        });
        let is_in_process = self.status == TaskStatus::InProcess;

        match sort_preset {
            crate::config::SortPreset::UrgentStartedDue => {
                if is_urgent {
                    return 1;
                }
                if is_in_process {
                    return 2;
                }
                if is_due_soon {
                    return 3;
                }
            }
            crate::config::SortPreset::UrgentDueStarted => {
                if is_urgent {
                    return 1;
                }
                if is_due_soon {
                    return 2;
                }
                if is_in_process {
                    return 3;
                }
            }
            crate::config::SortPreset::StartedUrgentDue => {
                if is_in_process {
                    return 1;
                }
                if is_urgent {
                    return 2;
                }
                if is_due_soon {
                    return 3;
                }
            }
        }

        if let Some(due) = &self.effective_due {
            if let Some(limit) = cutoff {
                if due.to_comparison_time() <= limit {
                    return 4;
                }
            } else {
                return 4;
            }
        }

        // Default rank (low priority)
        5
    }

    /// Compare two tasks using their effective fields (used by top-level sorting).
    pub fn compare_for_sort(
        &self,
        other: &Self,
        default_priority: u8,
        sort_standard_by_priority: bool,
        sort_preset: crate::config::SortPreset,
        paused_sort_behavior: crate::config::PausedSortBehavior,
        sort_tiebreak_recent: bool,
    ) -> Ordering {
        // Stable ordering for trash and completed groups uses completion date desc.
        if self.sort_rank == 9 && other.sort_rank == 9 {
            return other
                .completion_date()
                .cmp(&self.completion_date())
                .then_with(|| self.summary.cmp(&other.summary));
        }

        if self.sort_rank == 8 && other.sort_rank == 8 {
            return bottom_rank_class(self.is_note_like(), self.archived)
                .cmp(&bottom_rank_class(other.is_note_like(), other.archived))
                .then_with(|| other.completion_date().cmp(&self.completion_date()))
                .then_with(|| self.summary.cmp(&other.summary));
        }

        let a = self.to_sort_key();
        let b = other.to_sort_key();
        compare_sortkeys(
            &a,
            &b,
            default_priority,
            sort_standard_by_priority,
            sort_preset,
            paused_sort_behavior,
        )
        .then_with(|| {
            if sort_tiebreak_recent {
                other
                    .transient_recent_ts
                    .cmp(&self.transient_recent_ts)
                    .then_with(|| self.summary.cmp(&other.summary))
            } else {
                self.summary.cmp(&other.summary)
            }
        })
    }

    /// Compare two siblings under a manually-sorted parent: positioned tasks
    /// first in fractional-key order, unpositioned tasks last (summary, then
    /// uid for stability).
    pub fn compare_manual_sort(&self, other: &Self) -> Ordering {
        match (
            self.sort_position.is_empty(),
            other.sort_position.is_empty(),
        ) {
            (false, false) => self
                .sort_position
                .cmp(&other.sort_position)
                .then_with(|| self.summary.cmp(&other.summary))
                .then_with(|| self.uid.cmp(&other.uid)),
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (true, true) => self
                .summary
                .cmp(&other.summary)
                .then_with(|| self.uid.cmp(&other.uid)),
        }
    }

    /// Compare taking into account cutoff and other global settings.
    pub fn compare_with_cutoff(&self, other: &Self, opts: &CompareOptions) -> Ordering {
        let eff_blocked_self = self.is_blocked || self.is_implicitly_blocked;
        let eff_blocked_other = other.is_blocked || other.is_implicitly_blocked;

        let rank_self = self.calculate_base_rank(
            opts.cutoff,
            opts.urgent_days,
            opts.urgent_prio,
            opts.start_grace_period_days,
            eff_blocked_self,
            opts.sort_preset,
            opts.default_reminder_time,
        );
        let rank_other = other.calculate_base_rank(
            opts.cutoff,
            opts.urgent_days,
            opts.urgent_prio,
            opts.start_grace_period_days,
            eff_blocked_other,
            opts.sort_preset,
            opts.default_reminder_time,
        );
        let mut a = self.to_sort_key();
        a.rank = rank_self;
        a.prio = self.priority;
        a.due = self.due.clone();
        a.start = self.dtstart.clone();
        let mut b = other.to_sort_key();
        b.rank = rank_other;
        b.prio = other.priority;
        b.due = other.due.clone();
        b.start = other.dtstart.clone();
        compare_sortkeys(
            &a,
            &b,
            opts.default_priority,
            opts.sort_standard_by_priority,
            opts.sort_preset,
            opts.paused_sort_behavior,
        )
        .then_with(|| {
            if opts.sort_tiebreak_recent {
                other
                    .transient_recent_ts
                    .cmp(&self.transient_recent_ts)
                    .then_with(|| self.summary.cmp(&other.summary))
            } else {
                self.summary.cmp(&other.summary)
            }
        })
    }

    /// Parse an implicit alarm uid of the form `implicit_<due|start>:|<rfc3339>|<uid>`
    /// into its trigger time and a short description ("Due now" / "Starting"). Implicit
    /// alarms are synthesized, so they can be dismissed/snoozed without a stored Alarm.
    fn parse_implicit_alarm_uid(alarm_uid: &str) -> Option<(DateTime<Utc>, &'static str)> {
        let parts: Vec<&str> = alarm_uid.split('|').collect();
        if parts.len() >= 2
            && let Ok(dt) = DateTime::parse_from_rfc3339(parts[1])
        {
            let desc = if alarm_uid.contains("due") {
                "Due now"
            } else {
                "Starting"
            };
            Some((dt.with_timezone(&Utc), desc))
        } else {
            None
        }
    }

    /// Dismiss an alarm by uid. Supports both explicit and implicit alarm ids.
    pub fn handle_dismiss(&mut self, alarm_uid: &str) -> bool {
        if alarm_uid.starts_with("implicit_") {
            let Some((dt, desc)) = Self::parse_implicit_alarm_uid(alarm_uid) else {
                return false;
            };
            self.dismiss_implicit_alarm(dt, desc.to_string());
            return true;
        }
        self.dismiss_alarm(alarm_uid)
    }

    pub fn handle_snooze(&mut self, alarm_uid: &str, mins: u32) -> bool {
        if alarm_uid.starts_with("implicit_") {
            let Some((dt, desc)) = Self::parse_implicit_alarm_uid(alarm_uid) else {
                return false;
            };
            self.snooze_implicit_alarm(dt, desc.to_string(), mins);
            return true;
        }
        self.snooze_alarm(alarm_uid, mins)
    }

    pub fn dismiss_alarm(&mut self, alarm_uid: &str) -> bool {
        if let Some(alarm) = self.alarms.iter_mut().find(|a| a.uid == alarm_uid) {
            alarm.acknowledged = Some(Utc::now());
            return true;
        }
        false
    }

    pub fn snooze_alarm(&mut self, alarm_uid: &str, minutes: u32) -> bool {
        let now = Utc::now();
        let mut new_alarm_opt = None;
        let mut root_uid_opt = None;
        let mut parent_trigger_opt = None;

        if let Some(parent_alarm) = self.alarms.iter_mut().find(|a| a.uid == alarm_uid) {
            parent_alarm.acknowledged = Some(now);

            if let AlarmTrigger::Absolute(t) = &parent_alarm.trigger {
                parent_trigger_opt = Some(*t);
            }

            let trigger_time = now + chrono::Duration::minutes(minutes as i64);
            let mut snooze = Alarm::new_absolute(trigger_time);

            let root_uid = if parent_alarm.is_snooze() {
                parent_alarm
                    .related_to_uid
                    .clone()
                    .unwrap_or(parent_alarm.uid.clone())
            } else {
                parent_alarm.uid.clone()
            };

            snooze.related_to_uid = Some(root_uid.clone());
            snooze.relation_type = Some("SNOOZE".to_string());
            snooze.description = Some(format!("Snoozed for {}m", minutes));
            snooze.action = parent_alarm.action.clone();

            root_uid_opt = Some(root_uid);
            new_alarm_opt = Some(snooze);
        }

        if let Some(root_uid) = root_uid_opt {
            let parent_trigger = parent_trigger_opt;
            self.alarms.retain(|a| {
                if a.uid == alarm_uid && a.is_snooze() {
                    return false;
                }
                // A snooze supersedes any other still-active snooze of the same
                // alarm chain, so the reminder cannot fire twice (e.g. when the
                // same alarm is snoozed twice in quick succession).
                if a.is_snooze()
                    && a.acknowledged.is_none()
                    && a.related_to_uid.as_ref() == Some(&root_uid)
                {
                    return false;
                }
                // A sibling snooze of another chain that triggered at the same
                // moment (within 60s) is the other half of a doubled reminder;
                // retiring it here makes the double self-heal on the next
                // snooze instead of firing in parallel forever.
                if a.uid != alarm_uid
                    && a.is_snooze()
                    && a.acknowledged.is_none()
                    && let Some(parent_ts) = parent_trigger
                    && let AlarmTrigger::Absolute(sib_ts) = &a.trigger
                    && (*sib_ts - parent_ts).num_seconds().abs() < 60
                {
                    return false;
                }
                true
            });
        }

        if let Some(new_alarm) = new_alarm_opt {
            self.alarms.push(new_alarm);
            return true;
        }

        false
    }

    /// Resolve the anchor datetime for a relative alarm.
    /// Specific dates anchor exactly; fuzzy dates (AllDay, Month, Year) anchor
    /// at the default reminder time, matching how implicit alarms resolve them.
    /// Returns None when the task has no due or start date to anchor to.
    pub fn relative_alarm_anchor(&self, default_time: NaiveTime) -> Option<DateTime<Utc>> {
        if let Some(DateType::Specific(d)) = self.due {
            Some(d)
        } else if let Some(DateType::Specific(s)) = self.dtstart {
            Some(s)
        } else {
            self.due
                .as_ref()
                .or(self.dtstart.as_ref())
                .map(|d| d.to_utc_with_default_time(default_time))
        }
    }

    pub fn next_trigger_timestamp(&self, default_time: NaiveTime) -> Option<i64> {
        let now = Utc::now();
        let mut earliest: Option<i64> = None;

        for alarm in &self.alarms {
            if alarm.acknowledged.is_some() {
                continue;
            }

            let trigger_dt = match alarm.trigger {
                AlarmTrigger::Absolute(dt) => dt,
                AlarmTrigger::Relative(mins) => {
                    let Some(anchor) = self.relative_alarm_anchor(default_time) else {
                        continue;
                    };
                    anchor + chrono::Duration::minutes(mins as i64)
                }
                // Location alarms have no wall-clock trigger.
                AlarmTrigger::Location { .. } => continue,
            };

            // Past triggers only count within the shared fire grace window:
            // older ones can no longer fire, so they must not be scheduled
            // as the "next" alarm either.
            if trigger_dt > now
                || (now - trigger_dt).num_seconds() < crate::alarm_index::ALARM_FIRE_GRACE_SECS
            {
                let ts = trigger_dt.timestamp();
                match earliest {
                    Some(e) if ts < e => earliest = Some(ts),
                    None => earliest = Some(ts),
                    _ => {}
                }
            }
        }
        earliest
    }

    /// Returns true if any alarm of this task triggers at exactly `dt`.
    /// Relative alarms are resolved against their anchor with the default
    /// reminder time, matching how the alarm actors compute their trigger.
    pub fn has_alarm_at(&self, dt: DateTime<Utc>, default_time: NaiveTime) -> bool {
        self.alarms.iter().any(|a| {
            let trigger = match a.trigger {
                AlarmTrigger::Absolute(t) => Some(t),
                AlarmTrigger::Relative(mins) => self
                    .relative_alarm_anchor(default_time)
                    .map(|anchor| anchor + chrono::Duration::minutes(mins as i64)),
                AlarmTrigger::Location { .. } => None,
            };
            trigger == Some(dt)
        })
    }

    /// Returns true if an explicit absolute alarm triggers at exactly `dt`.
    /// Relative alarms are not resolved here.
    pub fn has_absolute_alarm_at(&self, dt: DateTime<Utc>) -> bool {
        self.alarms
            .iter()
            .any(|a| matches!(a.trigger, AlarmTrigger::Absolute(t) if t == dt))
    }

    /// Whether any *active* (unacknowledged) alarm fired recently. Acknowledged
    /// (dismissed/snoozed) alarms are inert and deliberately ignored: dismissing
    /// a reminder says nothing about the task itself, so it must not affect
    /// sorting.
    pub fn has_active_or_recent_alarm(&self, default_time: NaiveTime) -> bool {
        let now = Utc::now();
        self.alarms.iter().any(|alarm| {
            if alarm.acknowledged.is_some() {
                return false;
            }
            let trigger_dt = match alarm.trigger {
                AlarmTrigger::Absolute(dt) => dt,
                AlarmTrigger::Relative(mins) => {
                    let Some(anchor) = self.relative_alarm_anchor(default_time) else {
                        return false;
                    };
                    anchor + chrono::Duration::minutes(mins as i64)
                }
                AlarmTrigger::Location { .. } => return false,
            };
            trigger_dt <= now && (now - trigger_dt).num_days() < 3
        })
    }

    /// Add an implicit dismissed alarm record so UI can show it as acknowledged.
    pub fn dismiss_implicit_alarm(&mut self, trigger_dt: DateTime<Utc>, description: String) {
        // Absolute-only on purpose: this path has no default reminder time in
        // scope to resolve relative alarms against.
        if self.has_absolute_alarm_at(trigger_dt) {
            return;
        }

        let mut alarm = Alarm::new_absolute(trigger_dt);
        alarm.description = Some(description);
        alarm.acknowledged = Some(Utc::now());
        self.alarms.push(alarm);
    }

    /// Create a parent + snooze implicit chain for snoozed times.
    pub fn snooze_implicit_alarm(
        &mut self,
        trigger_dt: DateTime<Utc>,
        description: String,
        snooze_mins: u32,
    ) {
        // Re-snoozing the same implicit alarm must not stack a second chain:
        // if this occurrence was already snoozed, snooze the existing snooze.
        if let Some(parent) = self
            .alarms
            .iter()
            .find(|a| matches!(a.trigger, AlarmTrigger::Absolute(t) if t == trigger_dt))
        {
            let parent_uid = parent.uid.clone();
            if let Some(active_snooze_uid) = self
                .alarms
                .iter()
                .find(|a| {
                    a.is_snooze()
                        && a.acknowledged.is_none()
                        && a.related_to_uid.as_deref() == Some(&parent_uid)
                })
                .map(|a| a.uid.clone())
            {
                self.snooze_alarm(&active_snooze_uid, snooze_mins);
                return;
            }
        }

        let mut parent = Alarm::new_absolute(trigger_dt);
        parent.description = Some(description);
        parent.acknowledged = Some(Utc::now());

        let parent_uid = parent.uid.clone();
        self.alarms.push(parent);

        let now = Utc::now();
        let next_trigger = now + chrono::Duration::minutes(snooze_mins as i64);

        let mut snooze = Alarm::new_absolute(next_trigger);
        snooze.related_to_uid = Some(parent_uid);
        snooze.relation_type = Some("SNOOZE".to_string());
        snooze.description = Some(format!("Snoozed for {}m", snooze_mins));

        self.alarms.push(snooze);
    }

    /// Resolve visible tags and location given parent/alias expansions.
    /// Returns (visible_tags, visible_location).
    pub fn resolve_visual_attributes(
        &self,
        parent_tags: &HashSet<String>,
        parent_locations: &[String],
        aliases: &HashMap<String, Vec<String>>,
    ) -> (Vec<String>, Vec<String>) {
        use crate::model::parser::strip_quotes;
        let mut hidden_tags = parent_tags.clone();
        let mut hidden_locations: HashSet<String> = parent_locations.iter().cloned().collect();

        // Expand alias directives (e.g. if a category expands into hidden targets)
        let mut process_expansions = |targets: &Vec<String>| {
            for target in targets {
                if let Some(val) = target.strip_prefix('#') {
                    hidden_tags.insert(strip_quotes(val));
                } else if let Some(val) = target.strip_prefix("@@") {
                    hidden_locations.insert(strip_quotes(val));
                } else if target.to_lowercase().starts_with("loc:") {
                    hidden_locations.insert(strip_quotes(&target[4..]));
                }
            }
        };

        for cat in self
            .categories
            .iter()
            .chain(self.transient_desc_tags.iter())
        {
            if let Some(val) = aliases.get(cat) {
                process_expansions(val);
            }
            let mut search = cat.as_str();
            while let Some(idx) = search.rfind(':') {
                search = &search[..idx];
                if let Some(targets) = aliases.get(search) {
                    process_expansions(targets);
                }
            }
        }

        for loc in self.locations.iter().chain(self.transient_desc_locs.iter()) {
            let key = format!("@@{}", loc);
            if let Some(targets) = aliases.get(&key) {
                process_expansions(targets);
            }
            let mut search = key.as_str();
            while let Some(idx) = search.rfind(':') {
                if idx < 2 {
                    break;
                }
                search = &search[..idx];
                if let Some(targets) = aliases.get(search) {
                    process_expansions(targets);
                }
            }
        }

        let mut visible_tags = Vec::new();
        for cat in self
            .categories
            .iter()
            .chain(self.transient_desc_tags.iter())
        {
            if !hidden_tags.contains(cat) {
                visible_tags.push(cat.clone());
            }
        }
        visible_tags.sort();
        visible_tags.dedup();

        let mut visible_locations = Vec::new();
        for loc in self.locations.iter().chain(self.transient_desc_locs.iter()) {
            if !hidden_locations.contains(loc) {
                visible_locations.push(loc.clone());
            }
        }
        visible_locations.sort();
        visible_locations.dedup();

        (visible_tags, visible_locations)
    }

    /// Recycle a recurring task when it is completed/cancelled.
    ///
    /// Behavior:
    ///  - Commit any running timer to `time_spent_seconds` and close the session.
    ///  - If the task is already in the target done state and target is done, toggle back.
    ///  - If an RRULE exists and target is done:
    ///      * create a history snapshot (new UID) representing the completed instance,
    ///      * advance the master recurring task to the next occurrence, which starts
    ///        with fresh time tracking (no carried-over sessions),
    ///      * return (history, Some(next_task)) on success.
    ///  - Otherwise produce an updated in-place task reflecting the new status.
    ///
    /// Returns (primary, optional_secondary) where `primary` is what should be inserted/seen
    /// immediately in the UI (history or updated task) and `secondary` is the next-instance.
    pub fn recycle(&self, target_status: TaskStatus, shift_schedule: bool) -> (Task, Option<Task>) {
        // 0. Commit time tracking: finalize any running timer before creating history.
        let mut base_task = self.clone();
        if let Some(start_ts) = base_task.last_started_at {
            let now = Utc::now().timestamp();
            if now > start_ts {
                base_task.time_spent_seconds = base_task
                    .time_spent_seconds
                    .saturating_add((now - start_ts) as u64);
            }
            base_task.last_started_at = None;
        }

        // If already in target done state, toggle to NeedsAction (undo).
        if base_task.status == target_status && target_status.is_done() {
            let mut updated = base_task;
            updated.status = TaskStatus::NeedsAction;
            updated.percent_complete = None;
            updated.unmapped_properties.retain(|p| p.key != "COMPLETED");
            return (updated, None);
        }

        let is_relative = shift_schedule || base_task.is_relative_recurrence();

        // Only perform full recycle/advance for recurring tasks when completing.
        if base_task.rrule.is_some() && target_status.is_done() {
            // 1. Create a history snapshot (represents the completed instance)
            let mut history = base_task.clone();
            history.uid = Uuid::new_v4().to_string();
            history.href = String::new();
            history.etag = String::new();
            history.status = target_status;
            history.rrule = None; // History is a non-recurring snapshot
            history.alarms.clear(); // History does not ring
            history.create_event = None; // Do not attempt to create a calendar event for history

            // Mark explicitly as history to avoid heuristics
            history.unmapped_properties.push(RawProperty {
                key: "X-CFAIT-HISTORY-OF".to_string(),
                value: base_task.uid.clone(),
                params: vec![],
            });

            history.related_to.push(base_task.uid.clone()); // Link history back to master

            // Stamp COMPLETED (or CANCELLED) date for the history item.
            let now_str = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
            history.unmapped_properties.retain(|p| p.key != "COMPLETED");
            history.unmapped_properties.push(RawProperty {
                key: "COMPLETED".to_string(),
                value: now_str,
                params: vec![],
            });

            if target_status == TaskStatus::Completed {
                history.percent_complete = Some(100);
            }

            // 2. Advance the main recurring item to the next occurrence and reset timing.
            let mut next_task = base_task.clone();

            // If the schedule is relative (@after or Shift+Space), shift the seed date to NOW before advancing.
            if is_relative && target_status == TaskStatus::Completed {
                let now = Utc::now();
                let today = now.date_naive();
                let update_date = |d: &mut DateType| match d {
                    DateType::Specific(_) => *d = DateType::Specific(now),
                    DateType::AllDay(_) => *d = DateType::AllDay(today),
                    DateType::Month(_, _) => *d = DateType::Month(today.year(), today.month()),
                    DateType::Year(_) => *d = DateType::Year(today.year()),
                };
                if let Some(ref mut d) = next_task.dtstart {
                    update_date(d);
                }
                if let Some(ref mut d) = next_task.due {
                    update_date(d);
                }
            }

            // Add EXDATE for the current instance if this is a cancellation
            // This prevents the cancelled instance from reappearing in the future
            if target_status == TaskStatus::Cancelled {
                // We MUST exclude the exact seed date used by the recurrence engine
                // to prevent the generator from yielding it again.
                if let Some(date_to_exclude) = next_task.dtstart.as_ref().or(next_task.due.as_ref())
                {
                    next_task.exdates.push(date_to_exclude.clone());
                }
                // Sort and deduplicate EXDATEs
                next_task.exdates.sort_by(|a, b| a.partial_cmp(b).unwrap());
                next_task.exdates.dedup();
            }

            // Reset time-tracking for next occurrence. Sessions belong to the
            // completed instance (kept on the history snapshot), so the next
            // occurrence starts with a clean slate.
            next_task.time_spent_seconds = 0;
            next_task.last_started_at = None;
            next_task.sessions.clear();

            let advanced = crate::model::RecurrenceEngine::advance(&mut next_task);

            if advanced {
                return (history, Some(next_task));
            }
        }

        // Non-recurring or failed-to-advance: update in place.
        let mut updated = base_task;
        updated.status = target_status;
        if target_status.is_done() {
            let now_str = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
            updated.unmapped_properties.retain(|p| p.key != "COMPLETED");
            updated.unmapped_properties.push(RawProperty {
                key: "COMPLETED".to_string(),
                value: now_str,
                params: vec![],
            });
            if target_status == TaskStatus::Completed {
                updated.percent_complete = Some(100);
            }
        } else {
            updated.percent_complete = None;
            updated.unmapped_properties.retain(|p| p.key != "COMPLETED");
        }

        (updated, None)
    }

    /// True if this task is a done history snapshot of `master_uid` covering
    /// the occurrence at `ts` — i.e. the instance due/starting at `ts` was
    /// marked done (possibly on another device). History snapshots sync as
    /// new uids, so they arrive even when the master task itself hits a merge
    /// conflict; ringing-reminder validation can trust them over a stale
    /// local master.
    pub fn is_history_of_occurrence_at(
        &self,
        master_uid: &str,
        ts: DateTime<Utc>,
        default_time: NaiveTime,
    ) -> bool {
        if !self.status.is_done() {
            return false;
        }
        if !self
            .unmapped_properties
            .iter()
            .any(|p| p.key == "X-CFAIT-HISTORY-OF" && p.value == master_uid)
        {
            return false;
        }
        let at_ts = |d: &DateType| d.to_utc_with_default_time(default_time) == ts;
        self.due.as_ref().is_some_and(at_ts) || self.dtstart.as_ref().is_some_and(at_ts)
    }
}

// --- Convenience wrappers delegating to the ICS adapter and recurrence engine ---
// These keep call sites (notably the test suite) simple.

impl Task {
    /// Parse a VCALENDAR/ICS string into a Task (delegates to IcsAdapter).
    pub fn from_ics(
        raw_ics: &str,
        etag: String,
        href: String,
        calendar_href: String,
    ) -> Result<Task, String> {
        crate::model::IcsAdapter::from_ics(raw_ics, etag, href, calendar_href)
    }

    /// Serialize this Task into VCALENDAR string.
    ///
    /// Fails when a spilled media payload cannot be read back: the save must
    /// abort rather than serialize a stripped description.
    pub fn to_ics(&self) -> Result<String, String> {
        crate::model::IcsAdapter::to_ics(self)
    }

    /// Produce companion VEVENT ICS files for this Task if applicable.
    /// Returns a vector of (suffix, ics_body) tuples where each tuple represents
    /// a separate .ics file (e.g., `evt-<uid>-start.ics`, `evt-<uid>-due.ics`).
    pub fn to_event_ics(&self) -> Vec<(String, String)> {
        crate::model::IcsAdapter::to_event_ics(self)
    }

    /// Advance recurrence in-place (delegates to RecurrenceEngine).
    pub fn advance_recurrence(&mut self) -> bool {
        crate::model::RecurrenceEngine::advance(self)
    }

    /// Update status based on markdown extraction, with automatic side effects (completion dates, timers).
    pub fn apply_extracted_status(&mut self, new_status: TaskStatus) {
        self.status = new_status;
        match new_status {
            TaskStatus::Completed | TaskStatus::Cancelled => {
                if self.completion_date().is_none() {
                    self.set_completion_date(Some(chrono::Utc::now()));
                }
            }
            TaskStatus::InProcess => {
                if self.last_started_at.is_none() {
                    self.last_started_at = Some(chrono::Utc::now().timestamp());
                }
            }
            TaskStatus::NeedsAction => {
                self.percent_complete = None;
                self.unmapped_properties.retain(|p| p.key != "COMPLETED");
            }
        }
    }

    // Display-related helpers delegated to TaskDisplay trait implementation.
    pub fn to_smart_string(&self) -> String {
        crate::model::TaskDisplay::to_smart_string(self)
    }

    pub fn format_duration_short(&self, store: Option<&crate::store::TaskStore>) -> String {
        crate::model::TaskDisplay::format_duration_short(self, store)
    }

    pub fn checkbox_symbol(&self) -> &'static str {
        crate::model::TaskDisplay::checkbox_symbol(self)
    }

    pub fn is_paused(&self) -> bool {
        crate::model::TaskDisplay::is_paused(self)
    }

    pub fn inherit_properties(
        &mut self,
        parent_categories: &[String],
        parent_locations: &[String],
        parent_priority: u8,
    ) {
        for cat in parent_categories {
            if !self.categories.contains(cat) {
                self.categories.push(cat.clone());
            }
        }
        if self.locations.is_empty() {
            self.locations = parent_locations.to_vec();
        }
        if self.priority == 0 {
            self.priority = parent_priority;
        }
        self.categories.sort();
    }

    /// Prefill text for a new child task: the parent's page marker, categories
    /// and locations, so the child lands in the same context.
    pub fn initial_child_input(&self) -> String {
        let mut s = String::new();
        if self.is_journal {
            s.push_str("is:page ");
        }
        for cat in &self.categories {
            s.push_str(&format!("#{} ", crate::model::parser::quote_value(cat)));
        }
        for loc in &self.locations {
            s.push_str(&format!("@@{} ", crate::model::parser::quote_value(loc)));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_child_input_inherits_context_from_parent() {
        // Categories are sorted by the parser, so the order is deterministic.
        let parent = Task::new(
            "Water the tomatoes #garden #balcony @@home is:page",
            &HashMap::new(),
            None,
        );
        assert!(parent.is_journal);
        assert_eq!(
            parent.initial_child_input(),
            "is:page #balcony #garden @@home "
        );
    }

    #[test]
    fn initial_child_input_quotes_values_with_spaces() {
        let parent = Task::new(
            "Plan the hike #\"mountain trip\" @@\"home office\"",
            &HashMap::new(),
            None,
        );
        assert_eq!(
            parent.initial_child_input(),
            "#\"mountain trip\" @@\"home office\" "
        );
    }

    #[test]
    fn initial_child_input_is_empty_for_plain_parent() {
        let parent = Task::new("Buy milk", &HashMap::new(), None);
        assert_eq!(parent.initial_child_input(), "");
    }

    fn cal(href: &str, supports: Option<bool>) -> CalendarListEntry {
        CalendarListEntry {
            name: href.to_string(),
            href: href.to_string(),
            color: None,
            supports_vjournal: supports,
            supports_vevent: None,
        }
    }

    fn cals() -> Vec<CalendarListEntry> {
        vec![
            cal("/cal/tasks/", Some(false)),
            cal("/cal/journal/", Some(true)),
            cal("/cal/other/", None),
        ]
    }

    #[test]
    fn journal_target_passes_through_supported_collections() {
        assert_eq!(
            resolve_journal_target("/cal/journal/", &cals(), None, &[], &[]),
            "/cal/journal/"
        );
        assert_eq!(
            resolve_journal_target("local://default", &cals(), None, &[], &[]),
            "local://default"
        );
    }

    #[test]
    fn journal_target_redirects_unsupported_collections() {
        // A VTODO-only calendar (e.g. the active tab) must not receive
        // VJOURNAL entries the server would reject.
        assert_eq!(
            resolve_journal_target("/cal/tasks/", &cals(), None, &[], &[]),
            "/cal/journal/"
        );
        // Unknown collections (e.g. deleted server-side) also redirect.
        assert_eq!(
            resolve_journal_target("/cal/gone/", &cals(), None, &[], &[]),
            "/cal/journal/"
        );
    }

    #[test]
    fn journal_target_prefers_the_default_calendar() {
        let mut cals = cals();
        cals.push(cal("/cal/favourite/", Some(true)));
        assert_eq!(
            resolve_journal_target("/cal/tasks/", &cals, Some("/cal/favourite/"), &[], &[]),
            "/cal/favourite/"
        );
        // The default must be usable, not merely set; without it the first
        // capable calendar in list order wins.
        assert_eq!(
            resolve_journal_target("/cal/tasks/", &cals, Some("/cal/other/"), &[], &[]),
            "/cal/journal/"
        );
    }

    #[test]
    fn journal_target_skips_hidden_and_disabled_collections() {
        assert_eq!(
            resolve_journal_target(
                "/cal/tasks/",
                &cals(),
                None,
                &["/cal/journal/".to_string()],
                &[]
            ),
            "local://default"
        );
        assert_eq!(
            resolve_journal_target(
                "/cal/tasks/",
                &cals(),
                Some("/cal/journal/"),
                &[],
                &["/cal/journal/".to_string()]
            ),
            "local://default"
        );
    }

    #[test]
    fn journal_target_never_writes_to_system_collections() {
        assert_eq!(
            resolve_journal_target("local://recovery", &cals(), None, &[], &[]),
            "/cal/journal/"
        );
    }

    fn garden_cals() -> Vec<CalendarListEntry> {
        vec![
            cal("/cal/tomatoes/", None),
            cal("/cal/herbs/", None),
            cal("/cal/recipes/", None),
        ]
    }

    #[test]
    fn default_target_uses_the_configured_default_calendar() {
        assert_eq!(
            resolve_default_target(
                &garden_cals(),
                Some("/cal/herbs/"),
                &[],
                &[],
                &[],
                false,
                &HashMap::new()
            ),
            "/cal/herbs/"
        );
        // The default wins even when a visible collection would sort first.
        let order = vec!["/cal/tomatoes/".to_string()];
        assert_eq!(
            resolve_default_target(
                &garden_cals(),
                Some("/cal/recipes/"),
                &[],
                &[],
                &order,
                false,
                &HashMap::new()
            ),
            "/cal/recipes/"
        );
    }

    #[test]
    fn default_target_falls_back_to_the_first_visible_collection() {
        // No default: the first collection in sort order wins (alphabetical
        // by name without a custom order).
        assert_eq!(
            resolve_default_target(&garden_cals(), None, &[], &[], &[], false, &HashMap::new()),
            "/cal/herbs/"
        );
        // Hidden and disabled collections are skipped.
        let hidden = vec!["/cal/herbs/".to_string()];
        assert_eq!(
            resolve_default_target(
                &garden_cals(),
                None,
                &hidden,
                &[],
                &[],
                false,
                &HashMap::new()
            ),
            "/cal/recipes/"
        );
        let disabled = vec!["/cal/herbs/".to_string(), "/cal/recipes/".to_string()];
        assert_eq!(
            resolve_default_target(
                &garden_cals(),
                None,
                &[],
                &disabled,
                &[],
                false,
                &HashMap::new()
            ),
            "/cal/tomatoes/"
        );
        // Nothing visible left: the local default calendar.
        let disabled = vec![
            "/cal/herbs/".to_string(),
            "/cal/recipes/".to_string(),
            "/cal/tomatoes/".to_string(),
        ];
        assert_eq!(
            resolve_default_target(
                &garden_cals(),
                None,
                &[],
                &disabled,
                &[],
                false,
                &HashMap::new()
            ),
            "local://default"
        );
    }

    #[test]
    fn default_target_never_picks_a_system_calendar() {
        let mut cals = garden_cals();
        cals.push(cal("local://recovery", None));
        assert_eq!(
            resolve_default_target(&cals, None, &[], &[], &[], false, &HashMap::new()),
            "/cal/herbs/"
        );
        // Only system calendars around: fall back to the local default.
        let cals = vec![cal("local://recovery", None), cal("local://trash", None)];
        assert_eq!(
            resolve_default_target(&cals, None, &[], &[], &[], false, &HashMap::new()),
            "local://default"
        );
    }

    #[test]
    fn default_target_honours_collection_order_and_size() {
        // A custom order beats list order.
        let order = vec!["/cal/recipes/".to_string()];
        assert_eq!(
            resolve_default_target(
                &garden_cals(),
                None,
                &[],
                &[],
                &order,
                false,
                &HashMap::new()
            ),
            "/cal/recipes/"
        );
        // With size sorting, the largest collection wins.
        let mut sizes = HashMap::new();
        sizes.insert("/cal/recipes/".to_string(), 3);
        sizes.insert("/cal/tomatoes/".to_string(), 1);
        assert_eq!(
            resolve_default_target(&garden_cals(), None, &[], &[], &[], true, &sizes),
            "/cal/recipes/"
        );
    }

    fn active_alarm_uids(task: &Task) -> Vec<String> {
        task.alarms
            .iter()
            .filter(|a| a.acknowledged.is_none())
            .map(|a| a.uid.clone())
            .collect()
    }

    #[test]
    fn snoozing_twice_does_not_stack_active_snoozes() {
        // Snoozing the same alarm twice (e.g. a double-click on the snooze
        // button) must leave exactly one active snooze, not two — otherwise
        // the reminder fires twice.
        let mut task = Task::new("Donate blood", &HashMap::new(), None);
        let original = Alarm::new_absolute(Utc::now() - chrono::Duration::minutes(5));
        let original_uid = original.uid.clone();
        task.alarms.push(original);

        assert!(task.snooze_alarm(&original_uid, 5));
        assert!(task.snooze_alarm(&original_uid, 5));

        let active = active_alarm_uids(&task);
        assert_eq!(
            active.len(),
            1,
            "Re-snoozing must replace the active snooze, not stack: {:?}",
            task.alarms
        );
        assert!(
            task.alarms
                .iter()
                .all(|a| a.is_snooze() == (a.acknowledged.is_none())),
            "The original alarm must stay acknowledged: {:?}",
            task.alarms
        );
    }

    #[test]
    fn snoozing_a_snooze_replaces_the_previous_snooze() {
        let mut task = Task::new("Donate blood", &HashMap::new(), None);
        let original = Alarm::new_absolute(Utc::now() - chrono::Duration::minutes(5));
        let original_uid = original.uid.clone();
        task.alarms.push(original);

        assert!(task.snooze_alarm(&original_uid, 5));
        let first_snooze_uid = active_alarm_uids(&task)[0].clone();
        assert!(task.snooze_alarm(&first_snooze_uid, 10));

        let active = active_alarm_uids(&task);
        assert_eq!(
            active.len(),
            1,
            "Snoozing a snooze must leave exactly one active alarm: {:?}",
            task.alarms
        );
        assert_ne!(active[0], first_snooze_uid);
    }

    #[test]
    fn snoozing_implicit_alarm_twice_does_not_stack_chains() {
        let mut task = Task::new("Donate blood", &HashMap::new(), None);
        let trigger = Utc::now() - chrono::Duration::minutes(5);

        task.snooze_implicit_alarm(trigger, "Due now".to_string(), 5);
        task.snooze_implicit_alarm(trigger, "Due now".to_string(), 10);

        let active = active_alarm_uids(&task);
        assert_eq!(
            active.len(),
            1,
            "Re-snoozing an implicit alarm must not stack a second chain: {:?}",
            task.alarms
        );
    }
}
