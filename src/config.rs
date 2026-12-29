// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./src/config.rs
// Handles configuration loading, saving, and defaults.
use crate::context::AppContext;
use crate::storage::LocalStorage;
use anyhow::{Error, Result};
use chrono;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::sync::{LazyLock, RwLock};
use strum::EnumIter;

static CONFIG_CACHE: LazyLock<RwLock<Option<(PathBuf, Config)>>> =
    LazyLock::new(|| RwLock::new(None));

// -----------------------------
// Settings synchronization constants
//
// Settings are primarily stored as custom WebDAV properties on the default
// calendar collection, in a Cfait-owned namespace. Standard CalDAV clients
// never request or display these properties, so the settings stay invisible
// to them. Servers that do not support arbitrary custom properties fall back
// to a 1970 CANCELLED VEVENT (see SETTINGS_UID) which most clients filter
// out by time range.
// -----------------------------

/// Custom WebDAV property namespace used for Cfait's settings properties.
pub const CFAIT_NS: &str = "http://trougnouf.com/ns/cfait/";
/// Property holding the full settings payload (JSON `SettingsPayload`).
pub const CFAIT_SETTINGS_PROP: &str = "settings";
/// Property holding the `updated_at` revision (unix seconds, decimal string).
pub const CFAIT_SETTINGS_REV_PROP: &str = "settings-rev";
/// Property used by the capability probe (written with a UUID, read back, removed).
pub const CFAIT_PROBE_PROP: &str = "probe";
/// TTL for cached probe results (30 days).
pub const PROBE_TTL_SECS: i64 = 30 * 24 * 3600;
/// UID of the settings object (legacy VTODO / 1970 VEVENT fallback).
pub const SETTINGS_UID: &str = "cfait-global-settings-v1";
/// Summary of the settings object.
pub const SETTINGS_SUMMARY: &str = "⚙ Cfait Settings (Do not delete)";
/// Category marker applied to the settings object.
pub const SETTINGS_CATEGORY: &str = "cfait-internal";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, EnumIter)]
#[serde(rename_all = "lowercase")]
pub enum FirstDayOfWeek {
    #[default]
    Monday,
    Sunday,
    Saturday,
}

impl fmt::Display for FirstDayOfWeek {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FirstDayOfWeek::Monday => write!(f, "{}", rust_i18n::t!("monday")),
            FirstDayOfWeek::Sunday => write!(f, "{}", rust_i18n::t!("sunday")),
            FirstDayOfWeek::Saturday => write!(f, "{}", rust_i18n::t!("saturday")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, EnumIter)]
#[serde(rename_all = "lowercase")]
pub enum GoalType {
    Count,
    Duration,
}

impl fmt::Display for GoalType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GoalType::Count => write!(f, "Count"),
            GoalType::Duration => write!(f, "Duration"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, EnumIter)]
#[serde(rename_all = "lowercase")]
pub enum IntervalUnit {
    Days,
    Weeks,
    Months,
    Years,
}

impl fmt::Display for IntervalUnit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IntervalUnit::Days => write!(f, "Days"),
            IntervalUnit::Weeks => write!(f, "Weeks"),
            IntervalUnit::Months => write!(f, "Months"),
            IntervalUnit::Years => write!(f, "Years"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Interval {
    pub amount: u32,
    pub unit: IntervalUnit,
}

impl Interval {
    pub fn get_period_bounds(&self, now: chrono::DateTime<chrono::Utc>, offset: i32) -> (i64, i64) {
        use chrono::{Datelike, NaiveDate, NaiveTime};
        let local_now = now.with_timezone(&chrono::Local).date_naive();

        let amount_i32 = self.amount.max(1) as i32;
        let amount_i64 = self.amount.max(1) as i64;

        let reference_date = match self.unit {
            IntervalUnit::Days => local_now + chrono::Duration::days(offset as i64 * amount_i64),
            IntervalUnit::Weeks => {
                local_now + chrono::Duration::days(offset as i64 * amount_i64 * 7)
            }
            IntervalUnit::Months => {
                let mut m = local_now.month0() as i32 + offset * amount_i32;
                let mut y = local_now.year();
                while m < 0 {
                    m += 12;
                    y -= 1;
                }
                while m > 11 {
                    m -= 12;
                    y += 1;
                }
                NaiveDate::from_ymd_opt(y, (m as u32) + 1, 1).unwrap_or(local_now)
            }
            IntervalUnit::Years => {
                NaiveDate::from_ymd_opt(local_now.year() + offset * amount_i32, 1, 1)
                    .unwrap_or(local_now)
            }
        };

        let start_date = match self.unit {
            IntervalUnit::Days => {
                let epoch_days =
                    (reference_date - NaiveDate::from_ymd_opt(1970, 1, 1).unwrap()).num_days();
                let cycle = (epoch_days / amount_i64) * amount_i64;
                NaiveDate::from_ymd_opt(1970, 1, 1).unwrap() + chrono::Duration::days(cycle)
            }
            IntervalUnit::Weeks => {
                let days_since =
                    (reference_date - NaiveDate::from_ymd_opt(1970, 1, 5).unwrap()).num_days();
                let weeks = if days_since >= 0 {
                    days_since / 7
                } else {
                    (days_since - 6) / 7
                };
                let cycle = (weeks / amount_i64) * amount_i64;
                NaiveDate::from_ymd_opt(1970, 1, 5).unwrap() + chrono::Duration::days(cycle * 7)
            }
            IntervalUnit::Months => {
                let months = (reference_date.year() - 1970) * 12 + reference_date.month0() as i32;
                let cycle = (months / amount_i32) * amount_i32;
                let y = 1970 + cycle / 12;
                let m = (cycle % 12) as u32 + 1;
                NaiveDate::from_ymd_opt(y, m, 1).unwrap()
            }
            IntervalUnit::Years => {
                let years = reference_date.year() - 1970;
                let cycle = (years / amount_i32) * amount_i32;
                NaiveDate::from_ymd_opt(1970 + cycle, 1, 1).unwrap()
            }
        };

        let end_date = match self.unit {
            IntervalUnit::Days => start_date + chrono::Duration::days(amount_i64),
            IntervalUnit::Weeks => start_date + chrono::Duration::days(amount_i64 * 7),
            IntervalUnit::Months => {
                let m = start_date.month0() + self.amount.max(1);
                let y = start_date.year() + (m / 12) as i32;
                NaiveDate::from_ymd_opt(y, (m % 12) + 1, 1).unwrap()
            }
            IntervalUnit::Years => {
                NaiveDate::from_ymd_opt(start_date.year() + amount_i32, 1, 1).unwrap()
            }
        };

        let start_ts = crate::model::item::safe_local_to_utc(
            start_date,
            NaiveTime::from_hms_opt(0, 0, 0).unwrap(),
        )
        .timestamp();
        let end_ts = crate::model::item::safe_local_to_utc(
            end_date,
            NaiveTime::from_hms_opt(0, 0, 0).unwrap(),
        )
        .timestamp();
        (start_ts, end_ts)
    }

    pub fn format_short(&self) -> String {
        let unit_str = match self.unit {
            IntervalUnit::Days => "d",
            IntervalUnit::Weeks => "w",
            IntervalUnit::Months => "mo",
            IntervalUnit::Years => "y",
        };
        if self.amount == 1 {
            unit_str.to_string()
        } else {
            format!("{}{}", self.amount, unit_str)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Goal {
    pub goal_type: GoalType,
    pub target: u32,
    pub interval: Interval,
}

impl Goal {
    pub fn format_target_display(&self, target_str: &str) -> String {
        if target_str == "1" && self.interval.amount == 1 {
            match self.interval.unit {
                IntervalUnit::Days => rust_i18n::t!("goal_period_daily")
                    .to_string()
                    .to_lowercase(),
                IntervalUnit::Weeks => rust_i18n::t!("goal_period_weekly")
                    .to_string()
                    .to_lowercase(),
                IntervalUnit::Months => rust_i18n::t!("goal_period_monthly")
                    .to_string()
                    .to_lowercase(),
                IntervalUnit::Years => rust_i18n::t!("goal_period_yearly")
                    .to_string()
                    .to_lowercase(),
            }
        } else {
            format!("{}/{}", target_str, self.interval.format_short())
        }
    }
}

impl<'de> Deserialize<'de> for Goal {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum GoalFormat {
            Modern {
                goal_type: GoalType,
                target: u32,
                interval: Interval,
            },
            Legacy {
                goal_type: GoalType,
                target: u32,
                period: String,
            },
        }
        match GoalFormat::deserialize(deserializer)? {
            GoalFormat::Modern {
                goal_type,
                target,
                interval,
            } => Ok(Goal {
                goal_type,
                target,
                interval,
            }),
            GoalFormat::Legacy {
                goal_type,
                target,
                period,
            } => {
                let mut amount = 1;
                let unit = match period.to_lowercase().as_str() {
                    "daily" => IntervalUnit::Days,
                    "monthly" => IntervalUnit::Months,
                    "quarterly" => {
                        amount = 3;
                        IntervalUnit::Months
                    }
                    "halfyearly" | "semiannual" => {
                        amount = 6;
                        IntervalUnit::Months
                    }
                    "yearly" => IntervalUnit::Years,
                    _ => IntervalUnit::Weeks,
                };
                Ok(Goal {
                    goal_type,
                    target,
                    interval: Interval { amount, unit },
                })
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, EnumIter)]
#[serde(rename_all = "lowercase")]
pub enum PausedSortBehavior {
    #[default]
    Tiebreak,
    Top,
    None,
}

impl fmt::Display for PausedSortBehavior {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PausedSortBehavior::Tiebreak => write!(f, "Tie-breaker (within rank/date)"),
            PausedSortBehavior::Top => write!(f, "Top of list (above unstarted)"),
            PausedSortBehavior::None => write!(f, "Off (treat as unstarted)"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, EnumIter)]
pub enum LogLevel {
    #[default]
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl fmt::Display for LogLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LogLevel::Error => write!(f, "Error"),
            LogLevel::Warn => write!(f, "Warn"),
            LogLevel::Info => write!(f, "Info"),
            LogLevel::Debug => write!(f, "Debug"),
            LogLevel::Trace => write!(f, "Trace"),
        }
    }
}

impl LogLevel {
    pub const ALL: &'static [LogLevel] = &[
        LogLevel::Error,
        LogLevel::Warn,
        LogLevel::Info,
        LogLevel::Debug,
        LogLevel::Trace,
    ];

    pub fn to_level_filter(&self) -> log::LevelFilter {
        match self {
            LogLevel::Error => log::LevelFilter::Error,
            LogLevel::Warn => log::LevelFilter::Warn,
            LogLevel::Info => log::LevelFilter::Info,
            LogLevel::Debug => log::LevelFilter::Debug,
            LogLevel::Trace => log::LevelFilter::Trace,
        }
    }
}

fn default_true() -> bool {
    true
}

// Configuration version constant for migration handling
const CURRENT_CONFIG_VERSION: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskAction {
    OpenUrl,
    CopyUrl,
    ToggleDetails,
    CompleteAndShift,
    ToggleTimer,
    StopTimer,
    AddSession,
    IncreasePriority,
    DecreasePriority,
    Edit,
    Yank,
    CreateSubtask,
    DuplicateTree,
    Promote,
    Move,
    Cancel,
    EndRecurrence,
    Delete,
    DeleteTree,
    Restore,
    OpenLocations,
    OpenCoordinates,
    TogglePin,
    Focus,
    EditTree,
    CompleteTree,
    BrowseRelations,
}

impl TaskAction {
    pub const ALL: &'static [TaskAction] = &[
        TaskAction::OpenUrl,         // First - link out
        TaskAction::CopyUrl,         // Second - copy link
        TaskAction::OpenCoordinates, // Third - single coordinates
        TaskAction::OpenLocations,   // Fourth - multiple coordinates (GPX)
        TaskAction::ToggleDetails,
        TaskAction::CompleteAndShift,
        TaskAction::ToggleTimer,
        TaskAction::StopTimer,
        TaskAction::AddSession,
        TaskAction::IncreasePriority,
        TaskAction::DecreasePriority,
        TaskAction::Edit,
        TaskAction::EditTree,
        TaskAction::Yank,
        TaskAction::CreateSubtask,
        TaskAction::TogglePin,
        TaskAction::DuplicateTree,
        TaskAction::Promote,
        TaskAction::Move,
        TaskAction::Cancel,
        TaskAction::EndRecurrence,
        TaskAction::Delete,
        TaskAction::DeleteTree,
        TaskAction::Restore,
        TaskAction::Focus,
        TaskAction::CompleteTree,
        TaskAction::BrowseRelations,
    ];

    pub fn label(&self) -> String {
        match self {
            TaskAction::CompleteAndShift => rust_i18n::t!("action_complete_and_shift").to_string(),
            TaskAction::ToggleDetails => rust_i18n::t!("show_details").to_string(),
            TaskAction::ToggleTimer => rust_i18n::t!("start_task").to_string(),
            TaskAction::StopTimer => rust_i18n::t!("stop_reset").to_string(),
            TaskAction::AddSession => rust_i18n::t!("help_metadata_log_time").to_string(),
            TaskAction::IncreasePriority => rust_i18n::t!("increase_priority").to_string(),
            TaskAction::DecreasePriority => rust_i18n::t!("menu_decrease_prio").to_string(),
            TaskAction::Edit => rust_i18n::t!("edit").to_string(),
            TaskAction::Yank => rust_i18n::t!("yank_copy_id").to_string(),
            TaskAction::CreateSubtask => rust_i18n::t!("create_subtask").to_string(),
            TaskAction::DuplicateTree => rust_i18n::t!("duplicate_task").to_string(),
            TaskAction::Promote => rust_i18n::t!("promote_remove_parent").to_string(),
            TaskAction::Move => rust_i18n::t!("menu_move").to_string(),
            TaskAction::Cancel => rust_i18n::t!("cancel").to_string(),
            TaskAction::EndRecurrence => rust_i18n::t!("end_recurrence").to_string(),
            TaskAction::Delete => rust_i18n::t!("delete").to_string(),
            TaskAction::DeleteTree => rust_i18n::t!("delete_task_tree").to_string(),
            TaskAction::Restore => rust_i18n::t!("action_restore").to_string(),
            TaskAction::OpenLocations => rust_i18n::t!("action_open_locations").to_string(),
            TaskAction::OpenCoordinates => rust_i18n::t!("open_coordinates").to_string(),
            TaskAction::OpenUrl => rust_i18n::t!("open_url").to_string(),
            TaskAction::CopyUrl => rust_i18n::t!("copy_url").to_string(),
            TaskAction::TogglePin => rust_i18n::t!("action_toggle_pin").to_string(),
            TaskAction::Focus => rust_i18n::t!("focus_hide_others").to_string(),
            TaskAction::EditTree => rust_i18n::t!("edit_tree_title").to_string(),
            TaskAction::CompleteTree => rust_i18n::t!("action_complete_tree").to_string(),
            TaskAction::BrowseRelations => rust_i18n::t!("jump_to_related_task").to_string(),
        }
    }

    pub fn search_aliases(&self) -> &'static [&'static str] {
        match self {
            TaskAction::ToggleDetails => &["l", "details"],
            TaskAction::CompleteAndShift => &["r", "rep", "repeat"],
            TaskAction::ToggleTimer => &["s", "start", "pause"],
            TaskAction::StopTimer => &["stop"],
            TaskAction::AddSession => &["t", "log"],
            TaskAction::IncreasePriority => &["+", "up"],
            TaskAction::DecreasePriority => &["-", "down"],
            TaskAction::Edit => &["e"],
            TaskAction::EditTree => &["tree", "edit"],
            TaskAction::Yank => &["y", "copy"],
            TaskAction::TogglePin => &["p", "pin"],
            TaskAction::CreateSubtask => &["c", "sub"],
            TaskAction::DuplicateTree => &["d", "dup"],
            TaskAction::CompleteTree => &["tree", "complete"],
            TaskAction::Promote => &["<", "outdent"],
            TaskAction::Move => &["m"],
            TaskAction::Cancel => &["x"],
            TaskAction::EndRecurrence => &["u", "until", "end"],
            TaskAction::Delete | TaskAction::DeleteTree => &["del", "rm"],
            TaskAction::Restore => &["un", "undelete"],
            TaskAction::OpenUrl => &["o", "url", "link"],
            TaskAction::CopyUrl => &["copy", "link", "url"],
            TaskAction::OpenCoordinates | TaskAction::OpenLocations => &["g", "map"],
            TaskAction::Focus => &["f", "focus"],
            TaskAction::BrowseRelations => &["l", "link", "relation", "wiki"],
        }
    }

    /// Returns the direct keyboard shortcut for this action in Normal mode, if any.
    pub fn shortcut(&self) -> Option<&'static str> {
        match self {
            TaskAction::ToggleTimer => Some("s"),
            TaskAction::StopTimer => Some("S"),
            TaskAction::AddSession => Some("t"),
            TaskAction::IncreasePriority => Some("+"),
            TaskAction::DecreasePriority => Some("-"),
            TaskAction::Edit => Some("e"),
            TaskAction::EditTree => Some("Ctrl+E"),
            TaskAction::Yank => Some("y"),
            TaskAction::CreateSubtask => Some("C"),
            TaskAction::TogglePin => Some("p"),
            TaskAction::DuplicateTree => Some("D"),
            TaskAction::Promote => Some("<"),
            TaskAction::Move => Some("m"),
            TaskAction::Cancel => Some("x"),
            // No default key (X is taken by export); reachable via the action
            // menu and bindable in settings like any other action.
            TaskAction::EndRecurrence => None,
            TaskAction::Delete => Some("Del"),
            TaskAction::DeleteTree => Some("Ctrl+Del"),
            TaskAction::Restore => None,
            TaskAction::Focus => Some("f"),
            TaskAction::CompleteAndShift => Some("Shift+Space"),
            TaskAction::CompleteTree => Some("Shift+Space"),
            TaskAction::OpenUrl => Some("o"),
            TaskAction::CopyUrl => None,
            TaskAction::ToggleDetails => None,
            TaskAction::BrowseRelations => Some("L"),
            TaskAction::OpenCoordinates | TaskAction::OpenLocations => None,
        }
    }
}

/// How typed dates (e.g. `due:01/02/2026`) are interpreted when creating or
/// editing tasks.
/// - `Auto`: follow the language's format (ISO 8601 is always accepted too)
/// - `Ymd` / `Dmy` / `Mdy` / `Ydm` / `Myd` / `Dym`: explicit digit order
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, EnumIter)]
#[serde(rename_all = "lowercase")]
pub enum DateFormat {
    #[default]
    Auto,
    Ymd,
    Dmy,
    Mdy,
    Ydm,
    Myd,
    Dym,
}

impl DateFormat {
    /// Stable machine-readable name (matches the TOML representation).
    pub fn name(&self) -> &'static str {
        match self {
            DateFormat::Auto => "auto",
            DateFormat::Ymd => "ymd",
            DateFormat::Dmy => "dmy",
            DateFormat::Mdy => "mdy",
            DateFormat::Ydm => "ydm",
            DateFormat::Myd => "myd",
            DateFormat::Dym => "dym",
        }
    }

    /// Chrono format strings for this setting, in order of preference.
    /// Both `-` and `/` separators are accepted. `Auto` adds nothing: the
    /// locale format applies.
    pub fn chrono_formats(&self) -> Vec<&'static str> {
        match self {
            DateFormat::Auto => Vec::new(),
            DateFormat::Ymd => vec!["%Y-%m-%d", "%Y/%m/%d"],
            DateFormat::Dmy => vec!["%d-%m-%Y", "%d/%m/%Y"],
            DateFormat::Mdy => vec!["%m-%d-%Y", "%m/%d/%Y"],
            DateFormat::Ydm => vec!["%Y-%d-%m", "%Y/%d/%m"],
            DateFormat::Myd => vec!["%m-%Y-%d", "%m/%Y/%d"],
            DateFormat::Dym => vec!["%d-%Y-%m", "%d/%Y/%m"],
        }
    }
}

impl fmt::Display for DateFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let key = match self {
            DateFormat::Auto => "date_format_auto",
            DateFormat::Ymd => "date_format_ymd",
            DateFormat::Dmy => "date_format_dmy",
            DateFormat::Mdy => "date_format_mdy",
            DateFormat::Ydm => "date_format_ydm",
            DateFormat::Myd => "date_format_myd",
            DateFormat::Dym => "date_format_dym",
        };
        write!(f, "{}", rust_i18n::t!(key))
    }
}

impl std::str::FromStr for DateFormat {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s.trim().to_lowercase().as_str() {
            "auto" => DateFormat::Auto,
            "ymd" => DateFormat::Ymd,
            "dmy" => DateFormat::Dmy,
            "mdy" => DateFormat::Mdy,
            "ydm" => DateFormat::Ydm,
            "myd" => DateFormat::Myd,
            "dym" => DateFormat::Dym,
            _ => return Err(()),
        })
    }
}

/// Which calendar system dates are displayed in and typed as. Storage and
/// CalDAV sync always stay Gregorian (iCalendar); this only changes how
/// dates are shown and parsed in the clients. Synced across devices like
/// `date_format`.
/// - `Gregorian`: the default, canonical iCalendar dates
/// - `Jalali`: Solar Hijri (Iran, Afghanistan)
/// - `Roc`: Republic of China / Minguo (Taiwan), year = Gregorian - 1911
/// - `Buddhist`: Thai solar calendar, year = Gregorian + 543
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, EnumIter)]
#[serde(rename_all = "lowercase")]
pub enum CalendarSystem {
    #[default]
    Gregorian,
    Jalali,
    Roc,
    Buddhist,
}

impl CalendarSystem {
    /// Stable machine-readable name (matches the TOML representation).
    pub fn name(&self) -> &'static str {
        match self {
            CalendarSystem::Gregorian => "gregorian",
            CalendarSystem::Jalali => "jalali",
            CalendarSystem::Roc => "roc",
            CalendarSystem::Buddhist => "buddhist",
        }
    }
}

impl fmt::Display for CalendarSystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let key = match self {
            CalendarSystem::Gregorian => "calendar_system_gregorian",
            CalendarSystem::Jalali => "calendar_system_jalali",
            CalendarSystem::Roc => "calendar_system_roc",
            CalendarSystem::Buddhist => "calendar_system_buddhist",
        };
        write!(f, "{}", rust_i18n::t!(key))
    }
}

impl std::str::FromStr for CalendarSystem {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s.trim().to_lowercase().as_str() {
            "gregorian" => CalendarSystem::Gregorian,
            "jalali" => CalendarSystem::Jalali,
            "roc" => CalendarSystem::Roc,
            "buddhist" => CalendarSystem::Buddhist,
            _ => return Err(()),
        })
    }
}

/// Controls the priority order of task sorting within the "urgent" bucket (rank 1-3).
/// This determines which criterion (urgent priority, started status, or due soon) takes precedence.
/// - `UrgentStartedDue`: Urgent tasks first, then started, then due soon
/// - `UrgentDueStarted`: Urgent tasks first, then due soon, then started
/// - `StartedUrgentDue`: Started tasks first, then urgent, then due soon
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, EnumIter)]
pub enum SortPreset {
    #[default]
    UrgentStartedDue,
    UrgentDueStarted,
    StartedUrgentDue,
}

impl fmt::Display for SortPreset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SortPreset::UrgentStartedDue => write!(f, "Urgent > Ongoing > Due Soon"),
            SortPreset::UrgentDueStarted => write!(f, "Urgent > Due Soon > Ongoing"),
            SortPreset::StartedUrgentDue => write!(f, "Ongoing > Urgent > Due Soon"),
        }
    }
}

impl std::str::FromStr for SortPreset {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "Urgent > Started > Due Soon" | "Urgent > Ongoing > Due Soon" => {
                Ok(SortPreset::UrgentStartedDue)
            }
            "Urgent > Due Soon > Started" | "Urgent > Due Soon > Ongoing" => {
                Ok(SortPreset::UrgentDueStarted)
            }
            "Started > Urgent > Due Soon" | "Ongoing > Urgent > Due Soon" => {
                Ok(SortPreset::StartedUrgentDue)
            }
            _ => Err(()),
        }
    }
}

fn default_pinned_actions() -> Vec<TaskAction> {
    vec![
        TaskAction::OpenUrl, // First action - open URL
        TaskAction::OpenCoordinates,
        TaskAction::ToggleDetails,
        TaskAction::ToggleTimer,
        TaskAction::IncreasePriority,
        TaskAction::DecreasePriority,
        TaskAction::Cancel,
        TaskAction::Edit,
        TaskAction::EditTree,
        TaskAction::Yank,
        TaskAction::CreateSubtask,
        TaskAction::Focus,
    ]
}

pub fn set_locale_with_fallback(locale: &str) {
    let available = rust_i18n::available_locales!();
    if available.iter().any(|l| l == locale) {
        rust_i18n::set_locale(locale);
    } else if let Some(primary) = locale.split(&['_', '-'][..]).next() {
        if available.iter().any(|l| l == primary) {
            rust_i18n::set_locale(primary);
        } else {
            rust_i18n::set_locale(locale);
        }
    } else {
        rust_i18n::set_locale(locale);
    }
    crate::model::parser::rebuild_lexicon();
}

pub fn init_locale(ctx: &dyn crate::context::AppContext) {
    // Initialize locale using the persistent config if present, otherwise fall back
    // to the system locale (primary language subtag). Android will pass its locale
    // at startup via UniFFI so this will pick that up if it's saved in the Config.
    let config = Config::load(ctx).unwrap_or_default();
    if let Some(lang) = config.language {
        set_locale_with_fallback(&lang);
    } else if let Some(sys_lang) = sys_locale::get_locale() {
        set_locale_with_fallback(&sys_lang);
    } else {
        crate::model::parser::rebuild_lexicon();
    }
}

fn default_urgent_days() -> u32 {
    1
}
fn default_urgent_prio() -> u8 {
    1
}

fn default_start_grace_period() -> u32 {
    1
}

fn default_priority() -> u8 {
    5
}

fn default_auto_remind() -> bool {
    true
}

fn default_location_radius_m() -> u32 {
    300
}
fn default_remind_time() -> String {
    "08:00".to_string()
}
fn default_snooze_1() -> u32 {
    60
}
fn default_snooze_2() -> u32 {
    1440
}

fn default_create_events() -> bool {
    false
}

fn default_delete_events_on_completion() -> bool {
    false
}

fn default_max_done_roots() -> usize {
    20
}

fn default_max_done_subtasks() -> usize {
    5
}

// Quick Filter defaults
fn default_quick_filter_term() -> String {
    "is:ready".to_string()
}
fn default_quick_filter_icon() -> String {
    "f0fa9".to_string()
}

// Default trash retention moved to advanced settings; default shortened to 14 days.
fn default_trash_retention() -> u32 {
    14
}

fn default_duration_goal_mins() -> u32 {
    60
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, EnumIter)]
pub enum AppTheme {
    #[default]
    RustyDark,
    Random,
    Light,
    Dark,
    Dracula,
    Nord,
    SolarizedLight,
    SolarizedDark,
    GruvboxLight,
    GruvboxDark,
    CatppuccinLatte,
    CatppuccinFrappe,
    CatppuccinMacchiato,
    CatppuccinMocha,
    TokyoNight,
    TokyoNightStorm,
    TokyoNightLight,
    KanagawaWave,
    KanagawaDragon,
    KanagawaLotus,
    Moonfly,
    Nightfly,
    Oxocarbon,
    Ferra,
}

impl AppTheme {
    pub fn is_dark(&self) -> bool {
        !matches!(
            self,
            AppTheme::Light
                | AppTheme::SolarizedLight
                | AppTheme::GruvboxLight
                | AppTheme::CatppuccinLatte
                | AppTheme::TokyoNightLight
        )
    }
}

impl fmt::Display for AppTheme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppTheme::RustyDark => write!(f, "Rusty Dark"),
            AppTheme::Random => write!(f, "Random"),
            AppTheme::Light => write!(f, "Light"),
            AppTheme::Dark => write!(f, "Dark"),
            AppTheme::Dracula => write!(f, "Dracula"),
            AppTheme::Nord => write!(f, "Nord"),
            AppTheme::SolarizedLight => write!(f, "Solarized Light"),
            AppTheme::SolarizedDark => write!(f, "Solarized Dark"),
            AppTheme::GruvboxLight => write!(f, "Gruvbox Light"),
            AppTheme::GruvboxDark => write!(f, "Gruvbox Dark"),
            AppTheme::CatppuccinLatte => write!(f, "Catppuccin Latte"),
            AppTheme::CatppuccinFrappe => write!(f, "Catppuccin Frappé"),
            AppTheme::CatppuccinMacchiato => write!(f, "Catppuccin Macchiato"),
            AppTheme::CatppuccinMocha => write!(f, "Catppuccin Mocha"),
            AppTheme::TokyoNight => write!(f, "Tokyo Night"),
            AppTheme::TokyoNightStorm => write!(f, "Tokyo Night Storm"),
            AppTheme::TokyoNightLight => write!(f, "Tokyo Night Light"),
            AppTheme::KanagawaWave => write!(f, "Kanagawa Wave"),
            AppTheme::KanagawaDragon => write!(f, "Kanagawa Dragon"),
            AppTheme::KanagawaLotus => write!(f, "Kanagawa Lotus"),
            AppTheme::Moonfly => write!(f, "Moonfly"),
            AppTheme::Nightfly => write!(f, "Nightfly"),
            AppTheme::Oxocarbon => write!(f, "Oxocarbon"),
            AppTheme::Ferra => write!(f, "Ferra"),
        }
    }
}

/// The authentication scheme used against the CalDAV server.
///
/// `basic` (default) uses username/password with HTTP Basic/Digest;
/// `bearer` sends a static or command-produced token; `oidc` signs in
/// through an OpenID Connect provider and keeps the token refreshed
/// (issue #118).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum AuthMode {
    #[default]
    Basic,
    Bearer,
    Oidc,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    /// IMPORTANT FOR DEVELOPERS:
    /// If you add a new action to `default_pinned_actions()` or modify a default
    /// collection that existing users should inherit, you MUST increment
    /// `CURRENT_CONFIG_VERSION` and add a migration step in `Config::load()`.
    /// Otherwise, existing users' saved configs will override your new defaults.
    pub config_version: u32,

    /// Directory for local data files (journal, local calendars, locks).
    /// When set, overrides the XDG default (`~/.local/share/cfait`). Useful for
    /// placing data inside a sync folder (e.g. syncthing). Config and cache
    /// directories are not affected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_dir: Option<String>,

    pub url: String,
    /// Per-device alternate CalDAV address reachable on the local network
    /// (e.g. `https://192.168.1.10:5232`). Preferred over `url` whenever it is
    /// reachable, so clients keep syncing on the LAN without a VPN tunnel.
    /// Never synced across devices.
    pub local_url: String,
    /// This device's current location: a location reference, either a place
    /// name (`home`, resolved through its alias coordinates) or raw
    /// coordinates (`geo:50.1,4.2`). Used by `geo:here` on desktop, the
    /// nearby filter, and desktop location-reminder evaluation.
    /// Never synced across devices: each device has its own position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_location: Option<String>,
    pub username: String,

    #[serde(skip_serializing)]
    pub password: String,

    /// Shell command that prints the CalDAV password (e.g. `pass show cfait`).
    /// Takes precedence over the OS keyring; its output is never stored.
    /// In `bearer` auth mode this command prints the bearer token instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password_command: Option<String>,

    /// Authentication scheme (basic / bearer / oidc).
    #[serde(default)]
    pub auth_mode: AuthMode,

    /// OIDC issuer URL (e.g. `https://accounts.example.com`), used for
    /// discovery when `auth_mode` is `oidc`.
    #[serde(default)]
    pub oidc_issuer: String,

    /// OIDC client id registered with the provider.
    #[serde(default)]
    pub oidc_client_id: String,

    /// Optional OIDC scope; `None` lets the provider use its default
    /// (usually `openid`).
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oidc_scope: Option<String>,

    /// Optional shell command that prints the OIDC client secret
    /// (confidential clients only); its output is never stored.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oidc_client_secret_command: Option<String>,

    /// Runtime-only flag: the in-memory password is confirmed to live outside
    /// the config file (fetched from or written to the keyring, or owned by
    /// `password_command`). `save()` strips the plaintext line only when true.
    #[serde(skip)]
    pub password_persisted_elsewhere: bool,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls_client_cert_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls_client_key_path: Option<String>,

    pub allow_insecure_certs: bool,
    pub disabled_calendars: Vec<String>,
    pub default_calendar: Option<String>,
    pub enable_local_mode: bool,
    pub hide_completed: bool,
    pub strikethrough_completed: bool,
    /// Per-device: dim the whole row (title, tags, date) of a task whose start
    /// is in the future, so it reads as "not yet due" at a glance. Never synced.
    pub dim_future_tasks: bool,
    /// Per-device: celebrate completing a task (confetti overlay in the GUI,
    /// confetti + haptic on Android, terminal bell in the TUI). Never synced.
    pub celebrate_completions: bool,
    pub hide_fully_completed_tags: bool,
    pub hide_aliases_in_sidebar: bool,
    pub show_inline_descriptions: bool,
    /// Per-device: draw inline images (standalone `![alt](target)` lines) in the
    /// TUI journal body. Never synced — it depends on the terminal in use.
    pub show_images: bool,
    /// Per-device ceiling for retained inline attachments (bytes of the
    /// `data:` URI payload). Above the inline cap payloads spill to disk; above
    /// this ceiling they are dropped and the item becomes read-only so no save
    /// can overwrite the server copy with a stripped description. Never synced.
    /// Raising it increases memory/disk exposure to a malicious server.
    pub max_attachment_bytes: u64,
    pub ui_scale: f32,
    pub sort_cutoff_days: Option<u32>,
    /// When `true`, rank-4 (standard tasks with a due date within the cutoff) are sorted
    /// by priority first, then by due date.  Default is `false` (date-first).
    pub sort_standard_by_priority: bool,
    pub paused_sort_behavior: PausedSortBehavior,
    pub sort_tiebreak_recent: bool,
    /// Priority order for sorting tasks within the urgent/due soon/started ranks.
    /// See `SortPreset` enum for available options.
    pub sort_preset: SortPreset,
    pub theme: AppTheme,

    // Optional language/locale selection. None = use system default.
    pub language: Option<String>,
    pub first_day_of_week: FirstDayOfWeek,
    /// How typed dates are interpreted when creating/editing tasks.
    /// `Auto` follows the language; the other variants force an explicit order.
    pub date_format: DateFormat,
    /// Which calendar system dates are displayed in and typed as.
    /// Storage and sync always stay Gregorian; this is display/input only.
    pub calendar_system: CalendarSystem,
    pub urgent_days_horizon: u32,
    pub urgent_priority_threshold: u8,
    pub default_priority: u8,
    pub start_grace_period_days: u32,
    pub auto_reminders: bool,
    pub default_reminder_time: String, // Format "HH:MM"
    pub snooze_short_mins: u32,
    pub snooze_long_mins: u32,
    pub create_events_for_tasks: bool,
    pub delete_events_on_completion: bool,
    pub auto_refresh_interval_mins: u32,

    // Default retention for local trash. This setting has been moved to the
    // Advanced Settings UI; default value reduced to 14 days.
    pub trash_retention_days: u32, // Integer: Days to keep items in local trash before permanent delete. 0 to disable trash.
    pub default_duration_goal_mins: u32,
    pub sessions_count_as_completions: bool,
    pub max_done_roots: usize,
    pub max_done_subtasks: usize,
    pub show_ongoing_notifications: bool,
    pub show_priority_numbers: bool,
    pub pinned_actions: Vec<TaskAction>,
    pub quick_filter_term: String,
    pub quick_filter_icon: String,
    pub show_quick_filter: bool,
    pub show_calendars_tab: bool,
    pub show_tags_tab: bool,
    pub show_locations_tab: bool,
    pub show_goals_tab: bool,
    pub show_journal_tab: bool,
    pub show_task_goals_in_sidebar: bool,
    pub show_undo_snackbar: bool,
    pub sidebar_is_hidden: bool,
    pub blur_when_unfocused: bool,
    pub description_editor: String,

    // Logging level for both file and terminal output
    pub log_level: LogLevel,

    // Maps are typically at the end in TOML
    pub hidden_calendars: Vec<String>,
    pub collection_order: Vec<String>,
    pub tag_aliases: HashMap<String, Vec<String>>,
    pub goals: HashMap<String, Goal>,
    /// Default radius (meters) for location reminders without an explicit one.
    pub default_location_radius_m: u32,
    /// Master switch for location-based reminder evaluation (mobile).
    pub location_reminders_enabled: bool,

    // UI State
    pub expanded_tags: Vec<String>,
    pub expanded_locations: Vec<String>,
    pub sync_settings: bool,
    pub settings_updated_at: i64,
    pub window_width: f32,
    pub window_height: f32,
    /// Whether the GUI window was maximized when the app last exited. Restored
    /// on launch so a maximized window doesn't re-open as an oversized normal
    /// window (https://github.com/trougnouf/cfait/issues/19).
    pub window_maximized: bool,
    pub sort_collections_by_size: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct SyncableConfig {
    #[serde(default)]
    pub default_calendar: Option<String>,
    #[serde(default)]
    pub disabled_calendars: Vec<String>,
    #[serde(default)]
    pub collection_order: Vec<String>,
    #[serde(default)]
    pub tag_aliases: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub goals: HashMap<String, Goal>,
    #[serde(default)]
    pub hide_completed: bool,
    #[serde(default)]
    pub hide_fully_completed_tags: bool,
    #[serde(default)]
    pub hide_aliases_in_sidebar: bool,
    #[serde(default = "default_true")]
    pub show_inline_descriptions: bool,
    #[serde(default)]
    pub sort_cutoff_days: Option<u32>,
    #[serde(default)]
    pub sort_standard_by_priority: bool,
    #[serde(default)]
    pub paused_sort_behavior: PausedSortBehavior,
    #[serde(default)]
    pub sort_tiebreak_recent: bool,
    #[serde(default)]
    pub sort_preset: SortPreset,
    #[serde(default = "default_urgent_days")]
    pub urgent_days_horizon: u32,
    #[serde(default = "default_urgent_prio")]
    pub urgent_priority_threshold: u8,
    #[serde(default = "default_priority")]
    pub default_priority: u8,
    #[serde(default = "default_start_grace_period")]
    pub start_grace_period_days: u32,
    #[serde(default = "default_auto_remind")]
    pub auto_reminders: bool,
    #[serde(default = "default_remind_time")]
    pub default_reminder_time: String,
    #[serde(default = "default_snooze_1")]
    pub snooze_short_mins: u32,
    #[serde(default = "default_snooze_2")]
    pub snooze_long_mins: u32,
    #[serde(default = "default_create_events")]
    pub create_events_for_tasks: bool,
    #[serde(default = "default_delete_events_on_completion")]
    pub delete_events_on_completion: bool,
    #[serde(default = "default_trash_retention")]
    pub trash_retention_days: u32,
    #[serde(default = "default_duration_goal_mins")]
    pub default_duration_goal_mins: u32,
    #[serde(default)]
    pub sessions_count_as_completions: bool,
    #[serde(default = "default_location_radius_m")]
    pub default_location_radius_m: u32,
    #[serde(default = "default_true")]
    pub location_reminders_enabled: bool,
    #[serde(default = "default_max_done_roots")]
    pub max_done_roots: usize,
    #[serde(default = "default_max_done_subtasks")]
    pub max_done_subtasks: usize,
    #[serde(default = "default_true")]
    pub show_ongoing_notifications: bool,
    #[serde(default = "default_true")]
    pub show_priority_numbers: bool,
    #[serde(default = "default_pinned_actions")]
    pub pinned_actions: Vec<TaskAction>,
    #[serde(default = "default_quick_filter_term")]
    pub quick_filter_term: String,
    #[serde(default = "default_quick_filter_icon")]
    pub quick_filter_icon: String,
    #[serde(default = "default_true")]
    pub show_quick_filter: bool,
    #[serde(default = "default_true")]
    pub show_calendars_tab: bool,
    #[serde(default = "default_true")]
    pub show_tags_tab: bool,
    #[serde(default = "default_true")]
    pub show_locations_tab: bool,
    #[serde(default = "default_true")]
    pub show_goals_tab: bool,
    #[serde(default = "default_true")]
    pub show_journal_tab: bool,
    #[serde(default = "default_true")]
    pub show_task_goals_in_sidebar: bool,
    #[serde(default = "default_true")]
    pub show_undo_snackbar: bool,
    #[serde(default)]
    pub blur_when_unfocused: bool,
    #[serde(default = "default_true")]
    pub sort_collections_by_size: bool,
    #[serde(default)]
    pub first_day_of_week: FirstDayOfWeek,
    #[serde(default)]
    pub date_format: DateFormat,
    #[serde(default)]
    pub calendar_system: CalendarSystem,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct SettingsPayload {
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub config: SyncableConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            config_version: CURRENT_CONFIG_VERSION,
            data_dir: None,
            url: String::new(),
            local_url: String::new(),
            current_location: None,
            username: String::new(),
            password: String::new(),
            password_command: None,
            auth_mode: AuthMode::default(),
            oidc_issuer: String::new(),
            oidc_client_id: String::new(),
            oidc_scope: None,
            oidc_client_secret_command: None,
            password_persisted_elsewhere: false,
            tls_client_cert_path: None,
            tls_client_key_path: None,
            default_calendar: None,
            enable_local_mode: true,
            allow_insecure_certs: false,
            hidden_calendars: Vec::new(),
            collection_order: Vec::new(),
            disabled_calendars: Vec::new(),
            hide_completed: false,
            hide_fully_completed_tags: true,
            hide_aliases_in_sidebar: true,
            show_inline_descriptions: true,
            show_images: true,
            max_attachment_bytes: 256 * 1024 * 1024,
            ui_scale: 1.0,
            sort_cutoff_days: Some(30),
            sort_standard_by_priority: false,
            paused_sort_behavior: PausedSortBehavior::default(),
            sort_tiebreak_recent: true,
            sort_preset: SortPreset::default(),
            tag_aliases: HashMap::new(),
            language: None,
            theme: AppTheme::default(),
            urgent_days_horizon: 1,
            urgent_priority_threshold: 1,
            default_priority: 5,
            start_grace_period_days: 1,
            auto_reminders: true,
            default_reminder_time: "08:00".to_string(),
            snooze_short_mins: 60,
            snooze_long_mins: 1440,
            create_events_for_tasks: false,
            delete_events_on_completion: false,
            auto_refresh_interval_mins: 30,
            trash_retention_days: 14,
            default_duration_goal_mins: 60,
            sessions_count_as_completions: false,
            strikethrough_completed: false,
            dim_future_tasks: false,
            celebrate_completions: true,
            max_done_roots: 20,
            max_done_subtasks: 5,
            show_ongoing_notifications: true,
            show_priority_numbers: true,
            pinned_actions: default_pinned_actions(),
            quick_filter_term: "is:ready".to_string(),
            quick_filter_icon: "f0fa9".to_string(),
            show_quick_filter: true,
            show_calendars_tab: true,
            show_tags_tab: true,
            show_locations_tab: true,
            show_goals_tab: true,
            show_journal_tab: true,
            show_task_goals_in_sidebar: true,
            show_undo_snackbar: true,
            blur_when_unfocused: false,
            sidebar_is_hidden: false,
            first_day_of_week: FirstDayOfWeek::default(),
            date_format: DateFormat::default(),
            calendar_system: CalendarSystem::default(),
            description_editor: String::new(),
            log_level: LogLevel::Warn,
            expanded_tags: vec!["j:pages".to_string()],
            expanded_locations: Vec::new(),
            sync_settings: true,
            settings_updated_at: 0,
            goals: HashMap::new(),
            default_location_radius_m: 300,
            location_reminders_enabled: true,
            window_width: 1024.0,
            window_height: 768.0,
            window_maximized: false,
            sort_collections_by_size: true,
        }
    }
}

/// Extract the lowercase hostname from a CalDAV URL.
///
/// Strips the scheme, any userinfo, the port, and the path. Returns `None`
/// when nothing host-like remains (e.g. an empty or path-only URL).
fn host_of(url: &str) -> Option<String> {
    let without_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let authority = without_scheme.split('/').next()?;
    let authority = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority);
    let host = if let Some(rest) = authority.strip_prefix('[') {
        // IPv6 literal: [::1]:8080
        rest.split(']').next()?
    } else {
        authority.split(':').next()?
    };
    let host = host.to_lowercase();
    if host.is_empty() { None } else { Some(host) }
}

impl Config {
    pub fn get_syncable(&self) -> SyncableConfig {
        SyncableConfig {
            default_calendar: self.default_calendar.clone(),
            disabled_calendars: self.disabled_calendars.clone(),
            collection_order: self.collection_order.clone(),
            tag_aliases: self.tag_aliases.clone(),
            goals: self.goals.clone(),
            hide_completed: self.hide_completed,
            hide_fully_completed_tags: self.hide_fully_completed_tags,
            hide_aliases_in_sidebar: self.hide_aliases_in_sidebar,
            show_inline_descriptions: self.show_inline_descriptions,
            sort_cutoff_days: self.sort_cutoff_days,
            sort_standard_by_priority: self.sort_standard_by_priority,
            paused_sort_behavior: self.paused_sort_behavior,
            sort_tiebreak_recent: self.sort_tiebreak_recent,
            sort_preset: self.sort_preset,
            urgent_days_horizon: self.urgent_days_horizon,
            urgent_priority_threshold: self.urgent_priority_threshold,
            default_priority: self.default_priority,
            start_grace_period_days: self.start_grace_period_days,
            auto_reminders: self.auto_reminders,
            default_reminder_time: self.default_reminder_time.clone(),
            snooze_short_mins: self.snooze_short_mins,
            snooze_long_mins: self.snooze_long_mins,
            create_events_for_tasks: self.create_events_for_tasks,
            delete_events_on_completion: self.delete_events_on_completion,
            trash_retention_days: self.trash_retention_days,
            default_duration_goal_mins: self.default_duration_goal_mins,
            sessions_count_as_completions: self.sessions_count_as_completions,
            default_location_radius_m: self.default_location_radius_m,
            location_reminders_enabled: self.location_reminders_enabled,
            max_done_roots: self.max_done_roots,
            max_done_subtasks: self.max_done_subtasks,
            show_ongoing_notifications: self.show_ongoing_notifications,
            show_priority_numbers: self.show_priority_numbers,
            pinned_actions: self.pinned_actions.clone(),
            quick_filter_term: self.quick_filter_term.clone(),
            quick_filter_icon: self.quick_filter_icon.clone(),
            show_quick_filter: self.show_quick_filter,
            show_calendars_tab: self.show_calendars_tab,
            show_tags_tab: self.show_tags_tab,
            show_locations_tab: self.show_locations_tab,
            show_goals_tab: self.show_goals_tab,
            show_journal_tab: self.show_journal_tab,
            show_task_goals_in_sidebar: self.show_task_goals_in_sidebar,
            show_undo_snackbar: self.show_undo_snackbar,
            blur_when_unfocused: self.blur_when_unfocused,
            sort_collections_by_size: self.sort_collections_by_size,
            first_day_of_week: self.first_day_of_week,
            date_format: self.date_format,
            calendar_system: self.calendar_system,
        }
    }

    pub fn apply_syncable(&mut self, sync: SyncableConfig) {
        // Only overwrite the default calendar if the sync payload contains one,
        // protecting against downgrades from older clients missing this field.
        if sync.default_calendar.is_some() {
            self.default_calendar = sync.default_calendar;
        }
        self.disabled_calendars = sync.disabled_calendars;
        self.collection_order = sync.collection_order;
        self.tag_aliases = sync.tag_aliases;
        self.goals = sync.goals;
        self.hide_completed = sync.hide_completed;
        self.hide_fully_completed_tags = sync.hide_fully_completed_tags;
        self.hide_aliases_in_sidebar = sync.hide_aliases_in_sidebar;
        self.show_inline_descriptions = sync.show_inline_descriptions;
        self.sort_cutoff_days = sync.sort_cutoff_days;
        self.sort_standard_by_priority = sync.sort_standard_by_priority;
        self.paused_sort_behavior = sync.paused_sort_behavior;
        self.sort_tiebreak_recent = sync.sort_tiebreak_recent;
        self.sort_preset = sync.sort_preset;
        self.urgent_days_horizon = sync.urgent_days_horizon;
        self.urgent_priority_threshold = sync.urgent_priority_threshold;
        self.default_priority = sync.default_priority;
        self.start_grace_period_days = sync.start_grace_period_days;
        self.auto_reminders = sync.auto_reminders;
        self.default_reminder_time = sync.default_reminder_time;
        self.snooze_short_mins = sync.snooze_short_mins;
        self.snooze_long_mins = sync.snooze_long_mins;
        self.create_events_for_tasks = sync.create_events_for_tasks;
        self.delete_events_on_completion = sync.delete_events_on_completion;
        self.trash_retention_days = sync.trash_retention_days;
        self.default_duration_goal_mins = sync.default_duration_goal_mins;
        self.sessions_count_as_completions = sync.sessions_count_as_completions;
        self.default_location_radius_m = sync.default_location_radius_m;
        self.location_reminders_enabled = sync.location_reminders_enabled;
        self.max_done_roots = sync.max_done_roots;
        self.max_done_subtasks = sync.max_done_subtasks;
        self.show_ongoing_notifications = sync.show_ongoing_notifications;
        self.show_priority_numbers = sync.show_priority_numbers;
        self.pinned_actions = sync.pinned_actions;
        self.quick_filter_term = sync.quick_filter_term;
        self.quick_filter_icon = sync.quick_filter_icon;
        self.show_quick_filter = sync.show_quick_filter;
        self.show_calendars_tab = sync.show_calendars_tab;
        self.show_tags_tab = sync.show_tags_tab;
        self.show_locations_tab = sync.show_locations_tab;
        self.show_goals_tab = sync.show_goals_tab;
        self.show_journal_tab = sync.show_journal_tab;
        self.show_task_goals_in_sidebar = sync.show_task_goals_in_sidebar;
        self.show_undo_snackbar = sync.show_undo_snackbar;
        self.blur_when_unfocused = sync.blur_when_unfocused;
        self.sort_collections_by_size = sync.sort_collections_by_size;
        self.first_day_of_week = sync.first_day_of_week;
        self.date_format = sync.date_format;
        self.calendar_system = sync.calendar_system;
    }

    pub fn update_sync_timestamp_if_changed(&mut self, old: &Config) {
        if self.get_syncable() != old.get_syncable() {
            self.settings_updated_at = chrono::Utc::now().timestamp();
        }
    }

    /// Clear the in-memory config cache, forcing the next `load` to read from disk.
    pub fn invalidate_cache() {
        *CONFIG_CACHE.write().unwrap() = None;
    }

    /// Cheap accessor for `tag_aliases` that clones only the alias map from the cache
    /// instead of the entire `Config`. Falls back to a full `load` (which populates the
    /// cache) on a miss, and to an empty map when no config exists. Use this in per-task
    /// hot paths that only need the alias map (e.g. `extract_transient_metadata`).
    pub fn tag_aliases(ctx: &dyn AppContext) -> HashMap<String, Vec<String>> {
        if let Ok(path) = ctx.get_config_file_path() {
            let guard = CONFIG_CACHE.read().unwrap();
            if let Some((cached_path, config)) = guard.as_ref()
                && cached_path == &path
            {
                return config.tag_aliases.clone();
            }
        }
        Self::load(ctx).map(|c| c.tag_aliases).unwrap_or_default()
    }

    /// Cheap accessor for the attachment ceiling, from the config cache.
    pub fn media_ceiling(ctx: &dyn AppContext) -> u64 {
        if let Ok(path) = ctx.get_config_file_path() {
            let guard = CONFIG_CACHE.read().unwrap();
            if let Some((cached_path, config)) = guard.as_ref()
                && cached_path == &path
            {
                return config.max_attachment_bytes;
            }
        }
        Self::load(ctx)
            .map(|c| c.max_attachment_bytes)
            .unwrap_or(256 * 1024 * 1024)
    }

    /// Cheap accessor for the device's `current_location` pointer, cloning
    /// only that small field from the cache. Falls back to a full `load`.
    pub fn current_location(ctx: &dyn AppContext) -> Option<String> {
        if let Ok(path) = ctx.get_config_file_path() {
            let guard = CONFIG_CACHE.read().unwrap();
            if let Some((cached_path, config)) = guard.as_ref()
                && cached_path == &path
            {
                return config.current_location.clone();
            }
        }
        Self::load(ctx).ok().and_then(|c| c.current_location)
    }

    /// Parse the configured `default_reminder_time` ("HH:MM"), falling back to
    /// 08:00 if the stored string is malformed.
    pub fn parsed_default_reminder_time(&self) -> chrono::NaiveTime {
        chrono::NaiveTime::parse_from_str(&self.default_reminder_time, "%H:%M")
            .unwrap_or_else(|_| chrono::NaiveTime::from_hms_opt(8, 0, 0).unwrap())
    }

    /// Load the configuration from disk using an explicit context.
    pub fn load(ctx: &dyn AppContext) -> Result<Self> {
        let path = ctx.get_config_file_path()?;

        if let Some(cache) = CONFIG_CACHE.read().unwrap().as_ref()
            && cache.0 == path
        {
            return Ok(cache.1.clone());
        }

        if !path.exists() {
            return Err(anyhow::anyhow!("Config file not found"));
        }

        let contents = fs::read_to_string(&path).map_err(|e| {
            anyhow::anyhow!("Failed to read config file '{}': {}", path.display(), e)
        })?;

        // An empty or whitespace-only config file is corrupt (a real config
        // always has content). Return an error so the app can re-onboard and
        // warn the user, rather than silently deserializing to all defaults and
        // later overwriting the file with them.
        if contents.trim().is_empty() {
            log::warn!(
                "Config file '{}' is empty or whitespace-only; treating it as missing.",
                path.display()
            );
            return Err(anyhow::anyhow!(
                "Config file is empty or contains only whitespace"
            ));
        }

        let mut config: Config = toml::from_str(&contents).map_err(|e| {
            anyhow::anyhow!("Failed to parse config file '{}': {}", path.display(), e)
        })?;

        // --- CONFIG MIGRATIONS ---
        // Apply migrations for older configs to ensure they receive new features/defaults.
        // If you bump `CURRENT_CONFIG_VERSION`, add a new `if` block here.
        if config.config_version == 0 {
            // Migrate OpenCoordinates (added after v0.5.8)
            if !config.pinned_actions.contains(&TaskAction::OpenCoordinates) {
                config.pinned_actions.insert(0, TaskAction::OpenCoordinates);
            }
            // Migrate OpenUrl (added after v0.5.8)
            if !config.pinned_actions.contains(&TaskAction::OpenUrl) {
                config.pinned_actions.insert(0, TaskAction::OpenUrl);
            }
            // Note: Inserting both at 0 one after the other places OpenUrl first,
            // then OpenCoordinates, perfectly matching `default_pinned_actions()`.

            config.config_version = 1;
        }

        if config.config_version == 1 {
            // New default for expanded_tags was added in v2
            if config.expanded_tags.is_empty() {
                config.expanded_tags = vec!["j:pages".to_string()];
            }
            config.config_version = 2;
        }

        *CONFIG_CACHE.write().unwrap() = Some((path, config.clone()));
        Ok(config)
    }

    /// The keyring entry name for this profile's password.
    ///
    /// Namespaced by host so that separate profiles (e.g. `--root`) pointing
    /// at different servers never overwrite each other's credentials. Falls
    /// back to the bare username for URLs without a host (local mode).
    pub fn keyring_key(&self) -> String {
        let user = if self.username.is_empty() {
            "default"
        } else {
            &self.username
        };
        match host_of(&self.url) {
            Some(host) => format!("{}@{}", user, host),
            None => user.to_string(),
        }
    }

    /// Keyring entry name for this profile's OIDC token bundle.
    ///
    /// Namespaced by host like [`Config::keyring_key`] so that separate
    /// OIDC profiles pointing at different servers never share a token.
    pub fn oidc_keyring_key(&self) -> String {
        match host_of(&self.url) {
            Some(host) => format!("oidc@{}", host),
            None => "oidc".to_string(),
        }
    }

    /// True when the in-memory password is only present in the config file —
    /// it could not be vaulted in the OS keyring and no `password_command`
    /// owns it. Callers use this to tell the user their credential is kept in
    /// plaintext for now; `save()` re-injects the line so it survives rewrites.
    pub fn password_kept_in_file(&self) -> bool {
        !self.password.is_empty()
            && !self.password_persisted_elsewhere
            && self.password_command.is_none()
    }

    /// Timeout for `password_command` execution.
    const PASSWORD_COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

    /// Run a `password_command` and return its stdout as the password.
    ///
    /// The command is executed through the system shell (`sh -c` or `cmd /C`)
    /// and is given up to 10 seconds to finish. Fails when it cannot be
    /// started, exits non-zero, times out, or prints nothing.
    pub fn run_password_command(command: &str) -> Result<String> {
        Self::run_password_command_with_timeout(command, Self::PASSWORD_COMMAND_TIMEOUT)
    }

    fn run_password_command_with_timeout(
        command: &str,
        timeout: std::time::Duration,
    ) -> Result<String> {
        use std::io::Read;
        use std::process::{Command, Stdio};
        use std::time::Instant;

        let mut child = if cfg!(target_os = "windows") {
            Command::new("cmd")
                .arg("/C")
                .arg(command)
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
        } else {
            Command::new("sh")
                .arg("-c")
                .arg(command)
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
        }
        .map_err(|e| anyhow::anyhow!("failed to start password_command '{}': {}", command, e))?;

        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("password_command '{}': no stdout pipe", command))?;
        // Read on a dedicated thread so a chatty command cannot deadlock the
        // wait loop on a full pipe buffer.
        let command_owned = command.to_string();
        let reader = std::thread::spawn(move || {
            let mut buf = String::new();
            stdout
                .read_to_string(&mut buf)
                .map(|_| buf)
                .map_err(|e| anyhow::anyhow!("password_command '{}': {}", command_owned, e))
        });

        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = reader.join();
                        return Err(anyhow::anyhow!(
                            "password_command '{}' timed out after {}s",
                            command,
                            timeout.as_secs()
                        ));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(e) => {
                    return Err(anyhow::anyhow!(
                        "failed to wait for password_command '{}': {}",
                        command,
                        e
                    ));
                }
            }
        };
        let output = reader.join().map_err(|_| {
            anyhow::anyhow!("password_command '{}': reader thread panicked", command)
        })??;

        if !status.success() {
            return Err(anyhow::anyhow!(
                "password_command '{}' exited with status {}",
                command,
                status
            ));
        }
        // Strip trailing newlines only: a password is data, not prose.
        let password = output.trim_end_matches(['\n', '\r']).to_string();
        if password.is_empty() {
            return Err(anyhow::anyhow!(
                "password_command '{}' produced no output",
                command
            ));
        }
        Ok(password)
    }

    /// Load the configuration from disk and resolve the password.
    /// Use this ONLY during app startup, explicit syncing, or opening the settings panel.
    ///
    /// Precedence: `password_command` (when set and successful), then the OS
    /// keyring, then a plaintext `password` line in the file. When the
    /// keyring is unreachable and the file holds the only copy of the
    /// password, `password_persisted_elsewhere` stays false so `save()`
    /// keeps the line in the file instead of destroying it.
    pub fn load_with_credentials(ctx: &dyn AppContext) -> Result<Self> {
        let mut config = Self::load(ctx)?;

        if let Some(command) = config
            .password_command
            .as_deref()
            .filter(|c| !c.trim().is_empty())
        {
            match Self::run_password_command(command) {
                Ok(password) => {
                    config.password = password;
                    config.password_persisted_elsewhere = true;
                    return Ok(config);
                }
                Err(err) => {
                    log::warn!(
                        "password_command '{}' failed: {}; falling back to keyring/config",
                        command,
                        err
                    );
                }
            }
        }

        // A password with this flag set came from the in-memory cache of an
        // earlier load, which already resolved it through the keyring. It is
        // not a plaintext line from the file, so there is nothing to migrate,
        // and every keyring access may prompt the user.
        if config.password_persisted_elsewhere && !config.password.is_empty() {
            return Ok(config);
        }

        let new_key = config.keyring_key();
        let legacy_key = if config.username.is_empty() {
            "default".to_string()
        } else {
            config.username.clone()
        };

        // True once the password is confirmed to live in the keyring (fetched
        // from it, or successfully written to it).
        let mut vaulted = false;
        match keyring_core::Entry::new("cfait", &new_key) {
            Ok(entry) => {
                if !config.password.is_empty() {
                    // Migration: plaintext password found in config.toml!
                    // Move it securely into the OS keyring. If the keyring is
                    // unreachable, keep the flag false so the next save()
                    // re-injects the line rather than destroying the only
                    // copy; a later run re-attempts the migration.
                    if entry.set_password(&config.password).is_ok() {
                        vaulted = true;
                        if new_key != legacy_key {
                            Self::delete_legacy_entry(&legacy_key);
                        }
                    } else {
                        log::warn!(
                            "Failed to vault config file password into keyring for '{}'; keeping it in the config file for now",
                            new_key
                        );
                    }
                } else {
                    match entry.get_password() {
                        Ok(pw) => {
                            // Normal run: fetch the password from the OS keyring.
                            config.password = pw;
                            vaulted = true;
                        }
                        Err(keyring_core::Error::NoEntry) if new_key != legacy_key => {
                            // First run under the host-namespaced key: carry the
                            // legacy username-only credential over, if any.
                            if let Ok(legacy) = keyring_core::Entry::new("cfait", &legacy_key)
                                && let Ok(pw) = legacy.get_password()
                                && entry.set_password(&pw).is_ok()
                            {
                                Self::delete_legacy_entry(&legacy_key);
                                config.password = pw;
                                vaulted = true;
                            }
                        }
                        Err(keyring_core::Error::NoEntry) => {}
                        Err(err) => {
                            log::warn!(
                                "Failed to load password from keyring for '{}': {}",
                                new_key,
                                err
                            );
                        }
                    }
                }
            }
            Err(err) => {
                log::warn!(
                    "Failed to initialize keyring entry for '{}': {}",
                    new_key,
                    err
                );
            }
        }
        config.password_persisted_elsewhere = vaulted;

        // Keep the cache consistent with the resolved credential state.
        let path = ctx.get_config_file_path()?;
        *CONFIG_CACHE.write().unwrap() = Some((path, config.clone()));
        Ok(config)
    }

    /// Delete a legacy username-only keyring entry, ignoring a missing one.
    fn delete_legacy_entry(legacy_key: &str) {
        match keyring_core::Entry::new("cfait", legacy_key) {
            Ok(entry) => {
                if let Err(err) = entry.delete_credential()
                    && !matches!(err, keyring_core::Error::NoEntry)
                {
                    log::warn!(
                        "Failed to delete legacy keyring entry '{}': {}",
                        legacy_key,
                        err
                    );
                }
            }
            Err(err) => {
                log::warn!(
                    "Failed to initialize legacy keyring entry '{}': {}",
                    legacy_key,
                    err
                );
            }
        }
    }

    pub fn is_missing_config_error(err: &Error) -> bool {
        // An empty/corrupt config is treated like a missing one so the app can
        // re-onboard instead of aborting.
        let msg = err.to_string();
        if msg.contains("Config file not found") || msg.contains("Config file is empty") {
            return true;
        }
        for cause in err.chain() {
            if let Some(io_err) = cause.downcast_ref::<std::io::Error>()
                && io_err.kind() == std::io::ErrorKind::NotFound
            {
                return true;
            }
        }
        false
    }

    /// Save configuration using an explicit context.
    /// This method post-processes the TOML string to inject documentation comments.
    pub fn save(&self, ctx: &dyn AppContext) -> Result<()> {
        self.save_with_persistence(ctx, self.password_persisted_elsewhere)?;
        Ok(())
    }

    /// Save the configuration, treating the password as persisted outside the
    /// file when `persisted_elsewhere` is true. When false (and a password is
    /// set and not owned by `password_command`), re-injects the plaintext
    /// `password` line right after `username` so a rewrite never destroys the
    /// only copy of the credential.
    ///
    /// Returns whether the password is safe outside the file after the write.
    fn save_with_persistence(
        &self,
        ctx: &dyn AppContext,
        persisted_elsewhere: bool,
    ) -> Result<bool> {
        let path = ctx.get_config_file_path()?;

        LocalStorage::with_lock(&path, || {
            let toml_str = toml::to_string_pretty(self)?;
            let documented_toml = self.inject_documentation(&toml_str, persisted_elsewhere);
            LocalStorage::atomic_write(&path, documented_toml)?;
            Ok(())
        })?;

        // The cache must mirror the file: the plaintext password only stays
        // in memory when it also stays on disk.
        let mut cached = self.clone();
        if persisted_elsewhere {
            cached.password.clear();
        }
        *CONFIG_CACHE.write().unwrap() = Some((path, cached));
        Ok(persisted_elsewhere)
    }

    /// Save configuration and update the OS keyring credential.
    ///
    /// Returns whether the password is now persisted outside the config file
    /// (in the keyring, or owned by `password_command`), i.e. whether the
    /// plaintext line can be safely stripped from the file.
    pub fn save_with_credentials(&self, ctx: &dyn AppContext) -> Result<bool> {
        // `password_command` owns the credential: never write the password to
        // the keyring or the file. This also keeps a pre-filled GUI password
        // field from leaking the command's output into the keyring.
        if self.password_command.is_some() {
            return self.save(ctx).map(|_| true);
        }

        let new_key = self.keyring_key();
        let legacy_key = if self.username.is_empty() {
            "default".to_string()
        } else {
            self.username.clone()
        };

        // True while the in-memory password is confirmed to live in the
        // keyring after the write; flipped false when the keyring is
        // unreachable or the write fails, so save() keeps the file line.
        let mut persisted = true;
        match keyring_core::Entry::new("cfait", &new_key) {
            Ok(entry) => {
                if !self.password.is_empty() {
                    if entry.set_password(&self.password).is_ok() {
                        if new_key != legacy_key {
                            // The legacy username-only entry can no longer hold
                            // this profile's password; drop it so another
                            // profile with the same username doesn't inherit it.
                            Self::delete_legacy_entry(&legacy_key);
                        }
                    } else {
                        persisted = false;
                        log::warn!(
                            "Failed to save password to keyring for '{}'; keeping it in the config file for now",
                            new_key
                        );
                    }
                } else {
                    // The in-memory password is empty. Only remove the stored
                    // credential if we can actually reach the keyring: if the
                    // read fails (e.g. the keyring is locked), an empty password
                    // most likely means the credential failed to load at
                    // startup, not that the user cleared it — deleting it would
                    // destroy a valid password. A successful read (or a
                    // confirmed NoEntry) means the keyring is reachable, so an
                    // empty password is a genuine clear.
                    match entry.get_password() {
                        Ok(_) | Err(keyring_core::Error::NoEntry) => {
                            if let Err(err) = entry.delete_credential()
                                && !matches!(err, keyring_core::Error::NoEntry)
                            {
                                log::warn!(
                                    "Failed to delete keyring credential for '{}': {}",
                                    new_key,
                                    err
                                );
                            }
                            if new_key != legacy_key {
                                Self::delete_legacy_entry(&legacy_key);
                            }
                        }
                        Err(err) => {
                            log::warn!(
                                "Keyring unreadable for '{}'; keeping stored credential: {}",
                                new_key,
                                err
                            );
                        }
                    }
                }
            }
            Err(err) => {
                if !self.password.is_empty() {
                    persisted = false;
                }
                log::warn!(
                    "Failed to initialize keyring entry for '{}': {}",
                    new_key,
                    err
                );
            }
        }

        self.save_with_persistence(ctx, persisted)
    }

    /// Get the path string using an explicit context.
    pub fn get_path_string(ctx: &dyn AppContext) -> Result<String> {
        let path = ctx.get_config_file_path()?;
        Ok(path.to_string_lossy().to_string())
    }

    /// Post-process raw TOML string to add comments and headers.
    ///
    /// When `persisted_elsewhere` is false and the in-memory password is not
    /// owned by `password_command`, the plaintext `password` line is
    /// re-injected right after `username` so a rewrite never destroys the
    /// only copy of the credential.
    fn inject_documentation(&self, raw_toml: &str, persisted_elsewhere: bool) -> String {
        // Re-injected only when the file is the password's only home.
        let password_line =
            if !self.password.is_empty() && !persisted_elsewhere && self.password_command.is_none()
            {
                let mut table: toml::map::Map<String, toml::Value> = toml::map::Map::new();
                table.insert(
                    "password".to_string(),
                    toml::Value::String(self.password.clone()),
                );
                Some(
                    toml::to_string(&table)
                        .expect("string serializes")
                        .trim()
                        .to_string(),
                )
            } else {
                None
            };

        // Documentation for each documented key, in file order: the
        // section header emitted before the key (if any), a block comment
        // emitted before the key (if any), and an inline comment emitted
        // after the key (if any).
        #[allow(clippy::type_complexity)]
        const DOC: &[(&str, Option<&str>, Option<&str>, Option<&str>)] = &[
            (
                "data_dir =",
                Some("\n# --- Storage ---\n"),
                None,
                Some(
                    " # String (Optional): Directory for local data files. Overrides the XDG default (~/.local/share/cfait). Tilde (~) is expanded.",
                ),
            ),
            (
                "url =",
                Some(concat!(
                    "\n# --- Connection Settings ---\n",
                    "# To connect to a CalDAV server (Nextcloud, Fastmail, Radicale, etc.),\n",
                    "# fill in your `url` and `username`.\n",
                    "#\n",
                    "# Because passwords are not stored in plaintext, you have three options to set it:\n",
                    "# 1. Run `cfait login <url> <username>` in your terminal.\n",
                    "# 2. Or, temporarily add `password = \"your-password\"` below.\n",
                    "#    Cfait will vault it into your OS Keyring on the next run and automatically remove it from this file.\n",
                    "#    On a machine without a keyring (e.g. a headless box), the line is kept in this file instead.\n",
                    "# 3. Or, set `password_command = \"pass show cfait\"` below: the command's output is used as the password and never stored.\n"
                )),
                Some(
                    "# URL: The full address to your CalDAV server endpoint (e.g. https://cloud.example.com/remote.php/dav/).\n",
                ),
                None,
            ),
            (
                "local_url =",
                None,
                None,
                Some(
                    " # String (Optional): LAN address preferred over `url` when reachable (e.g. https://192.168.1.10:5232). Same credentials and TLS rules apply.",
                ),
            ),
            (
                "default_calendar =",
                Some("\n# --- UI & Behavior ---\n"),
                None,
                Some(
                    " # String: Target for new tasks. HREF or 'local://default' when local mode is enabled.",
                ),
            ),
            (
                "sort_cutoff_days =",
                Some("\n# --- Sorting & Ranking Logic ---\n"),
                None,
                Some(" # Integer/None: Tasks due beyond this many days are ranked lower."),
            ),
            (
                "auto_reminders =",
                Some("\n# --- Notifications & Reminders ---\n"),
                None,
                Some(" # Boolean: Auto-remind on Due/Start dates if no explicit alarms exist."),
            ),
            (
                "create_events_for_tasks =",
                Some("\n# --- Calendar Integration (VEVENT Sync) ---\n"),
                None,
                Some(" # Boolean: Create companion VEVENTs on server for tasks with dates."),
            ),
            (
                "max_done_roots =",
                Some("\n# --- Advanced Settings ---\n"),
                None,
                Some(" # Integer: Limit completed root tasks shown before 'Expand' button."),
            ),
            (
                "[tag_aliases]",
                Some(concat!(
                    "\n# --- Aliases (Global Templates) ---\n",
                    "# Map shortcuts to sets of tags/locations/priorities.\n",
                    "# Example: \"gardening\" = [\"#fun\", \"@@home\"]\n"
                )),
                None,
                None,
            ),
            (
                "[goals]",
                Some(concat!(
                    "\n# --- Goals & Habit Tracking ---\n",
                    "# Set tracking goals for specific tags or locations.\n",
                    "# Example: [goals.\"#reading\"]\n",
                    "#          goal_type = \"count\" # or \"duration\"\n",
                    "#          target = 5\n",
                    "#          period = \"weekly\" # daily, weekly, monthly, yearly\n"
                )),
                None,
                None,
            ),
            ("username =", None, None, None),
            (
                "password_command =",
                None,
                None,
                Some(
                    " # String (Optional): Shell command that prints the CalDAV password (e.g. pass show cfait). Takes precedence over the keyring; its output is never stored.",
                ),
            ),
            (
                "tls_client_cert_path =",
                None,
                None,
                Some(" # String (Optional): Path to PEM-encoded client certificate for mTLS."),
            ),
            (
                "tls_client_key_path =",
                None,
                None,
                Some(" # String (Optional): Path to PEM-encoded private key for mTLS."),
            ),
            (
                "allow_insecure_certs =",
                None,
                None,
                Some(" # Boolean: Set true to bypass SSL verification (e.g. self-signed certs)."),
            ),
            (
                "sync_settings =",
                None,
                None,
                Some(
                    " # Boolean: If true, sync settings and aliases as a hidden task on the server.",
                ),
            ),
            (
                "disabled_calendars =",
                None,
                Some("# List of calendar HREFs (strings) to completely disable/ignore.\n"),
                None,
            ),
            (
                "enable_local_mode =",
                None,
                None,
                Some(
                    " # Boolean: If false, TUI local/offline calendars are hidden and new tasks target remote calendars only.",
                ),
            ),
            (
                "hide_completed =",
                None,
                None,
                Some(" # Boolean: If true, Completed/Cancelled tasks are hidden globally."),
            ),
            (
                "strikethrough_completed =",
                None,
                None,
                Some(" # Boolean: Apply strikethrough styling to completed task titles."),
            ),
            (
                "dim_future_tasks =",
                None,
                None,
                Some(
                    " # Boolean: Dim the whole row (title, tags, date) of tasks whose start is in the future.",
                ),
            ),
            (
                "celebrate_completions =",
                None,
                None,
                Some(
                    " # Boolean: Celebrate completing a task (confetti overlay in the GUI, confetti and haptic on Android, terminal bell in the TUI).",
                ),
            ),
            (
                "hide_fully_completed_tags =",
                None,
                None,
                Some(" # Boolean: Hide tags in sidebar if all their tasks are completed."),
            ),
            (
                "hide_aliases_in_sidebar =",
                None,
                None,
                Some(
                    " # Boolean: Hide shorthand aliases from the sidebar (showing only their targets).",
                ),
            ),
            (
                "show_inline_descriptions =",
                None,
                None,
                Some(" # Boolean: Previews up to 3 lines of the description in the list."),
            ),
            (
                "show_images =",
                None,
                None,
                Some(
                    " # Boolean: Draw inline images (standalone ![alt](target) lines) in the TUI journal body. Per-device, never synced.",
                ),
            ),
            (
                "max_attachment_bytes =",
                None,
                None,
                Some(
                    " # Integer: ceiling in bytes for retained inline attachments (data: URIs). Above the 32 MiB inline cap payloads spill to disk; above this ceiling the item becomes read-only so saves cannot overwrite the server copy. Per-device, never synced. Security note: raising it increases memory/disk exposure to a malicious server. Default 268435456 (256 MiB).",
                ),
            ),
            (
                "ui_scale =",
                None,
                None,
                Some(" # Float: Global UI scale factor (0.5–3.0). Ctrl+/Ctrl-/scroll to change."),
            ),
            (
                "theme =",
                None,
                None,
                Some(
                    " # String: App Theme (RustyDark, Light, Dark, Catppuccin Mocha, etc). In the TUI, Catppuccin variants render with the official palette; other themes adapt text contrast for light/dark terminal backgrounds.",
                ),
            ),
            (
                "sort_standard_by_priority =",
                None,
                None,
                Some(" # Boolean: If true, regular tasks sort by priority first, then by date."),
            ),
            (
                "paused_sort_behavior =",
                None,
                None,
                Some(" # Enum: Paused tasks behavior (Tiebreak, Top, None)."),
            ),
            (
                "sort_tiebreak_recent =",
                None,
                None,
                Some(
                    " # Boolean: If true, ties in sorting are broken by recently modified rather than alphabetical.",
                ),
            ),
            (
                "sort_preset =",
                None,
                None,
                Some(
                    " # Enum: Order of urgent buckets (UrgentStartedDue, UrgentDueStarted, StartedUrgentDue).",
                ),
            ),
            (
                "urgent_days_horizon =",
                None,
                None,
                Some(" # Integer: Tasks due within this many days are considered 'Urgent'."),
            ),
            (
                "urgent_priority_threshold =",
                None,
                None,
                Some(" # Integer (1-9): Priorities <= this value are 'Urgent'. (1=High)"),
            ),
            (
                "default_priority =",
                None,
                None,
                Some(" # Integer (1-9): Default priority for new tasks. 0 maps to this."),
            ),
            (
                "start_grace_period_days =",
                None,
                None,
                Some(" # Integer: Future tasks appear in the list this many days before start."),
            ),
            (
                "default_reminder_time =",
                None,
                None,
                Some(" # String (HH:MM): Default time for date-only auto-reminders."),
            ),
            (
                "snooze_short_mins =",
                None,
                None,
                Some(" # Integer: Minutes for the 'Short Snooze' button."),
            ),
            (
                "snooze_long_mins =",
                None,
                None,
                Some(" # Integer: Minutes for the 'Long Snooze' button."),
            ),
            (
                "auto_refresh_interval_mins =",
                None,
                None,
                Some(" # Integer: Background sync interval in minutes. 0 to disable."),
            ),
            (
                "delete_events_on_completion =",
                None,
                None,
                Some(" # Boolean: Remove the companion VEVENT when task is completed."),
            ),
            (
                "max_done_subtasks =",
                None,
                None,
                Some(" # Integer: Limit completed subtasks shown in a parent before 'Expand'."),
            ),
            (
                "show_ongoing_notifications =",
                None,
                None,
                Some(" # Boolean: Display ongoing timer notification for active tasks."),
            ),
            (
                "quick_filter_term =",
                None,
                None,
                Some(" # String: The search term toggled by the quick filter button."),
            ),
            (
                "quick_filter_icon =",
                None,
                None,
                Some(" # String: Hex code or character for the quick filter button icon."),
            ),
            (
                "show_quick_filter =",
                None,
                None,
                Some(" # Boolean: Display the quick filter button in the search bar."),
            ),
            (
                "show_calendars_tab =",
                None,
                None,
                Some(" # Boolean: Display the Calendars tab in the sidebar."),
            ),
            (
                "show_tags_tab =",
                None,
                None,
                Some(" # Boolean: Display the Tags tab in the sidebar."),
            ),
            (
                "show_locations_tab =",
                None,
                None,
                Some(" # Boolean: Display the Locations tab in the sidebar."),
            ),
            (
                "show_goals_tab =",
                None,
                None,
                Some(" # Boolean: Display the Goals tab in the sidebar."),
            ),
            (
                "show_journal_tab =",
                None,
                None,
                Some(" # Boolean: Display the Journal tab in the sidebar."),
            ),
            (
                "show_task_goals_in_sidebar =",
                None,
                None,
                Some(" # Boolean: Display task-specific goals alongside global goals."),
            ),
            (
                "sidebar_is_hidden =",
                None,
                None,
                Some(" # Boolean: Hide the left sidebar collections panel."),
            ),
            (
                "blur_when_unfocused =",
                None,
                None,
                Some(" # Boolean: Hide contents when window is unfocused (Privacy mode)."),
            ),
            (
                "description_editor =",
                None,
                None,
                Some(
                    " # String: Editor for task descriptions. Empty uses $VISUAL/$EDITOR. 'builtin' forces internal editor.",
                ),
            ),
            (
                "show_priority_numbers =",
                None,
                None,
                Some(" # Boolean: Render priority numbers (!X) visually next to tags."),
            ),
            (
                "show_undo_snackbar =",
                None,
                None,
                Some(
                    " # Boolean: Show the transient undo notification after task mutations (Android).",
                ),
            ),
            (
                "first_day_of_week =",
                None,
                None,
                Some(
                    " # Enum: First day of the week for calendar/journal views (Monday or Sunday).",
                ),
            ),
            (
                "date_format =",
                None,
                None,
                Some(
                    " # Enum: How typed dates are interpreted (auto, ymd, dmy, mdy, ydm, myd, dym). ISO 8601 is always accepted.",
                ),
            ),
            (
                "pinned_actions =",
                None,
                None,
                Some(
                    " # Array: Action buttons pinned directly to GUI task rows (e.g. Start, Done, Move).",
                ),
            ),
            (
                "collection_order =",
                None,
                None,
                Some(
                    " # Array of HREFs defining the custom display order of collections in the sidebar.",
                ),
            ),
            (
                "hidden_calendars =",
                None,
                Some("# List of calendar HREFs currently toggled 'off' in the sidebar.\n"),
                None,
            ),
            (
                "sort_collections_by_size =",
                None,
                None,
                Some(" # Boolean: Automatically sort collections from most to least tasks."),
            ),
            (
                "expanded_tags =",
                None,
                Some(concat!(
                    "\n# --- UI Memory State ---\n",
                    "# Arrays remembering which tree folders are currently expanded.\n"
                )),
                None,
            ),
            (
                "trash_retention_days =",
                None,
                None,
                Some(
                    " # Integer: Days to keep deleted items in local trash before permanent delete. 0 disables trash.",
                ),
            ),
            (
                "default_duration_goal_mins =",
                None,
                None,
                Some(
                    " # Integer: Implicit duration added to goals when completing a task without a timer.",
                ),
            ),
            (
                "sessions_count_as_completions =",
                None,
                None,
                Some(
                    " # Boolean: If true, logging a time session counts as a completion for 'Count' goals.",
                ),
            ),
            (
                "log_level =",
                None,
                None,
                Some(
                    " # String: Logging verbosity level (Error, Warn, Info, Debug, Trace). Applies to both log file and terminal.",
                ),
            ),
            (
                "window_width =",
                None,
                None,
                Some(" # Float: Last window width (GUI)."),
            ),
            (
                "window_height =",
                None,
                None,
                Some(" # Float: Last window height (GUI)."),
            ),
            (
                "window_maximized =",
                None,
                None,
                Some(" # Boolean: Whether the GUI window was maximized when the app last exited."),
            ),
            (
                "config_version =",
                None,
                Some("# Internal version for configuration migrations. Do not edit manually.\n"),
                None,
            ),
        ];

        let mut out = String::with_capacity(raw_toml.len() + 2048);

        // Header Comment
        out.push_str("# Cfait Configuration\n");

        for line in raw_toml.lines() {
            let trimmed = line.trim();
            if let Some((_, section, pre, post)) = DOC
                .iter()
                .find(|(prefix, _, _, _)| trimmed.starts_with(prefix))
            {
                if let Some(section) = section {
                    out.push_str(section);
                }
                if let Some(pre) = pre {
                    out.push_str(pre);
                }
                out.push_str(line);
                if let Some(post) = post {
                    out.push_str(post);
                }
                if let Some(pw) = &password_line
                    && trimmed.starts_with("username =")
                {
                    // Keep the credential alive: the password line is not
                    // serialized (see `password`), so re-inject it here.
                    out.push('\n');
                    out.push_str(pw);
                }
            } else {
                // Pass through unhandled lines
                out.push_str(line);
            }
            out.push('\n');
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_of_strips_scheme_userinfo_port_and_path() {
        assert_eq!(
            host_of("https://cloud.example.com/remote.php/dav/").as_deref(),
            Some("cloud.example.com")
        );
        assert_eq!(
            host_of("https://user:pass@Cloud.Example.com:8443/dav").as_deref(),
            Some("cloud.example.com")
        );
        assert_eq!(host_of("https://[::1]:8080/dav").as_deref(), Some("::1"));
        // No scheme: still find the host.
        assert_eq!(
            host_of("cloud.example.com/remote.php/dav/").as_deref(),
            Some("cloud.example.com")
        );
        // Degenerate inputs yield no host.
        assert_eq!(host_of(""), None);
        assert_eq!(host_of("https://"), None);
        assert_eq!(host_of("/remote.php/dav/"), None);
    }

    #[test]
    fn keyring_key_namespaces_by_host() {
        let c = Config {
            username: "bob".to_string(),
            url: "https://cloud.example.com/remote.php/dav/".to_string(),
            ..Default::default()
        };
        assert_eq!(c.keyring_key(), "bob@cloud.example.com");

        // Different profile, same user, different server: different key.
        let mut other = c.clone();
        other.url = "https://work.example.com/dav".to_string();
        assert_eq!(other.keyring_key(), "bob@work.example.com");

        // No host (local mode): fall back to the bare username.
        let mut local = c.clone();
        local.url.clear();
        assert_eq!(local.keyring_key(), "bob");

        // Empty username: the "default" key, still host-namespaced.
        let mut anon = c.clone();
        anon.username.clear();
        assert_eq!(anon.keyring_key(), "default@cloud.example.com");
    }

    #[test]
    fn password_never_serialized_command_only_when_set() {
        let c = Config {
            username: "alice".to_string(),
            password: "hunter2".to_string(),
            ..Default::default()
        };
        let toml_str = toml::to_string(&c).unwrap();
        assert!(
            !toml_str.contains("hunter2"),
            "password must never be serialized"
        );
        assert!(!toml_str.contains("password_command"));

        let mut c = c;
        c.password_command = Some("pass show cfait".to_string());
        let toml_str = toml::to_string(&c).unwrap();
        assert!(toml_str.contains("password_command = \"pass show cfait\""));

        let back: Config = toml::from_str(&toml_str).unwrap();
        assert_eq!(back.password_command.as_deref(), Some("pass show cfait"));
        assert_eq!(back.password, "");
    }

    #[test]
    fn password_kept_in_file_truth_table() {
        // No password at all: nothing to keep.
        assert!(!Config::default().password_kept_in_file());

        // Password present and nowhere else: kept in file.
        let c = Config {
            password: "hunter2".to_string(),
            ..Default::default()
        };
        assert!(c.password_kept_in_file());

        // Vaulted in the keyring: not kept in file.
        let c = Config {
            password: "hunter2".to_string(),
            password_persisted_elsewhere: true,
            ..Default::default()
        };
        assert!(!c.password_kept_in_file());

        // Owned by password_command: not kept in file.
        let c = Config {
            password: "hunter2".to_string(),
            password_command: Some("pass show cfait".to_string()),
            ..Default::default()
        };
        assert!(!c.password_kept_in_file());
    }

    #[test]
    fn inject_documentation_password_reinjection() {
        let c = Config {
            username: "alice".to_string(),
            password: "s3cret".to_string(),
            ..Default::default()
        };
        let raw = toml::to_string(&c).unwrap();
        let has_line = |s: &str| s.lines().any(|l| l.starts_with("password = "));

        // The file is the only copy: the line reappears right after username.
        let out = c.inject_documentation(&raw, false);
        assert!(has_line(&out));
        let lines: Vec<&str> = out.lines().collect();
        let u = lines
            .iter()
            .position(|l| l.starts_with("username = "))
            .unwrap();
        let p = lines
            .iter()
            .position(|l| l.starts_with("password = "))
            .unwrap();
        assert!(p > u);

        // Persisted elsewhere: the line stays stripped.
        assert!(!has_line(&c.inject_documentation(&raw, true)));

        // Owned by password_command: never re-injected, even when not persisted.
        let c = Config {
            username: "alice".to_string(),
            password: "s3cret".to_string(),
            password_command: Some("pass show cfait".to_string()),
            ..Default::default()
        };
        assert!(!has_line(
            &c.inject_documentation(&toml::to_string(&c).unwrap(), false)
        ));
    }

    #[test]
    fn save_never_destroys_the_only_file_password() {
        // Regression for https://github.com/trougnouf/cfait/issues/115: a
        // plaintext password in config.toml used to be wiped on the next
        // save() when the keyring was unreachable.
        let ctx = crate::context::TestContext::new();
        let path = ctx.get_config_file_path().unwrap();

        // The config as load_with_credentials() would produce it on a
        // machine without a keyring: password in memory, nothing vaulted.
        let c = Config {
            url: "https://cloud.example.com/remote.php/dav/".to_string(),
            username: "alice".to_string(),
            password: "filepw".to_string(),
            ..Default::default()
        };
        c.save(&ctx).unwrap();

        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(
            on_disk.lines().any(|l| l.starts_with("password = ")),
            "first save must keep the line"
        );

        // A later load + save (e.g. a settings tweak) must not destroy it.
        Config::invalidate_cache();
        let reloaded = Config::load(&ctx).unwrap();
        assert_eq!(reloaded.password, "filepw");
        reloaded.save(&ctx).unwrap();

        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(
            on_disk.lines().any(|l| l.starts_with("password = ")),
            "second save must keep the line"
        );
    }

    #[test]
    fn save_strips_password_line_once_persisted_elsewhere() {
        let ctx = crate::context::TestContext::new();
        let path = ctx.get_config_file_path().unwrap();

        let c = Config {
            username: "alice".to_string(),
            password: "filepw".to_string(),
            password_persisted_elsewhere: true, // e.g. just written to the keyring
            ..Default::default()
        };
        c.save(&ctx).unwrap();

        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(!on_disk.lines().any(|l| l.starts_with("password = ")));
    }

    #[test]
    fn save_never_writes_password_line_when_command_owns_it() {
        let ctx = crate::context::TestContext::new();
        let path = ctx.get_config_file_path().unwrap();

        let c = Config {
            username: "alice".to_string(),
            password: "from-the-command".to_string(),
            password_command: Some("pass show cfait".to_string()),
            ..Default::default()
        };
        c.save(&ctx).unwrap();

        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(!on_disk.lines().any(|l| l.starts_with("password = ")));
        assert!(
            on_disk
                .lines()
                .any(|l| l.starts_with("password_command = "))
        );
    }

    #[test]
    fn load_with_credentials_runs_password_command() {
        let ctx = crate::context::TestContext::new();
        let path = ctx.get_config_file_path().unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "url = \"https://cloud.example.com/remote.php/dav/\"\n\
             username = \"alice\"\n\
             password_command = \"echo secret\"\n",
        )
        .unwrap();

        let c = Config::load_with_credentials(&ctx).unwrap();
        assert_eq!(c.password, "secret");
        assert!(c.password_persisted_elsewhere);
        assert!(!c.password_kept_in_file());
    }

    #[test]
    fn load_with_credentials_keeps_file_password_when_keyring_unreachable() {
        let ctx = crate::context::TestContext::new();
        let path = ctx.get_config_file_path().unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "url = \"https://cloud.example.com/remote.php/dav/\"\n\
             username = \"alice\"\n\
             password = \"filepw\"\n",
        )
        .unwrap();

        let c = Config::load_with_credentials(&ctx).unwrap();
        // The file's password is always kept in memory.
        assert_eq!(c.password, "filepw");
        // Lib tests have no keyring backend initialized, so nothing vaulted.
        assert!(!c.password_persisted_elsewhere);
        assert!(c.password_kept_in_file());
    }

    #[test]
    fn run_password_command_strips_trailing_newlines() {
        assert_eq!(
            Config::run_password_command("echo \"hunter2\"").unwrap(),
            "hunter2"
        );
    }

    #[test]
    fn run_password_command_strips_crlf() {
        assert_eq!(
            Config::run_password_command("printf 'abc\\r\\n'").unwrap(),
            "abc"
        );
    }

    #[test]
    fn run_password_command_errors_on_nonzero_exit() {
        assert!(Config::run_password_command("exit 3").is_err());
    }

    #[test]
    fn run_password_command_errors_on_empty_output() {
        assert!(Config::run_password_command("true").is_err());
    }

    #[test]
    fn run_password_command_errors_on_unknown_command() {
        assert!(Config::run_password_command("definitely_not_a_real_command_xyz").is_err());
    }

    #[test]
    fn run_password_command_times_out() {
        let err = Config::run_password_command_with_timeout(
            "sleep 5",
            std::time::Duration::from_millis(300),
        )
        .unwrap_err();
        assert!(err.to_string().contains("timed out"));
    }
}

#[cfg(test)]
mod current_location_tests {
    use super::*;

    #[test]
    fn current_location_is_per_device_and_never_synced() {
        // Two devices with different current locations must produce identical
        // syncable payloads: the pointer is device state, not user settings.
        let mut a = Config::default();
        let mut b = Config::default();
        a.current_location = Some("home".to_string());
        b.current_location = Some("geo:51.0,5.0".to_string());
        assert_eq!(a.get_syncable(), b.get_syncable());

        // Changing only the pointer must not bump the settings sync timestamp.
        let old = a.clone();
        a.current_location = Some("office".to_string());
        a.update_sync_timestamp_if_changed(&old);
        assert_eq!(a.settings_updated_at, old.settings_updated_at);
    }

    #[test]
    fn current_location_roundtrips_through_toml() {
        let ctx = std::sync::Arc::new(crate::context::TestContext::new());
        let cfg = Config {
            current_location: Some("home".to_string()),
            ..Default::default()
        };
        cfg.save(ctx.as_ref()).expect("save");
        Config::invalidate_cache();
        let loaded = Config::load(ctx.as_ref()).expect("load");
        assert_eq!(loaded.current_location, Some("home".to_string()));

        // Clearing removes the key entirely.
        let mut cfg = loaded;
        cfg.current_location = None;
        cfg.save(ctx.as_ref()).expect("save");
        Config::invalidate_cache();
        let loaded = Config::load(ctx.as_ref()).expect("load");
        assert_eq!(loaded.current_location, None);
    }
}
