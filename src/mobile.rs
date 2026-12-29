// File: ./src/mobile.rs
// SPDX-License-Identifier: GPL-3.0-or-later
//! Mobile bindings and FFI interface for the Rust core.

#[derive(uniffi::Enum)]
pub enum MobileFirstDayOfWeek {
    Monday,
    Sunday,
    Saturday,
}

use crate::alarm_index::{AlarmIndex, AlarmIndexEntry};
use crate::cache::Cache;
use crate::client::RustyClient;
use crate::config::Config;
use crate::context::{AppContext, StandardContext};
use crate::controller::TaskController;
use crate::help::HelpTab;
use crate::model::parser::{SyntaxType, tokenize_smart_input};
use crate::model::{AlarmTrigger, DateType, PENDING_REFRESH_ETAG, RecurrenceEngine, Task};
use crate::storage::{LOCAL_CALENDAR_HREF, LocalCalendarRegistry, LocalStorage};
use crate::store::{FilterOptions, TaskStore, UNCATEGORIZED_ID};
use chrono::{DateTime, NaiveTime, Utc};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;

use std::sync::OnceLock;
use tokio::runtime::Runtime;

#[derive(Debug, uniffi::Error)]
#[uniffi(flat_error)]
pub enum MobileError {
    Generic(String),
}
impl From<String> for MobileError {
    fn from(e: String) -> Self {
        Self::Generic(e)
    }
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_trougnouf_cfait_CfaitApplication_initNdkContext<'local>(
    mut unowned_env: jni::EnvUnowned<'local>,
    _class: jni::objects::JClass<'local>,
    context: jni::objects::JObject<'local>,
) {
    let _ = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        let vm = env.get_java_vm()?;
        let global_context = env.new_global_ref(&context)?;
        unsafe {
            ndk_context::initialize_android_context(
                vm.get_raw() as *mut std::ffi::c_void,
                global_context.into_raw() as *mut std::ffi::c_void,
            );
        }
        Ok(())
    });
}
impl From<&str> for MobileError {
    fn from(e: &str) -> Self {
        Self::Generic(e.to_string())
    }
}
impl From<anyhow::Error> for MobileError {
    fn from(e: anyhow::Error) -> Self {
        Self::Generic(e.to_string())
    }
}
impl std::fmt::Display for MobileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}",
            match self {
                MobileError::Generic(s) => s,
            }
        )
    }
}
impl std::error::Error for MobileError {}

static TOKIO_RUNTIME: OnceLock<Runtime> = OnceLock::new();

#[uniffi::export]
pub fn init_panic_hook(cache_dir: String) {
    let cache_path = std::path::PathBuf::from(cache_dir);
    std::panic::set_hook(Box::new(move |info| {
        let msg = match info.payload().downcast_ref::<&'static str>() {
            Some(s) => *s,
            None => match info.payload().downcast_ref::<String>() {
                Some(s) => &s[..],
                None => "Box<dyn Any>",
            },
        };
        let location = info
            .location()
            .map(|loc| format!("{}:{}", loc.file(), loc.line()))
            .unwrap_or_else(|| "unknown".to_string());

        log::error!("RUST PANIC: '{}' at {}", msg, location);

        let panic_file = cache_path.join("cfait_rust_panic.txt");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&panic_file)
        {
            use std::io::Write;
            let _ = writeln!(f, "RUST PANIC: '{}' at {}", msg, location);
        }
    }));
}

#[uniffi::export]
pub fn init_tokio_runtime() -> Result<(), MobileError> {
    if TOKIO_RUNTIME.get().is_none() {
        let runtime = Runtime::new().map_err(|e| MobileError::from(e.to_string()))?;
        if TOKIO_RUNTIME.set(runtime).is_err() {
            #[cfg(target_os = "android")]
            log::warn!("Tokio runtime was already initialized by another thread.");
        } else {
            #[cfg(target_os = "android")]
            log::debug!("Tokio runtime initialized.");
        }
    }
    Ok(())
}

#[derive(uniffi::Enum)]
pub enum MobileSyntaxType {
    Text,
    Priority,
    DueDate,
    StartDate,
    Recurrence,
    Duration,
    Tag,
    Location,
    Url,
    Geo,
    Description,
    Reminder,
    Calendar,
    Pin,
    Filter,
    Operator,
    Goal,
    Collection,
    WikiLink,
    Dependency,
    Relation,
    Parent,
    Note,
}

impl From<SyntaxType> for MobileSyntaxType {
    fn from(t: SyntaxType) -> Self {
        match t {
            SyntaxType::Text => MobileSyntaxType::Text,
            SyntaxType::Priority => MobileSyntaxType::Priority,
            SyntaxType::DueDate => MobileSyntaxType::DueDate,
            SyntaxType::StartDate => MobileSyntaxType::StartDate,
            SyntaxType::Recurrence => MobileSyntaxType::Recurrence,
            SyntaxType::Duration => MobileSyntaxType::Duration,
            SyntaxType::Tag => MobileSyntaxType::Tag,
            SyntaxType::Location => MobileSyntaxType::Location,
            SyntaxType::Url => MobileSyntaxType::Url,
            SyntaxType::Geo => MobileSyntaxType::Geo,
            SyntaxType::Description => MobileSyntaxType::Description,
            SyntaxType::Reminder => MobileSyntaxType::Reminder,
            SyntaxType::Calendar => MobileSyntaxType::Calendar,
            SyntaxType::Pin => MobileSyntaxType::Pin,
            SyntaxType::Filter => MobileSyntaxType::Filter,
            SyntaxType::Operator => MobileSyntaxType::Operator,
            SyntaxType::Goal => MobileSyntaxType::Goal,
            SyntaxType::Collection => MobileSyntaxType::Collection,
            SyntaxType::WikiLink => MobileSyntaxType::WikiLink,
            SyntaxType::Dependency => MobileSyntaxType::Dependency,
            SyntaxType::Relation => MobileSyntaxType::Relation,
            SyntaxType::Parent => MobileSyntaxType::Parent,
            SyntaxType::Note => MobileSyntaxType::Note,
        }
    }
}

#[derive(uniffi::Record)]
pub struct MobileSyntaxToken {
    pub kind: MobileSyntaxType,
    pub start: i32,
    pub end: i32,
}

#[derive(uniffi::Record)]
pub struct MobileResolvedDependency {
    pub uid: String,
    pub summary: String,
    pub is_found: bool,
}

#[derive(uniffi::Record)]
pub struct MobileFilterOptions {
    pub filter_tags: Vec<String>,
    pub filter_locations: Vec<String>,
    pub search_query: String,
    pub expanded_groups: Vec<String>,
    pub match_all_categories: bool,
    pub expanded_tags: Vec<String>,
    pub expanded_locations: Vec<String>,
    pub offset: u32,
    pub limit: u32,
    /// When true, collapsed task trees stay collapsed even when a search query
    /// is active (the default behaviour force-expands them). Used by the home
    /// screen widget so it mirrors the user's fold/unfold state.
    pub respect_tree_collapse: bool,
}

#[derive(uniffi::Record)]
pub struct MobileWorkSession {
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(uniffi::Record)]
pub struct MobileTaskSummary {
    pub uid: String,
    pub summary: String,
    pub status_string: String,
    pub priority: u8,
    pub is_done: bool,
    pub is_paused: bool,
    pub is_note: bool,
    pub is_journal: bool,
    pub depth: u32,
    pub calendar_href: String,
    pub visible_categories: Vec<String>,
    pub visible_locations: Vec<String>,
    pub due_date_iso: Option<String>,
    pub is_allday_due: bool,
    pub is_due_today: bool,
    pub completed_date_iso: Option<String>,
    pub completed_date_display: String,
    pub start_date_iso: Option<String>,
    pub is_allday_start: bool,
    pub is_future_start: bool,
    pub has_alarms: bool,
    pub duration_mins: Option<u32>,
    pub duration_max_mins: Option<u32>,
    pub percent_complete: Option<u8>,
    pub is_blocked: bool,
    pub has_subtasks: bool,
    pub has_blocking_tasks: bool,
    pub has_related_tasks: bool,
    pub has_visible_subtasks: bool,
    pub tree_location_count: u32,
    pub url: Option<String>,
    pub first_url: Option<String>,
    pub geo: Option<String>,
    pub time_spent_seconds: u64,
    pub last_started_at: Option<i64>,
    pub is_recurring: bool,
    pub is_relative_recurrence: bool,
    pub parent_uid: Option<String>,
    pub has_description: bool,
    pub description_inline: String,
    pub has_related_to: bool,
    pub is_search_context: bool,
    pub visible: bool,
    pub is_collapsed: bool,
    pub due_date_display: String,
    pub start_date_display: String,
}

impl MobileTaskSummary {
    fn empty_virtual(vtype: &str, payload: &str, depth: u32) -> Self {
        Self {
            uid: format!("virtual-{}-{}", vtype, payload),
            summary: String::new(),
            status_string: String::new(),
            priority: 0,
            is_done: false,
            is_paused: false,
            is_note: false,
            is_journal: false,
            depth,
            calendar_href: String::new(),
            visible_categories: vec![],
            visible_locations: vec![],
            due_date_iso: None,
            is_allday_due: false,
            is_due_today: false,
            completed_date_iso: None,
            completed_date_display: String::new(),
            start_date_iso: None,
            is_allday_start: false,
            is_future_start: false,
            has_alarms: false,
            duration_mins: None,
            duration_max_mins: None,
            percent_complete: None,
            is_blocked: false,
            has_subtasks: false,
            has_blocking_tasks: false,
            has_related_tasks: false,
            has_visible_subtasks: false,
            tree_location_count: 0,
            url: None,
            first_url: None,
            geo: None,
            time_spent_seconds: 0,
            last_started_at: None,
            is_recurring: false,
            is_relative_recurrence: false,
            parent_uid: None,
            has_description: false,
            description_inline: String::new(),
            has_related_to: false,
            is_search_context: false,
            visible: true,
            is_collapsed: false,
            due_date_display: String::new(),
            start_date_display: String::new(),
        }
    }
}

#[derive(uniffi::Record)]
pub struct MobileTask {
    pub uid: String,
    pub summary: String,
    pub description: String,
    pub is_done: bool,
    pub percent_complete: Option<u8>,
    pub priority: u8,
    pub due_date_iso: Option<String>,
    pub completed_date_iso: Option<String>,
    pub completed_date_display: String,
    pub is_allday_due: bool,
    pub start_date_iso: Option<String>,
    pub is_allday_start: bool,
    pub has_alarms: bool,
    pub is_future_start: bool,
    pub is_due_today: bool,
    pub duration_mins: Option<u32>,
    pub duration_max_mins: Option<u32>,
    pub calendar_href: String,
    pub categories: Vec<String>,
    pub is_recurring: bool,
    pub is_relative_recurrence: bool,
    pub parent_uid: Option<String>,
    pub smart_string: String,
    pub depth: u32,
    pub is_blocked: bool,
    pub status_string: String,
    pub blocked_by_names: Vec<String>,
    pub blocked_by_uids: Vec<String>,
    pub blocking_uids: Vec<String>,
    pub blocking_names: Vec<String>,
    pub related_to_uids: Vec<String>,
    pub related_to_names: Vec<String>,
    pub is_paused: bool,
    pub has_subtasks: bool,
    pub has_blocking_tasks: bool,
    pub has_related_tasks: bool,
    pub has_visible_subtasks: bool,
    pub tree_location_count: u32,
    pub locations: Vec<String>,
    pub url: Option<String>,
    pub geo: Option<String>,
    pub time_spent_seconds: u64,
    pub last_started_at: Option<i64>,
    pub sessions: Vec<MobileWorkSession>,
    pub virtual_type: String,
    pub virtual_payload: String,
    pub is_collapsed: bool,
    pub pinned: bool,
    pub has_extractable_subtasks: bool,
    pub is_permanent: bool,
    pub created_date_iso: Option<String>,
    pub created_date_display: String,
    pub last_modified_date_iso: Option<String>,
    pub last_modified_date_display: String,

    pub goal_progress_str: Option<String>,
    pub goal_target_str: Option<String>,
    pub goal_history: Vec<f32>,
    pub rrule_history_stat: Option<String>,

    // UI Visual resolution fields
    pub visible_categories: Vec<String>,
    pub visible_locations: Vec<String>,
    pub is_search_context: bool,
    pub is_note: bool,
    pub is_journal: bool,
    pub due_date_display: String,
    pub start_date_display: String,
}

#[derive(uniffi::Record, Clone)]
pub struct MobileCalendar {
    pub name: String,
    pub href: String,
    pub color: Option<String>,
    pub is_visible: bool,
    pub is_local: bool,
    pub is_disabled: bool,
}

#[derive(uniffi::Record)]
pub struct MobileTag {
    pub name: String,
    pub display_name: String,
    pub count: u32,
    pub depth: u32,
    pub has_children: bool,
    pub is_expanded: bool,
    pub is_uncategorized: bool,
}

#[derive(uniffi::Record)]
pub struct MobileRelatedTask {
    pub uid: String,
    pub summary: String,
}

#[derive(uniffi::Record)]
pub struct MobileLocation {
    pub name: String,
    pub display_name: String,
    pub count: u32,
    pub depth: u32,
    pub has_children: bool,
    pub is_expanded: bool,
}

#[derive(uniffi::Record)]
pub struct MobileJournalDay {
    pub day: u32,
    pub colors: Vec<String>,
}

#[derive(uniffi::Record)]
pub struct MobileDayContext {
    pub date: String,
    pub total_tracked_mins: u32,
    pub due_tasks: Vec<MobileRelatedTask>,
    pub started_tasks: Vec<MobileRelatedTask>,
    pub ongoing_tasks: Vec<MobileRelatedTask>,
    pub session_tasks: Vec<MobileRelatedTask>,
    pub completed_tasks: Vec<MobileRelatedTask>,
    pub journal_days_in_month: Vec<MobileJournalDay>,
}

#[derive(uniffi::Record)]
pub struct MobileJournalPage {
    pub uid: String,
    pub title: String,
    pub depth: u32,
    pub has_children: bool,
    pub is_expanded: bool,
    pub is_task: bool,
    /// Dimmed ancestor context row (a regular task a page is parented to).
    /// Context rows are not collapsible, same as in the TUI.
    pub is_context: bool,
    pub calendar_href: String,
    /// The page's parent, if any — a sub-page carries the page (or task) it
    /// is nested under, which is what the promote action removes.
    pub parent_uid: Option<String>,
}

#[derive(uniffi::Record)]
pub struct MobileViewData {
    pub tasks: Vec<MobileTaskSummary>,
    pub tags: Vec<MobileTag>,
    pub locations: Vec<MobileLocation>,
    pub goals: Vec<MobileGoalProgress>,
    pub focused_task_uid: Option<String>,
    pub journal_context: MobileDayContext,
    pub journal_pages: Vec<MobileJournalPage>,
    pub selected_journal_date: String,
    pub selected_journal_uid: Option<String>,
}

/// One VJOURNAL-capable collection and its daily note for a given date, for
/// the Android today-note home-screen widget.
#[derive(uniffi::Record)]
pub struct MobileTodayNote {
    pub calendar_href: String,
    pub calendar_name: String,
    pub calendar_color: Option<String>,
    /// The day's entry in this collection, when one exists.
    pub entry_uid: Option<String>,
    /// Prose-only preview of the entry's body (shadow lines stripped), capped
    /// so the FFI transfer stays small; empty when there is no entry.
    pub preview: String,
}

#[derive(uniffi::Record)]
pub struct MobileAlarmInfo {
    pub task_uid: String,
    pub alarm_uid: String,
    pub title: String,
    pub body: String,
}

/// Coordinates for a location, exposed to Android (geofence registration).
#[derive(uniffi::Record)]
pub struct MobileLatLon {
    pub lat: f64,
    pub lon: f64,
}

/// Why the front of the sync queue is failing, persisted in journal.json
/// (`last_error`) so it survives process restarts. Surfaced in the app so
/// users can see sync errors without logcat or exporting debug data.
#[derive(uniffi::Record)]
pub struct MobileSyncError {
    pub summary: String,
    pub message: String,
    pub attempts: u32,
}

/// A location-based reminder (`rem:@@loc` / `rem:geo:lat,lon`) pending on some task.
#[derive(uniffi::Record)]
pub struct MobileLocationReminder {
    pub alarm_uid: String,
    pub task_uid: String,
    pub title: String,
    pub locations: Vec<String>,
    pub radius_m: Option<u32>,
    /// "enter" or "leave"
    pub event: String,
    /// Whether at least one of the locations has coordinates configured.
    pub has_coords: bool,
}

#[derive(uniffi::Enum)]
pub enum MobileGoalType {
    Count,
    Duration,
}

#[derive(uniffi::Enum)]
pub enum MobileIntervalUnit {
    Days,
    Weeks,
    Months,
    Years,
}

#[derive(uniffi::Record)]
pub struct MobileInterval {
    pub amount: u32,
    pub unit: MobileIntervalUnit,
}

#[derive(uniffi::Record)]
pub struct MobileGoal {
    pub goal_type: MobileGoalType,
    pub target: u32,
    pub interval: MobileInterval,
}

#[derive(uniffi::Record)]
pub struct MobileGoalProgress {
    pub key: String,
    pub progress_str: String,
    pub target_str: String,
    pub period_str: String,
    pub pct: f32,
    pub history: Vec<f32>,
}

#[derive(uniffi::Record)]
pub struct MobileConfig {
    pub url: String,
    pub local_url: String,
    pub username: String,
    pub password: String,
    /// Authentication scheme: "basic", "bearer" or "oidc" (issue #118).
    pub auth_mode: String,
    pub oidc_issuer: String,
    pub oidc_client_id: String,
    pub oidc_signed_in: bool,
    pub tls_client_cert_path: Option<String>,
    pub tls_client_key_path: Option<String>,
    pub data_dir: Option<String>,
    pub default_calendar: Option<String>,
    pub allow_insecure: bool,
    pub hide_completed: bool,
    pub hide_aliases_in_sidebar: bool,
    pub strikethrough_completed: bool,
    pub dim_future_tasks: bool,
    pub tag_aliases: HashMap<String, Vec<String>>,
    pub disabled_calendars: Vec<String>,
    pub sort_cutoff_days: Option<u32>,
    pub sort_standard_by_priority: bool,
    pub sort_preset: String,
    pub date_format: String,
    pub calendar_system: String,
    pub paused_sort_behavior: String,
    pub sort_tiebreak_recent: bool,
    pub urgent_days: u32,
    pub urgent_prio: u8,
    pub default_priority: u8,
    pub start_grace_period_days: u32,
    pub auto_reminders: bool,
    pub default_reminder_time: String,
    pub snooze_short: u32,
    pub create_events_for_tasks: bool,
    pub delete_events_on_completion: bool,
    pub auto_refresh_interval: u32,
    pub trash_retention: u32,
    pub max_done_roots: u32,
    pub max_done_subtasks: u32,
    pub show_ongoing_notifications: bool,
    pub show_inline_descriptions: bool,
    pub show_quick_filter: bool,
    pub quick_filter_term: String,
    pub quick_filter_icon: String,
    pub sync_settings: bool,
    pub goals: HashMap<String, MobileGoal>,
    pub default_location_radius_m: u32,
    pub location_reminders_enabled: bool,
    pub default_duration_goal_mins: u32,
    pub sessions_count_as_completions: bool,
    pub show_calendars_tab: bool,
    pub show_tags_tab: bool,
    pub show_locations_tab: bool,
    pub show_goals_tab: bool,
    pub show_journal_tab: bool,
    pub show_task_goals_in_sidebar: bool,
    pub sort_collections_by_size: bool,
    pub expanded_tags: Vec<String>,
    pub expanded_locations: Vec<String>,
    pub expanded_done_groups: Vec<String>,
    pub show_undo_snackbar: bool,
    pub celebrate_completions: bool,
    pub first_day_of_week: MobileFirstDayOfWeek,
}

/// A pending OIDC device-flow login (RFC 8628). The app shows `user_code`
/// and `verification_uri` to the user, who completes the sign-in on any
/// device; then `finish_oidc_login` polls the provider until the token
/// arrives (issue #118).
#[derive(uniffi::Record)]
pub struct MobileOidcLogin {
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: Option<String>,
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub scope: Option<String>,
    pub device_code: String,
    pub token_endpoint: String,
    pub expires_in: u32,
    pub interval: u32,
}

#[derive(uniffi::Record)]
pub struct MobileHelpItem {
    pub keys: String,
    pub desc: String,
    pub example: String,
}

#[derive(uniffi::Record)]
pub struct MobileHelpSection {
    pub title: String,
    pub items: Vec<MobileHelpItem>,
}

#[derive(uniffi::Record)]
pub struct MobileHelpCategoryData {
    pub category: HelpTab,
    pub title: String,
    pub sections: Vec<MobileHelpSection>,
}

#[derive(uniffi::Record)]
pub struct MobileVersionInfo {
    pub version: String,
    pub commit: String,
}

#[derive(uniffi::Record)]
pub struct MobileSuggestion {
    pub replacement: String,
    pub display: String,
    pub description: String,
    pub range_start: i32,
    pub range_end: i32,
}

#[uniffi::export]
impl CfaitMobile {
    pub fn get_help_data(&self) -> Vec<MobileHelpCategoryData> {
        vec![
            MobileHelpCategoryData {
                category: HelpTab::Syntax,
                title: rust_i18n::t!("syntax_help").to_string(),
                sections: crate::help::get_syntax_help()
                    .into_iter()
                    .map(|s| MobileHelpSection {
                        title: s.title,
                        items: s
                            .items
                            .into_iter()
                            .map(|i| MobileHelpItem {
                                keys: i.keys,
                                desc: i.desc,
                                example: i.example,
                            })
                            .collect(),
                    })
                    .collect(),
            },
            MobileHelpCategoryData {
                category: HelpTab::About,
                title: rust_i18n::t!("help_about").to_string(),
                sections: vec![],
            },
        ]
    }

    pub fn get_version_info(&self) -> MobileVersionInfo {
        MobileVersionInfo {
            version: env!("CARGO_PKG_VERSION").to_string(),
            commit: env!("GIT_COMMIT_HASH").to_string(),
        }
    }

    pub fn get_syntax_help(&self) -> Vec<MobileHelpSection> {
        crate::help::get_syntax_help()
            .into_iter()
            .map(|s| MobileHelpSection {
                title: s.title,
                items: s
                    .items
                    .into_iter()
                    .map(|i| MobileHelpItem {
                        keys: i.keys,
                        desc: i.desc,
                        example: i.example,
                    })
                    .collect(),
            })
            .collect()
    }

    pub fn get_available_locales(&self) -> Vec<String> {
        rust_i18n::available_locales!()
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    pub fn suggest(&self, input: String, cursor_byte_idx: i32) -> Vec<MobileSuggestion> {
        let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
        let cals_list = self.get_calendars();
        let calendars = mobile_calendars_to_model(&cals_list);

        let cursor_utf16_idx = cursor_byte_idx; // Kotlin passes UTF-16 index
        let mut byte_to_utf16 = std::collections::BTreeMap::new();
        let mut utf16_to_byte = std::collections::BTreeMap::new();
        let mut b_pos: usize = 0;
        let mut u_pos: i32 = 0;
        byte_to_utf16.insert(0, 0);
        utf16_to_byte.insert(0, 0);
        for c in input.chars() {
            b_pos += c.len_utf8();
            u_pos += c.len_utf16() as i32;
            byte_to_utf16.insert(b_pos, u_pos);
            utf16_to_byte.insert(u_pos, b_pos);
        }

        let actual_byte_idx = utf16_to_byte
            .range(..=cursor_utf16_idx)
            .next_back()
            .map(|(_, &b)| b)
            .unwrap_or(b_pos);

        let store = self.controller.store.blocking_lock();
        let visible_hrefs: Vec<String> = cals_list
            .iter()
            .filter(|c| {
                c.is_visible && !c.is_disabled && !crate::storage::is_system_calendar(&c.href)
            })
            .map(|c| c.href.clone())
            .collect();
        if let Some((range, suggs)) = crate::model::autocomplete::suggest(
            &input,
            actual_byte_idx,
            &store,
            &config.tag_aliases,
            &calendars,
            &visible_hrefs,
        ) {
            suggs
                .into_iter()
                .map(|s| {
                    let start_16 = byte_to_utf16
                        .range(..=range.start)
                        .next_back()
                        .map(|(_, &v)| v)
                        .unwrap_or(0);
                    let end_16 = byte_to_utf16
                        .range(..=range.end)
                        .next_back()
                        .map(|(_, &v)| v)
                        .unwrap_or(start_16);
                    MobileSuggestion {
                        replacement: s.replacement,
                        display: s.display,
                        description: s.description,
                        range_start: start_16,
                        range_end: end_16,
                    }
                })
                .collect()
        } else {
            Vec::new()
        }
    }

    pub fn get_token_context(
        &self,
        raw_word: String,
        kind: MobileSyntaxType,
        context_uid: Option<String>,
    ) -> Option<MobileResolvedDependency> {
        let clean_uid = if matches!(kind, MobileSyntaxType::WikiLink) {
            crate::model::parser::strip_quotes(
                raw_word.trim_start_matches("[[").trim_end_matches("]]"),
            )
        } else {
            let lex_guard = crate::model::parser::LEXICON.read().unwrap();
            let lower = raw_word.to_lowercase();
            match lex_guard.extract_prefix(&raw_word, &lower) {
                Some((_, _, rem_original)) => crate::model::parser::strip_quotes(rem_original),
                None => crate::model::parser::strip_quotes(&raw_word),
            }
        };

        if clean_uid.is_empty() {
            return None;
        }

        let store = self.controller.store.blocking_lock();
        match store.resolve_dependency_ref(&clean_uid, context_uid.as_deref()) {
            Ok(uid) => {
                let summary = store
                    .get_summary(&uid)
                    .unwrap_or_else(|| "Resolving...".to_string());
                Some(MobileResolvedDependency {
                    uid,
                    summary,
                    is_found: true,
                })
            }
            Err(_) => Some(MobileResolvedDependency {
                uid: "".to_string(),
                summary: format!("Unknown: {}", clean_uid),
                is_found: false,
            }),
        }
    }

    pub fn resolve_selection_aliases(&self, selection: String, is_location: bool) -> Vec<String> {
        let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
        crate::model::parser::resolve_selection_aliases(
            &selection,
            is_location,
            &config.tag_aliases,
        )
    }

    pub fn log_message(&self, level: String, tag: String, message: String) {
        match level.to_uppercase().as_str() {
            "ERROR" => log::error!("[{}] {}", tag, message),
            "WARN" => log::warn!("[{}] {}", tag, message),
            "INFO" => log::info!("[{}] {}", tag, message),
            "DEBUG" => log::debug!("[{}] {}", tag, message),
            _ => log::trace!("[{}] {}", tag, message),
        }
    }

    pub async fn reveal_task(&self, uid: String) -> Result<(), MobileError> {
        let mut session = self.session.lock().await;
        let mut config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
        let mut config_changed = false;

        let store_guard = self.controller.store.lock().await;
        let href = store_guard.index.get(&uid).cloned();
        let task_clone = store_guard.get_task_ref(&uid).cloned();

        // Find ancestors that are collapsed
        let mut to_uncollapse = Vec::new();
        if let Some(task) = &task_clone {
            for p_uid in store_guard.collect_ancestor_uids(&task.uid) {
                if let Some(p_task) = store_guard.get_task_ref(&p_uid)
                    && p_task.collapsed
                {
                    to_uncollapse.push(p_uid);
                }
            }
        }
        drop(store_guard);

        if let Some(href) = href {
            session.search_term.clear();
            session.selected_categories.clear();
            session.selected_locations.clear();

            if session.active_calendar_href.as_ref() != Some(&href) {
                session.active_calendar_href = Some(href.clone());
                if config.hidden_calendars.contains(&href) {
                    config.hidden_calendars.retain(|h| h != &href);
                    config_changed = true;
                }
            }

            if let Some(task) = task_clone {
                if task.status.is_done() && config.hide_completed {
                    config.hide_completed = false;
                    config_changed = true;
                }

                if task.status.is_done() {
                    let group_key = task.parent_uid.clone().unwrap_or_default();
                    if !session.expanded_done_groups.contains(&group_key) {
                        session.expanded_done_groups.push(group_key);
                    }
                }
            }
        }

        if config_changed {
            let _ = config.save(self.ctx.as_ref());
        }

        drop(session); // Drop session before dispatching intents

        if !to_uncollapse.is_empty() {
            let mut all_actions = Vec::new();
            let mut store_guard = self.controller.store.lock().await;
            for p_uid in to_uncollapse {
                let intent = crate::model::AppIntent::SetTreeCollapse {
                    uid: p_uid,
                    collapsed: false,
                };
                let (actions, _, _, _) = store_guard.apply_task_intent(&intent, &config);
                all_actions.extend(actions);
            }
            drop(store_guard);

            if !all_actions.is_empty() {
                let _ = self.controller.persist_changes(all_actions).await;
            }
        }

        Ok(())
    }

    pub fn get_daily_note_uid(&self, date_str: String, calendar_href: String) -> Option<String> {
        let date = chrono::NaiveDate::parse_from_str(&date_str, "%Y-%m-%d").ok()?;
        let store = self.controller.store.blocking_lock();
        store
            .get_journal_entry(&calendar_href, date)
            .map(|t| t.uid.clone())
    }

    /// All visible, VJOURNAL-capable collections with their daily note for
    /// `date_str` (`YYYY-MM-DD`; today when unparseable), for the Android
    /// today-note home-screen widget. Returned in exactly the order
    /// `get_calendars` produces, i.e. the order the app shows everywhere
    /// (configured `collection_order` / size sorting applies).
    pub fn get_today_notes(&self, date_str: String) -> Vec<MobileTodayNote> {
        let date = chrono::NaiveDate::parse_from_str(&date_str, "%Y-%m-%d")
            .unwrap_or_else(|_| chrono::Local::now().date_naive());
        // VJOURNAL capability per href, from the on-disk calendar entries.
        let supports: HashMap<String, bool> = load_all_calendar_entries(self.ctx.as_ref())
            .iter()
            .map(|c| {
                (
                    c.href.clone(),
                    c.href.starts_with("local://") || c.supports_vjournal.unwrap_or(false),
                )
            })
            .collect();
        // get_calendars() takes and releases the store lock itself, so call
        // it before locking for the journal entries below.
        let ordered = self.get_calendars();
        let store = self.controller.store.blocking_lock();
        let mut out: Vec<MobileTodayNote> = Vec::new();
        for mc in ordered {
            if mc.is_disabled
                || !mc.is_visible
                || crate::storage::is_system_calendar(&mc.href)
                || !supports.get(&mc.href).copied().unwrap_or(false)
            {
                continue;
            }
            let (entry_uid, preview) = match store.get_journal_entry(&mc.href, date) {
                Some(t) => (
                    Some(t.uid.clone()),
                    crate::model::extractor::description_prose(&t.description)
                        .chars()
                        .take(2000)
                        .collect(),
                ),
                None => (None, String::new()),
            };
            out.push(MobileTodayNote {
                calendar_href: mc.href,
                calendar_name: mc.name,
                calendar_color: mc.color,
                entry_uid,
                preview,
            });
        }
        out
    }

    pub fn get_task_tree_markdown(&self, uid: String) -> String {
        let store = self.controller.store.blocking_lock();
        let cals = load_all_calendar_entries(self.ctx.as_ref());
        let is_journal = store
            .get_task_ref(&uid)
            .map(|t| t.is_journal)
            .unwrap_or(false);
        crate::model::extractor::serialize_task_tree(&store, &uid, &cals, is_journal)
    }

    pub fn export_locations_gpx(&self, uid: String) -> Result<String, MobileError> {
        let store = self.controller.store.blocking_lock();
        let waypoints = store.get_tree_waypoints(&uid);

        if waypoints.is_empty() {
            return Err(MobileError::from(rust_i18n::t!("no_locations").to_string()));
        }

        let mut gpx = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<gpx version=\"1.1\" creator=\"Cfait\" xmlns=\"http://www.topografix.com/GPX/1/1\">\n",
        );
        for (name, geo) in waypoints {
            let parts: Vec<&str> = geo.split(',').collect();
            if parts.len() >= 2 {
                let escaped_name = name
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;");
                gpx.push_str(&format!(
                    "  <wpt lat=\"{}\" lon=\"{}\"><name>{}</name></wpt>\n",
                    parts[0].trim(),
                    parts[1].trim(),
                    escaped_name
                ));
            }
        }
        gpx.push_str("</gpx>");

        Ok(gpx)
    }
}

fn populate_transient(t: &mut Task, store: &TaskStore, aliases: &HashMap<String, Vec<String>>) {
    t.has_blocking_tasks = store.has_tasks_blocking(&t.uid);
    t.has_related_tasks = store.has_tasks_related_to(&t.uid);
    t.has_subtasks = store.children_index.contains_key(&t.uid);
    let now = Utc::now();
    t.is_future_start = !t.has_anchored_recurrence_start()
        && t.dtstart
            .as_ref()
            .is_some_and(|start| start.to_start_comparison_time() > now);
    t.is_overdue = t
        .due
        .as_ref()
        .map(|d| !t.status.is_done() && d.to_comparison_time() < now)
        .unwrap_or(false);
    t.is_blocked = store.is_blocked(t);
    let (p_tags, p_loc) = if let Some(p_uid) = &t.parent_uid {
        if let Some(p) = store.get_task_ref(p_uid) {
            (p.categories.iter().cloned().collect(), p.locations.clone())
        } else {
            (HashSet::new(), Vec::new())
        }
    } else {
        (HashSet::new(), Vec::new())
    };
    let (visible_tags, visible_locations) = t.resolve_visual_attributes(&p_tags, &p_loc, aliases);
    t.visible_categories = visible_tags;
    t.visible_locations = visible_locations;
}

/// Display string for a UTC timestamp in the active calendar system.
/// Replaces Kotlin-side ISO formatting so all displayed dates follow
/// `calendar_system`.
fn format_datetime_display(d: chrono::DateTime<chrono::Utc>) -> String {
    let local = d.with_timezone(&chrono::Local);
    format!(
        "{} {}",
        crate::model::calendar::format_ymd(
            local.date_naive(),
            crate::model::calendar::calendar_system()
        ),
        local.format("%H:%M")
    )
}

/// Display string for a completion timestamp in the active calendar system.
fn completed_date_display(t: &Task) -> String {
    t.completion_date()
        .map(format_datetime_display)
        .unwrap_or_default()
}

fn task_to_mobile(t: &Task, store: &TaskStore) -> MobileTask {
    let smart = t.to_smart_string();
    let status_str = format!("{:?}", t.status);

    let mut blocked_by_names = Vec::new();
    let mut blocked_by_uids = Vec::new();
    for dep_uid in &t.dependencies {
        if let Some(summary) = store.get_summary(dep_uid) {
            blocked_by_names.push(summary);
            blocked_by_uids.push(dep_uid.clone());
        }
    }

    let blocking_pairs = store.get_tasks_blocking(&t.uid);
    let (blocking_uids, blocking_names): (Vec<String>, Vec<String>) =
        blocking_pairs.into_iter().unzip();

    let mut related_to_names = Vec::new();
    let mut related_to_uids = Vec::new();
    for rel_uid in &t.related_to {
        if let Some(summary) = store.get_summary(rel_uid) {
            related_to_names.push(summary);
            related_to_uids.push(rel_uid.clone());
        }
    }

    let (due_iso, due_allday) = match &t.due {
        Some(DateType::AllDay(d)) => (Some(d.format("%Y-%m-%d").to_string()), true),
        Some(DateType::Specific(dt)) => (Some(dt.to_rfc3339()), false),
        Some(DateType::Month(y, m)) => (Some(format!("{:04}-{:02}", y, m)), true),
        Some(DateType::Year(y)) => (Some(format!("{:04}", y)), true),
        None => (None, false),
    };

    let (start_iso, start_allday) = match &t.dtstart {
        Some(DateType::AllDay(d)) => (Some(d.format("%Y-%m-%d").to_string()), true),
        Some(DateType::Specific(dt)) => (Some(dt.to_rfc3339()), false),
        Some(DateType::Month(y, m)) => (Some(format!("{:04}-{:02}", y, m)), true),
        Some(DateType::Year(y)) => (Some(format!("{:04}", y)), true),
        None => (None, false),
    };

    let completed_date_iso = t.completion_date().map(|d| d.to_rfc3339());
    let created_date_iso = t.created_date().map(|d| d.to_rfc3339());
    let last_modified_date_iso = t.last_modified_date().map(|d| d.to_rfc3339());

    let due_date_display = t
        .due
        .as_ref()
        .map(|d| d.format_display())
        .unwrap_or_default();
    let start_date_display = t
        .dtstart
        .as_ref()
        .map(|d| d.format_display())
        .unwrap_or_default();

    let has_alarms = !t
        .alarms
        .iter()
        .all(|a| a.acknowledged.is_some() || a.is_snooze());

    let tree_location_count = store.count_tree_locations(&t.uid) as u32;

    let (v_type, v_payload) = ("none".to_string(), "".to_string());

    let mut goal_progress_str = None;
    let mut goal_target_str = None;
    let mut goal_history = Vec::new();
    let mut rrule_history_stat = None;

    if let Some(rrule) = &t.rrule {
        let (count, _, key) = store.get_completion_history_stats(&t.uid, rrule);
        if count > 0 {
            let window_str = rust_i18n::t!(key).to_string();
            let text = if count == 1 {
                rust_i18n::t!("habit_completed_in_past.one", window = window_str).to_string()
            } else {
                rust_i18n::t!(
                    "habit_completed_in_past.other",
                    count = count,
                    window = window_str
                )
                .to_string()
            };
            rrule_history_stat = Some(text);
        }
    }

    if let Some(goal) = t.get_effective_goal() {
        let (progress, history) =
            store.calculate_goal_progress_and_history(&format!("task:{}", t.uid), &goal, 7);
        goal_history = history;
        if t.goal.is_some() {
            let (c_str, t_str) = if goal.goal_type == crate::config::GoalType::Duration {
                crate::model::parser::format_goal_duration(progress, goal.target)
            } else {
                (progress.to_string(), goal.target.to_string())
            };
            goal_progress_str = Some(c_str);
            goal_target_str = Some(goal.format_target_display(&t_str));
        }
    }

    MobileTask {
        uid: t.uid.clone(),
        summary: t.summary.clone(),
        description: t.description.clone(),
        is_done: t.status.is_done(),
        percent_complete: t.percent_complete,
        priority: t.priority,
        due_date_iso: due_iso,
        completed_date_iso,
        completed_date_display: completed_date_display(t),
        is_allday_due: due_allday,
        start_date_iso: start_iso,
        is_allday_start: start_allday,
        has_alarms,
        is_future_start: t.is_future_start,
        is_due_today: t.is_due_today,
        duration_mins: t.estimated_duration,
        duration_max_mins: t.estimated_duration_max,
        calendar_href: t.calendar_href.clone(),
        categories: t.categories.clone(),
        is_recurring: t.rrule.is_some(),
        is_relative_recurrence: t.is_relative_recurrence(),
        parent_uid: t.parent_uid.clone(),
        smart_string: smart,
        depth: t.depth as u32,
        is_blocked: t.is_blocked,
        status_string: status_str,
        blocked_by_names,
        blocked_by_uids,
        blocking_uids,
        blocking_names,
        related_to_uids,
        related_to_names,
        is_paused: t.is_paused(),
        has_subtasks: t.has_subtasks,
        has_blocking_tasks: t.has_blocking_tasks,
        has_related_tasks: t.has_related_tasks,
        has_visible_subtasks: t.has_visible_subtasks,
        tree_location_count,
        locations: t.locations.clone(),
        url: t.url.clone(),
        geo: t.geo.clone(),
        time_spent_seconds: store.get_aggregated_time_seconds(&t.uid),
        last_started_at: t.last_started_at,
        sessions: t
            .sessions
            .iter()
            .map(|s| MobileWorkSession {
                start_ms: s.start * 1000,
                end_ms: s.end * 1000,
            })
            .collect(),
        virtual_type: v_type,
        virtual_payload: v_payload,
        is_collapsed: t.collapsed,
        pinned: t.pinned,
        has_extractable_subtasks: t.has_extractable_subtasks(),
        is_permanent: t.permanent,
        created_date_iso,
        created_date_display: t
            .created_date()
            .map(format_datetime_display)
            .unwrap_or_default(),
        last_modified_date_iso,
        last_modified_date_display: t
            .last_modified_date()
            .map(format_datetime_display)
            .unwrap_or_default(),
        goal_progress_str,
        goal_target_str,
        goal_history,
        rrule_history_stat,
        visible_categories: t.visible_categories.clone(),
        visible_locations: t.visible_locations.clone(),
        is_search_context: t.is_search_context,
        is_note: t.is_note || t.is_journal,
        is_journal: t.is_journal,
        due_date_display,
        start_date_display,
    }
}

fn task_to_summary(t: &Task, subtree_time: &HashMap<String, u64>) -> MobileTaskSummary {
    // Prose-only view for previews: child shadow lines stay in the
    // description to pin positions but read as uid-tagged noise in rows.
    let desc_prose = if t.description.is_empty() {
        String::new()
    } else {
        crate::model::extractor::description_prose(&t.description)
    };
    // A flat document (journal page, is:flat/is:doc task) keeps its
    // description as the document itself. Rendering its headers and plain
    // list items under the row would make the document look like a pile of
    // sub-items, which is exactly what is:page/is:flat exist to avoid.
    // Suppress only the inline preview (mirrors TUI and GUI); the
    // has_description flag still marks the row as openable.
    let has_desc = !desc_prose.is_empty();
    let prose_desc = if t.is_flat_doc() {
        String::new()
    } else {
        desc_prose
    };

    let status_str = format!("{:?}", t.status);

    let (due_iso, due_allday) = match &t.due {
        Some(DateType::AllDay(d)) => (Some(d.format("%Y-%m-%d").to_string()), true),
        Some(DateType::Specific(dt)) => (Some(dt.to_rfc3339()), false),
        Some(DateType::Month(y, m)) => (Some(format!("{:04}-{:02}", y, m)), true),
        Some(DateType::Year(y)) => (Some(format!("{:04}", y)), true),
        None => (None, false),
    };

    let (start_iso, start_allday) = match &t.dtstart {
        Some(DateType::AllDay(d)) => (Some(d.format("%Y-%m-%d").to_string()), true),
        Some(DateType::Specific(dt)) => (Some(dt.to_rfc3339()), false),
        Some(DateType::Month(y, m)) => (Some(format!("{:04}-{:02}", y, m)), true),
        Some(DateType::Year(y)) => (Some(format!("{:04}", y)), true),
        None => (None, false),
    };

    let has_alarms = !t
        .alarms
        .iter()
        .all(|a| a.acknowledged.is_some() || a.is_snooze());

    let completed_date_iso = t.completion_date().map(|d| d.to_rfc3339());

    let due_date_display = t
        .due
        .as_ref()
        .map(|d| d.format_display())
        .unwrap_or_default();
    let start_date_display = t
        .dtstart
        .as_ref()
        .map(|d| d.format_display())
        .unwrap_or_default();

    MobileTaskSummary {
        uid: t.uid.clone(),
        summary: t.summary.clone(),
        status_string: status_str,
        priority: t.priority,
        is_done: t.status.is_done(),
        is_paused: t.is_paused(),
        is_note: t.is_note || t.is_journal,
        is_journal: t.is_journal,
        depth: t.depth as u32,
        calendar_href: t.calendar_href.clone(),
        visible_categories: t.visible_categories.clone(),
        visible_locations: t.visible_locations.clone(),
        due_date_iso: due_iso,
        is_allday_due: due_allday,
        is_due_today: t.is_due_today,
        completed_date_iso,
        completed_date_display: completed_date_display(t),
        start_date_iso: start_iso,
        is_allday_start: start_allday,
        is_future_start: t.is_future_start,
        has_alarms,
        duration_mins: t.estimated_duration,
        duration_max_mins: t.estimated_duration_max,
        percent_complete: t.percent_complete,
        is_blocked: t.is_blocked,
        has_subtasks: t.has_subtasks,
        has_blocking_tasks: t.has_blocking_tasks,
        has_related_tasks: t.has_related_tasks,
        has_visible_subtasks: t.has_visible_subtasks,
        tree_location_count: t.tree_location_count as u32,
        url: t.url.clone(),
        first_url: t.first_url(),
        geo: t.geo.clone(),
        time_spent_seconds: *subtree_time.get(&t.uid).unwrap_or(&0),
        last_started_at: t.last_started_at,
        is_recurring: t.rrule.is_some(),
        is_relative_recurrence: t.is_relative_recurrence(),
        parent_uid: t.parent_uid.clone(),
        has_description: has_desc,
        description_inline: prose_desc
            .lines()
            .filter(|l| !l.trim().is_empty())
            .take(3)
            .collect::<Vec<&str>>()
            .join("\n"),
        has_related_to: !t.related_to.is_empty(),
        is_search_context: t.is_search_context,
        visible: true,
        is_collapsed: t.collapsed,
        due_date_display,
        start_date_display,
    }
}

/// Merge remote (Cache) and local (LocalCalendarRegistry) calendar entries into one list.
fn load_all_calendar_entries(ctx: &dyn AppContext) -> Vec<crate::model::CalendarListEntry> {
    let mut cals = crate::cache::Cache::load_calendars(ctx).unwrap_or_default();
    if let Ok(locals) = crate::storage::LocalCalendarRegistry::load(ctx) {
        cals.extend(locals);
    }
    cals
}

/// The collection a journal entry should actually be written to: the
/// requested one when it supports VJOURNAL, else the best fallback (see
/// `resolve_journal_target`). Keeps journal entries off collections the
/// server would reject, e.g. a VTODO-only calendar picked as the active
/// tab.
fn journal_write_target(ctx: &dyn AppContext, requested: &str) -> String {
    let config = crate::config::Config::load(ctx).unwrap_or_default();
    let calendars = load_all_calendar_entries(ctx);
    crate::model::resolve_journal_target(
        requested,
        &calendars,
        config.default_calendar.as_deref(),
        &config.hidden_calendars,
        &config.disabled_calendars,
    )
}

/// Convert the FFI-facing `MobileCalendar` list into the core `CalendarListEntry` list.
fn mobile_calendars_to_model(cals: &[MobileCalendar]) -> Vec<crate::model::CalendarListEntry> {
    cals.iter()
        .map(|c| crate::model::CalendarListEntry {
            name: c.name.clone(),
            href: c.href.clone(),
            color: c.color.clone(),
            supports_vjournal: None,
            supports_vevent: None,
        })
        .collect()
}

/// Filter firing alarm-index entries against the store and map them to FFI records.
///
/// Entries arrive sorted by trigger time. When several alarms of the same task
/// trigger at the same moment (e.g. two snooze chains of one doubled reminder),
/// only the first is surfaced; the rest are dropped so the user is not
/// notified twice.
fn firing_entries_to_mobile(
    store: &TaskStore,
    entries: Vec<AlarmIndexEntry>,
) -> Vec<MobileAlarmInfo> {
    let mut last_kept_ms: HashMap<String, i64> = HashMap::new();
    entries
        .into_iter()
        .filter(|e| {
            store.get_task_ref(&e.task_uid).is_some_and(|task| {
                !task.status.is_done() && !crate::storage::is_system_calendar(&task.calendar_href)
            })
        })
        .filter(|e| match last_kept_ms.get(&e.task_uid) {
            Some(last) if (e.trigger_ms - last).abs() < 60_000 => false,
            _ => {
                last_kept_ms.insert(e.task_uid.clone(), e.trigger_ms);
                true
            }
        })
        .map(|e| MobileAlarmInfo {
            task_uid: e.task_uid,
            alarm_uid: e.alarm_uid,
            title: e.task_title,
            body: e
                .description
                .unwrap_or_else(|| rust_i18n::t!("reminder").to_string()),
        })
        .collect()
}

#[derive(uniffi::Object)]
pub struct CfaitMobile {
    controller: TaskController,
    alarm_index_cache: Arc<Mutex<Option<AlarmIndex>>>,
    ctx: Arc<dyn AppContext>,
    session: Arc<Mutex<crate::model::SessionState>>,
}

fn load_mobile_config_with_credentials(ctx: &dyn AppContext) -> Config {
    match Config::load_with_credentials(ctx) {
        Ok(config) => config,
        Err(err) => {
            #[cfg(target_os = "android")]
            log::warn!(
                "Falling back to config-only load after credential load failure: {}",
                err
            );
            #[cfg(not(target_os = "android"))]
            let _ = err;
            Config::load(ctx).unwrap_or_default()
        }
    }
}

fn apply_mobile_credentials_update(config: &mut Config, user: &str, pass: &str) {
    let previous_username = config.username.clone();
    config.username = user.to_string();

    if !pass.is_empty() {
        config.password = pass.to_string();
    } else if !previous_username.is_empty() && previous_username != user {
        // The Android settings UI intentionally leaves stored passwords blank on reload.
        // Preserve credentials for the same account, but avoid reusing one account's
        // password for a different username when the field is left untouched.
        config.password.clear();
    }
}

#[uniffi::export]
impl CfaitMobile {
    #[uniffi::constructor]
    pub fn new(android_files_dir: String) -> Self {
        let ctx: Arc<dyn AppContext> =
            Arc::new(StandardContext::new(Some(PathBuf::from(android_files_dir))));

        let config = crate::config::Config::load(ctx.as_ref()).unwrap_or_default();
        crate::system::init_logging(
            ctx.as_ref(),
            false,
            Some(config.log_level.to_level_filter()),
        );
        crate::system::init_keyring();

        let store = Arc::new(Mutex::new(TaskStore::new(ctx.clone())));
        let client = Arc::new(Mutex::new(None));
        let controller = TaskController::new(store, client, ctx.clone());

        let config = crate::config::Config::load(ctx.as_ref()).unwrap_or_default();
        crate::model::parser::set_configured_date_formats(config.date_format.chrono_formats());
        crate::model::calendar::set_calendar_system(config.calendar_system);
        let session = crate::model::SessionState {
            expanded_tags: config.expanded_tags,
            expanded_locations: config.expanded_locations,
            ..Default::default()
        };

        let c_clone = controller.clone();
        if let Some(runtime) = TOKIO_RUNTIME.get() {
            runtime.spawn(async move {
                let _ = c_clone.prune_trash().await;
            });
        } else {
            #[cfg(target_os = "android")]
            log::error!("Tokio runtime not initialized before CfaitMobile::new() was called!");
        }

        Self {
            controller,
            alarm_index_cache: Arc::new(Mutex::new(None)),
            ctx,
            session: Arc::new(Mutex::new(session)),
        }
    }

    pub fn create_debug_export(&self) -> Result<String, MobileError> {
        self.create_debug_export_internal()
    }

    pub fn get_current_data_dir(&self) -> Result<String, MobileError> {
        self.ctx
            .get_data_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .map_err(|e| MobileError::from(e.to_string()))
    }

    pub fn set_locale(&self, locale: String) {
        crate::config::set_locale_with_fallback(&locale);
    }

    pub fn has_unsynced_changes(&self) -> bool {
        !crate::journal::Journal::load(self.ctx.as_ref()).is_empty()
    }

    /// The persisted reason the sync queue head is failing, if any. Cleared
    /// when the queue empties, so this only reports an actual sync error.
    pub fn last_sync_error(&self) -> Option<MobileSyncError> {
        crate::journal::Journal::load(self.ctx.as_ref())
            .last_error
            .map(|e| MobileSyncError {
                summary: e.summary,
                message: e.message,
                attempts: e.attempts,
            })
    }

    pub fn has_any_tasks(&self) -> bool {
        self.controller.store.blocking_lock().has_any_tasks()
    }

    pub fn export_local_ics(&self, calendar_href: String) -> Result<String, MobileError> {
        // For local collections, read from disk; for remote, read from in-memory store
        if calendar_href.starts_with("local://") {
            let tasks = LocalStorage::load_for_href(self.ctx.as_ref(), &calendar_href)
                .map_err(|e| MobileError::from(e.to_string()))?;
            LocalStorage::to_ics_string(&tasks).map_err(MobileError::from)
        } else {
            let store = self.controller.store.blocking_lock();
            let tasks: Vec<Task> = store
                .calendars
                .get(&calendar_href)
                .map(|m| m.values().cloned().collect())
                .unwrap_or_default();
            LocalStorage::to_ics_string(&tasks).map_err(MobileError::from)
        }
    }

    pub fn import_local_ics(
        &self,
        calendar_href: String,
        ics_content: String,
    ) -> Result<String, MobileError> {
        // Prevent importing to trash or recovery calendars
        if crate::storage::is_system_calendar(&calendar_href) {
            return Err(MobileError::from(
                rust_i18n::t!("error_cannot_import_to_system_calendar").to_string(),
            ));
        }

        let count = if calendar_href.starts_with("local://") {
            LocalStorage::import_from_ics(self.ctx.as_ref(), &calendar_href, &ics_content)
                .map_err(|e| MobileError::from(e.to_string()))?
        } else {
            // Remote collection: parse ICS, then push to journal and store synchronously
            let tasks = LocalStorage::parse_ics(&calendar_href, &ics_content)
                .map_err(|e| MobileError::from(e.to_string()))?;

            let mut count = 0;
            for mut task in tasks {
                // Set the proper remote HREF (same logic as controller.create_task)
                let cal_path = task.calendar_href.clone();
                let filename = format!("{}.ics", task.uid);
                let full_href = if cal_path.ends_with('/') {
                    format!("{}{}", cal_path, filename)
                } else {
                    format!("{}/{}", cal_path, filename)
                };
                task.href = full_href;
                task.etag = PENDING_REFRESH_ETAG.to_string();

                crate::journal::Journal::push(
                    self.ctx.as_ref(),
                    crate::journal::Action::Create(task.clone()),
                )
                .map_err(|e| MobileError::from(e.to_string()))?;
                self.controller.store.blocking_lock().add_task(task);
                count += 1;
            }
            if count == 0 {
                return Err(MobileError::from("Failed to import any tasks".to_string()));
            }
            count
        };

        Ok(crate::i18n::t_plural("import_success", count))
    }

    pub fn extract_list_prefix(&self, line: String) -> String {
        crate::model::extractor::extract_list_prefix(&line)
    }

    pub fn extract_highlight_terms(&self, query: String) -> Vec<String> {
        crate::model::matcher::extract_highlight_terms(&query)
    }

    pub fn parse_smart_string(&self, input: String, is_search: bool) -> Vec<MobileSyntaxToken> {
        let tokens = tokenize_smart_input(&input, is_search);
        let mut byte_to_utf16 = std::collections::BTreeMap::new();
        let mut byte_pos = 0;
        let mut utf16_pos = 0;
        byte_to_utf16.insert(0, 0);
        for c in input.chars() {
            byte_pos += c.len_utf8();
            utf16_pos += c.len_utf16();
            byte_to_utf16.insert(byte_pos, utf16_pos as i32);
        }
        tokens
            .into_iter()
            .map(|t| {
                let start_16 = byte_to_utf16
                    .range(..=t.start)
                    .next_back()
                    .map(|(_, &v)| v)
                    .unwrap_or(0);
                let end_16 = byte_to_utf16
                    .range(..=t.end)
                    .next_back()
                    .map(|(_, &v)| v)
                    .unwrap_or(start_16);
                MobileSyntaxToken {
                    kind: MobileSyntaxType::from(t.kind),
                    start: start_16,
                    end: end_16,
                }
            })
            .collect()
    }

    pub fn undo(&self) -> Result<Option<String>, MobileError> {
        let mut history = self.controller.undo_history.blocking_lock();
        if let Some(record) = history.pop_undo() {
            let mut store = self.controller.store.blocking_lock();
            store.apply_actions(&record.reverse);
            drop(store);

            history.push_redo(record.clone());

            let c_clone = self.controller.clone();
            if let Some(runtime) = TOKIO_RUNTIME.get() {
                runtime.spawn(async move {
                    let _ = c_clone.persist_changes(record.reverse).await;
                });
            }
            Ok(Some(record.description))
        } else {
            Ok(None)
        }
    }

    pub fn redo(&self) -> Result<Option<String>, MobileError> {
        let mut history = self.controller.undo_history.blocking_lock();
        if let Some(record) = history.pop_redo() {
            let mut store = self.controller.store.blocking_lock();
            store.apply_actions(&record.forward);
            drop(store);

            history.push_undo(record.clone());

            let c_clone = self.controller.clone();
            if let Some(runtime) = TOKIO_RUNTIME.get() {
                runtime.spawn(async move {
                    let _ = c_clone.persist_changes(record.forward).await;
                });
            }
            Ok(Some(record.description))
        } else {
            Ok(None)
        }
    }

    pub async fn empty_trash(&self) -> Result<u32, MobileError> {
        let count = self
            .controller
            .empty_trash()
            .await
            .map_err(MobileError::from)?;
        Ok(count as u32)
    }

    pub fn get_config(&self) -> MobileConfig {
        let c = load_mobile_config_with_credentials(self.ctx.as_ref());
        let oidc_signed_in = crate::client::oidc::load_bundle(&c.oidc_keyring_key()).is_some();
        MobileConfig {
            url: c.url,
            local_url: c.local_url,
            username: c.username,
            password: c.password,
            auth_mode: match c.auth_mode {
                crate::config::AuthMode::Basic => "basic".to_string(),
                crate::config::AuthMode::Bearer => "bearer".to_string(),
                crate::config::AuthMode::Oidc => "oidc".to_string(),
            },
            oidc_issuer: c.oidc_issuer,
            oidc_client_id: c.oidc_client_id,
            oidc_signed_in,
            tls_client_cert_path: c.tls_client_cert_path,
            tls_client_key_path: c.tls_client_key_path,
            data_dir: c.data_dir,
            default_calendar: c.default_calendar,
            allow_insecure: c.allow_insecure_certs,
            hide_completed: c.hide_completed,
            hide_aliases_in_sidebar: c.hide_aliases_in_sidebar,
            strikethrough_completed: c.strikethrough_completed,
            dim_future_tasks: c.dim_future_tasks,
            tag_aliases: c.tag_aliases,
            disabled_calendars: c.disabled_calendars,
            sort_cutoff_days: c.sort_cutoff_days,
            sort_standard_by_priority: c.sort_standard_by_priority,
            sort_preset: c.sort_preset.to_string(),
            date_format: c.date_format.name().to_string(),
            calendar_system: c.calendar_system.name().to_string(),
            paused_sort_behavior: match c.paused_sort_behavior {
                crate::config::PausedSortBehavior::Top => "top".to_string(),
                crate::config::PausedSortBehavior::None => "none".to_string(),
                crate::config::PausedSortBehavior::Tiebreak => "tiebreak".to_string(),
            },
            sort_tiebreak_recent: c.sort_tiebreak_recent,
            urgent_days: c.urgent_days_horizon,
            urgent_prio: c.urgent_priority_threshold,
            default_priority: c.default_priority,
            start_grace_period_days: c.start_grace_period_days,
            auto_reminders: c.auto_reminders,
            default_reminder_time: c.default_reminder_time,
            snooze_short: c.snooze_short_mins,
            create_events_for_tasks: c.create_events_for_tasks,
            delete_events_on_completion: c.delete_events_on_completion,
            auto_refresh_interval: c.auto_refresh_interval_mins,
            trash_retention: c.trash_retention_days,
            max_done_roots: c.max_done_roots as u32,
            max_done_subtasks: c.max_done_subtasks as u32,
            show_ongoing_notifications: c.show_ongoing_notifications,
            show_inline_descriptions: c.show_inline_descriptions,
            show_quick_filter: c.show_quick_filter,
            quick_filter_term: c.quick_filter_term,
            quick_filter_icon: c.quick_filter_icon,
            sync_settings: c.sync_settings,
            goals: c
                .goals
                .into_iter()
                .map(|(k, v)| {
                    let mt = match v.goal_type {
                        crate::config::GoalType::Count => MobileGoalType::Count,
                        crate::config::GoalType::Duration => MobileGoalType::Duration,
                    };
                    let m_unit = match v.interval.unit {
                        crate::config::IntervalUnit::Days => MobileIntervalUnit::Days,
                        crate::config::IntervalUnit::Weeks => MobileIntervalUnit::Weeks,
                        crate::config::IntervalUnit::Months => MobileIntervalUnit::Months,
                        crate::config::IntervalUnit::Years => MobileIntervalUnit::Years,
                    };
                    (
                        k,
                        MobileGoal {
                            goal_type: mt,
                            target: v.target,
                            interval: MobileInterval {
                                amount: v.interval.amount,
                                unit: m_unit,
                            },
                        },
                    )
                })
                .collect(),
            default_duration_goal_mins: c.default_duration_goal_mins,
            sessions_count_as_completions: c.sessions_count_as_completions,
            default_location_radius_m: c.default_location_radius_m,
            location_reminders_enabled: c.location_reminders_enabled,
            show_calendars_tab: c.show_calendars_tab,
            show_tags_tab: c.show_tags_tab,
            show_locations_tab: c.show_locations_tab,
            show_goals_tab: c.show_goals_tab,
            show_journal_tab: c.show_journal_tab,
            show_task_goals_in_sidebar: c.show_task_goals_in_sidebar,
            sort_collections_by_size: c.sort_collections_by_size,
            expanded_tags: c.expanded_tags,
            expanded_locations: c.expanded_locations,
            expanded_done_groups: Vec::new(),
            show_undo_snackbar: c.show_undo_snackbar,
            celebrate_completions: c.celebrate_completions,
            first_day_of_week: match c.first_day_of_week {
                crate::config::FirstDayOfWeek::Monday => MobileFirstDayOfWeek::Monday,
                crate::config::FirstDayOfWeek::Sunday => MobileFirstDayOfWeek::Sunday,
                crate::config::FirstDayOfWeek::Saturday => MobileFirstDayOfWeek::Saturday,
            },
        }
    }

    pub fn parse_duration_string(&self, val: String) -> Option<u32> {
        crate::model::parser::parse_duration(&val)
    }

    /// Total minutes of a free-form reminder duration (`2h 30m`), parsed the
    /// same way as `rem:` duration values; None when any token is
    /// unrecognized, so the reminder picker can reject typos before inserting
    /// a token whose tail would leak into the task summary.
    pub fn parse_reminder_duration_minutes(&self, input: String) -> Option<u32> {
        crate::model::parser::parse_reminder_duration(&input)
    }

    /// Meter radius of a location-reminder modifier (`500`, `500m`); None
    /// when malformed.
    pub fn parse_location_reminder_radius_m(&self, input: String) -> Option<u32> {
        crate::model::parser::parse_meters(&input)
    }

    pub async fn add_session(&self, uid: String, input: String) -> Result<(), MobileError> {
        if let Some(session) = crate::model::parser::parse_session_input(&input) {
            let mut store = self.controller.store.lock().await;
            if let Some((task, _)) = store.get_task_mut(&uid) {
                task.add_session(session);
                task.sequence += 1;
                let cloned = task.clone();
                drop(store);
                self.controller
                    .update_task(cloned)
                    .await
                    .map_err(MobileError::from)?;
                self.rebuild_alarm_index().await;
                Ok(())
            } else {
                Err(MobileError::from(
                    rust_i18n::t!("error_task_not_found").to_string(),
                ))
            }
        } else {
            Err(MobileError::from(
                rust_i18n::t!("error_format", msg = "Invalid time format").to_string(),
            ))
        }
    }

    pub async fn edit_session(
        &self,
        uid: String,
        index: u32,
        input: String,
    ) -> Result<(), MobileError> {
        if let Some(session) = crate::model::parser::parse_session_input(&input) {
            let mut store = self.controller.store.lock().await;
            if let Some((task, _)) = store.get_task_mut(&uid) {
                let idx = index as usize;
                task.remove_session(idx);
                task.add_session(session);
                task.sequence += 1;
                let cloned = task.clone();
                drop(store);
                self.controller
                    .update_task(cloned)
                    .await
                    .map_err(MobileError::from)?;
                self.rebuild_alarm_index().await;
                Ok(())
            } else {
                Err(MobileError::from(
                    rust_i18n::t!("error_task_not_found").to_string(),
                ))
            }
        } else {
            Err(MobileError::from(
                rust_i18n::t!("error_format", msg = "Invalid time format").to_string(),
            ))
        }
    }

    pub async fn delete_session(&self, uid: String, index: u32) -> Result<(), MobileError> {
        let mut store = self.controller.store.lock().await;
        if let Some((task, _)) = store.get_task_mut(&uid) {
            let idx = index as usize;
            task.remove_session(idx);
            task.sequence += 1;
            let cloned = task.clone();
            drop(store);
            self.controller
                .update_task(cloned)
                .await
                .map_err(MobileError::from)?;
            self.rebuild_alarm_index().await;
            Ok(())
        } else {
            Err(MobileError::from(
                rust_i18n::t!("error_task_not_found").to_string(),
            ))
        }
    }

    pub fn save_config(&self, config: MobileConfig) -> Result<(), MobileError> {
        let mut c = load_mobile_config_with_credentials(self.ctx.as_ref());
        let old_c = c.clone();
        c.url = config.url;
        c.local_url = config.local_url;
        apply_mobile_credentials_update(&mut c, &config.username, &config.password);
        c.auth_mode = match config.auth_mode.as_str() {
            "bearer" => crate::config::AuthMode::Bearer,
            "oidc" => crate::config::AuthMode::Oidc,
            _ => crate::config::AuthMode::Basic,
        };
        c.oidc_issuer = config.oidc_issuer;
        c.oidc_client_id = config.oidc_client_id;
        c.tls_client_cert_path = config.tls_client_cert_path;
        c.tls_client_key_path = config.tls_client_key_path;
        c.data_dir = config.data_dir;
        c.allow_insecure_certs = config.allow_insecure;
        c.hide_completed = config.hide_completed;
        c.hide_aliases_in_sidebar = config.hide_aliases_in_sidebar;
        c.strikethrough_completed = config.strikethrough_completed;
        c.dim_future_tasks = config.dim_future_tasks;
        c.tag_aliases = config.tag_aliases;
        c.disabled_calendars = config.disabled_calendars;
        c.sort_cutoff_days = config.sort_cutoff_days;
        c.sort_standard_by_priority = config.sort_standard_by_priority;
        c.paused_sort_behavior = match config.paused_sort_behavior.as_str() {
            "top" => crate::config::PausedSortBehavior::Top,
            "none" => crate::config::PausedSortBehavior::None,
            _ => crate::config::PausedSortBehavior::Tiebreak,
        };
        c.sort_tiebreak_recent = config.sort_tiebreak_recent;
        c.sort_preset = config.sort_preset.parse().unwrap_or_default();
        c.date_format = config.date_format.parse().unwrap_or_default();
        crate::model::parser::set_configured_date_formats(c.date_format.chrono_formats());
        c.calendar_system = config.calendar_system.parse().unwrap_or_default();
        crate::model::calendar::set_calendar_system(c.calendar_system);
        c.urgent_days_horizon = config.urgent_days;
        c.urgent_priority_threshold = config.urgent_prio;
        c.default_priority = config.default_priority;
        c.start_grace_period_days = config.start_grace_period_days;
        c.auto_reminders = config.auto_reminders;
        c.default_reminder_time = config.default_reminder_time;
        c.snooze_short_mins = config.snooze_short;
        c.create_events_for_tasks = config.create_events_for_tasks;
        c.delete_events_on_completion = config.delete_events_on_completion;
        c.auto_refresh_interval_mins = config.auto_refresh_interval;
        c.trash_retention_days = config.trash_retention;

        c.max_done_roots = config.max_done_roots as usize;
        c.max_done_subtasks = config.max_done_subtasks as usize;
        c.show_ongoing_notifications = config.show_ongoing_notifications;
        c.show_inline_descriptions = config.show_inline_descriptions;
        c.show_quick_filter = config.show_quick_filter;
        c.quick_filter_term = config.quick_filter_term;
        c.quick_filter_icon = config.quick_filter_icon;
        c.sync_settings = config.sync_settings;
        c.show_undo_snackbar = config.show_undo_snackbar;
        c.celebrate_completions = config.celebrate_completions;

        c.goals = config
            .goals
            .into_iter()
            .map(|(k, v)| {
                let t = match v.goal_type {
                    MobileGoalType::Count => crate::config::GoalType::Count,
                    MobileGoalType::Duration => crate::config::GoalType::Duration,
                };
                let p = match v.interval.unit {
                    MobileIntervalUnit::Days => crate::config::IntervalUnit::Days,
                    MobileIntervalUnit::Weeks => crate::config::IntervalUnit::Weeks,
                    MobileIntervalUnit::Months => crate::config::IntervalUnit::Months,
                    MobileIntervalUnit::Years => crate::config::IntervalUnit::Years,
                };
                (
                    k,
                    crate::config::Goal {
                        goal_type: t,
                        target: v.target,
                        interval: crate::config::Interval {
                            amount: v.interval.amount,
                            unit: p,
                        },
                    },
                )
            })
            .collect();
        c.default_duration_goal_mins = config.default_duration_goal_mins;
        c.sessions_count_as_completions = config.sessions_count_as_completions;
        c.default_location_radius_m = config.default_location_radius_m;
        c.location_reminders_enabled = config.location_reminders_enabled;
        c.show_calendars_tab = config.show_calendars_tab;
        c.show_tags_tab = config.show_tags_tab;
        c.show_locations_tab = config.show_locations_tab;
        c.show_goals_tab = config.show_goals_tab;
        c.show_journal_tab = config.show_journal_tab;
        c.sort_collections_by_size = config.sort_collections_by_size;
        c.first_day_of_week = match config.first_day_of_week {
            MobileFirstDayOfWeek::Monday => crate::config::FirstDayOfWeek::Monday,
            MobileFirstDayOfWeek::Sunday => crate::config::FirstDayOfWeek::Sunday,
            MobileFirstDayOfWeek::Saturday => crate::config::FirstDayOfWeek::Saturday,
        };
        // Selecting Jalali defaults the week start to Saturday (the Jalali
        // week start) while it is still the Monday default; a deliberate
        // Monday choice is overridden once, visibly, and can be changed back
        // in settings.
        if c.calendar_system == crate::config::CalendarSystem::Jalali
            && old_c.calendar_system != crate::config::CalendarSystem::Jalali
            && c.first_day_of_week == crate::config::FirstDayOfWeek::Monday
        {
            c.first_day_of_week = crate::config::FirstDayOfWeek::Saturday;
        }

        c.expanded_tags = config.expanded_tags;
        c.expanded_locations = config.expanded_locations;

        c.update_sync_timestamp_if_changed(&old_c);

        c.save_with_credentials(self.ctx.as_ref())
            .map(|_| ())
            .map_err(MobileError::from)
    }

    /// Sign out of the OIDC provider: discard the stored token bundle and
    /// revert to basic authentication (issue #118).
    pub fn oidc_logout(&self) -> Result<(), MobileError> {
        let c = load_mobile_config_with_credentials(self.ctx.as_ref());
        crate::client::oidc::clear_bundle(&c.oidc_keyring_key());
        let mut c2 = load_mobile_config_with_credentials(self.ctx.as_ref());
        c2.auth_mode = crate::config::AuthMode::Basic;
        c2.save_with_credentials(self.ctx.as_ref())
            .map(|_| ())
            .map_err(MobileError::from)
    }

    /// Whether an OIDC token bundle is stored in the OS keyring.
    pub fn is_oidc_signed_in(&self) -> bool {
        let c = load_mobile_config_with_credentials(self.ctx.as_ref());
        crate::client::oidc::load_bundle(&c.oidc_keyring_key()).is_some()
    }

    pub fn move_calendar(&self, href: String, direction: i8) -> Result<(), MobileError> {
        let mut config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        let cals = self.get_calendars();

        let mut current_order = config.collection_order.clone();
        for cal in &cals {
            if !current_order.contains(&cal.href) && !crate::storage::is_system_calendar(&cal.href)
            {
                current_order.push(cal.href.clone());
            }
        }

        if let Some(idx) = current_order.iter().position(|h| h == &href) {
            let new_idx =
                (idx as i32 + direction as i32).clamp(0, (current_order.len() - 1) as i32) as usize;
            if idx != new_idx {
                current_order.swap(idx, new_idx);
                config.collection_order = current_order;
                config.save(self.ctx.as_ref()).map_err(MobileError::from)?;
            }
        }
        Ok(())
    }

    pub fn get_calendars(&self) -> Vec<MobileCalendar> {
        let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        let disabled_set: HashSet<String> = config.disabled_calendars.iter().cloned().collect();
        let mut result = Vec::new();

        // Load all disk data BEFORE acquiring the store lock
        let locals = LocalCalendarRegistry::load(self.ctx.as_ref()).unwrap_or_default();
        let cals = crate::cache::Cache::load_calendars(self.ctx.as_ref()).unwrap_or_default();

        // Now acquire the store lock once
        let store = self.controller.store.blocking_lock();

        // Process locals - need lock to check if trash/recovery are empty
        if !locals.is_empty() {
            for loc in locals {
                if crate::storage::is_system_calendar(&loc.href) {
                    if let Some(map) = store.calendars.get(&loc.href) {
                        if map.is_empty() {
                            continue;
                        }
                    } else {
                        continue;
                    }
                }
                result.push(MobileCalendar {
                    name: loc.name,
                    href: loc.href.clone(),
                    color: loc.color,
                    is_visible: !config.hidden_calendars.contains(&loc.href),
                    is_local: true,
                    is_disabled: disabled_set.contains(&loc.href),
                });
            }
        }

        // Process remote calendars - no need to check store for these
        if !cals.is_empty() {
            for c in cals {
                if c.href.starts_with("local://") {
                    continue;
                }
                result.push(MobileCalendar {
                    name: c.name,
                    href: c.href.clone(),
                    color: c.color,
                    is_visible: !config.hidden_calendars.contains(&c.href),
                    is_local: false,
                    is_disabled: disabled_set.contains(&c.href),
                });
            }
        }

        // Collect sizes while still holding the lock
        let sort_by_size = config.sort_collections_by_size;
        let mut sizes = std::collections::HashMap::new();
        if sort_by_size {
            for cal in &result {
                let count = store.calendars.get(&cal.href).map(|m| m.len()).unwrap_or(0);
                sizes.insert(cal.href.clone(), count);
            }
        }
        drop(store);

        let order = config.collection_order.clone();
        result.sort_by(|a, b| {
            if sort_by_size {
                let count_a = sizes.get(&a.href).unwrap_or(&0);
                let count_b = sizes.get(&b.href).unwrap_or(&0);
                crate::model::compare_calendars_with_size(
                    &a.href, &a.name, *count_a, &b.href, &b.name, *count_b, &order,
                )
            } else {
                crate::model::compare_calendars(&a.href, &a.name, &b.href, &b.name, &order)
            }
        });

        result
    }

    pub fn get_ongoing_tasks(&self) -> Vec<MobileTask> {
        let store = self.controller.store.blocking_lock();
        let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        let mut results = Vec::new();
        for (href, map) in &store.calendars {
            if crate::storage::is_system_calendar(href) {
                continue;
            }
            for t in map.values() {
                if t.status == crate::model::TaskStatus::InProcess {
                    let mut cloned = t.clone();
                    populate_transient(&mut cloned, &store, &config.tag_aliases);
                    results.push(task_to_mobile(&cloned, &store));
                }
            }
        }
        results
    }

    pub fn isolate_calendar(&self, href: String) -> Result<(), MobileError> {
        let mut config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        config.hidden_calendars = self
            .get_calendars()
            .iter()
            .filter(|c| c.href != href)
            .map(|c| c.href.clone())
            .collect();
        config.save(self.ctx.as_ref()).map_err(MobileError::from)?;

        if let Ok(mut session) = self.session.try_lock() {
            session.active_calendar_href = Some(href);
        }

        Ok(())
    }

    pub fn remove_alias(&self, key: String) -> Result<(), MobileError> {
        let mut c = Config::load(self.ctx.as_ref()).unwrap_or_default();
        c.tag_aliases.remove(&key);
        c.save(self.ctx.as_ref()).map_err(MobileError::from)
    }

    pub fn set_default_calendar(&self, href: String) -> Result<(), MobileError> {
        let mut config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        config.default_calendar = Some(href.clone());
        config.hidden_calendars.retain(|h| h != &href);
        config.save(self.ctx.as_ref()).map_err(MobileError::from)
    }

    pub fn set_calendar_visibility(&self, href: String, visible: bool) -> Result<(), MobileError> {
        let mut config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        if visible {
            config.hidden_calendars.retain(|h| h != &href);
        } else if !config.hidden_calendars.contains(&href) {
            config.hidden_calendars.push(href);
        }
        config.save(self.ctx.as_ref()).map_err(MobileError::from)
    }

    pub fn toggle_all_calendars(&self, show_all: bool) -> Result<(), MobileError> {
        let mut config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        if show_all {
            config.hidden_calendars.clear();
            if config.default_calendar.as_deref() != Some(crate::storage::LOCAL_TRASH_HREF) {
                config
                    .hidden_calendars
                    .push(crate::storage::LOCAL_TRASH_HREF.to_string());
            }
        } else {
            let cals = self.get_calendars();
            for cal in cals {
                if config.default_calendar.as_ref() != Some(&cal.href)
                    && !config.hidden_calendars.contains(&cal.href)
                {
                    config.hidden_calendars.push(cal.href);
                }
            }
        }
        config.save(self.ctx.as_ref()).map_err(MobileError::from)
    }

    pub fn load_from_cache(&self) {
        // Load all disk data BEFORE acquiring the store lock
        let mut loaded_calendars = self.load_all_local_calendars();
        if let Ok(cals) = Cache::load_calendars(self.ctx.as_ref()) {
            for cal in cals {
                if cal.href.starts_with("local://") {
                    continue;
                }
                if let Ok((mut tasks, _)) = Cache::load(self.ctx.as_ref(), &cal.href) {
                    crate::journal::Journal::apply_to_tasks(
                        self.ctx.as_ref(),
                        &mut tasks,
                        &cal.href,
                    );
                    loaded_calendars.push((cal.href, tasks));
                }
            }
        }

        // Now acquire the store lock and insert all loaded data
        let calendars_snapshot = {
            let mut store = self.controller.store.blocking_lock();
            store.clear();
            store.insert_many(loaded_calendars);
            store.calendars.clone()
        };

        // Rebuild the alarm index WITHOUT holding the store lock: the rebuild
        // can be slow (recurrence projection per task) and would block every
        // other caller — including the main thread via get_calendars().
        let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        let index = AlarmIndex::rebuild_from_tasks(
            &calendars_snapshot,
            &config.disabled_calendars,
            config.auto_reminders,
            &config.default_reminder_time,
        );
        if let Err(e) = index.save(self.ctx.as_ref()) {
            #[cfg(target_os = "android")]
            log::warn!("Failed to save alarm index: {}", e);
            #[cfg(not(target_os = "android"))]
            let _ = e;
        } else {
            #[cfg(target_os = "android")]
            log::debug!("Alarm index rebuilt with {} alarms", index.len());
        }
        *self.alarm_index_cache.blocking_lock() = Some(index);
    }

    pub fn get_next_alarm_timestamp(&self) -> Option<i64> {
        let cached = self.alarm_index_cache.blocking_lock();
        if let Some(ref index) = *cached
            && !index.is_empty()
        {
            if let Some(timestamp) = index.get_next_alarm_timestamp() {
                return Some(timestamp as i64);
            }
            return None;
        }
        drop(cached);
        let index = AlarmIndex::load(self.ctx.as_ref());
        if !index.is_empty() {
            if let Some(timestamp) = index.get_next_alarm_timestamp() {
                *self.alarm_index_cache.blocking_lock() = Some(index);
                return Some(timestamp as i64);
            }
            return None;
        }
        let store = self.controller.store.blocking_lock();
        let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        let default_time = NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M")
            .unwrap_or_else(|_| NaiveTime::from_hms_opt(9, 0, 0).unwrap());
        let now = Utc::now();
        let mut global_earliest: Option<i64> = None;

        let check_ts = |ts: i64, current_earliest: &mut Option<i64>| {
            if ts > now.timestamp()
                && (current_earliest.is_none() || ts < current_earliest.unwrap())
            {
                *current_earliest = Some(ts);
            }
        };

        for tasks_map in store.calendars.values() {
            for task in tasks_map.values() {
                if task.status.is_done() || task.status == crate::model::TaskStatus::InProcess {
                    continue;
                }
                if crate::storage::is_system_calendar(&task.calendar_href) {
                    continue;
                }

                if let Some(ts) = task.next_trigger_timestamp(default_time) {
                    check_ts(ts, &mut global_earliest);
                }
                if config.auto_reminders
                    && !task
                        .alarms
                        .iter()
                        .any(|a| a.acknowledged.is_none() && !a.is_snooze())
                {
                    let mut check_implicit = |dt: DateTime<Utc>| {
                        if !task.has_alarm_at(dt, default_time) {
                            check_ts(dt.timestamp(), &mut global_earliest);
                        }
                    };
                    if let Some(due) = &task.due {
                        check_implicit(due.to_utc_with_default_time(default_time));
                    }
                    if let Some(start) = &task.dtstart {
                        check_implicit(start.to_utc_with_default_time(default_time));
                    }
                }
            }
        }
        global_earliest
    }

    pub fn get_firing_alarms(&self) -> Vec<MobileAlarmInfo> {
        let mut firing_entries = Vec::new();
        {
            let cached = self.alarm_index_cache.blocking_lock();
            if let Some(ref index) = *cached {
                firing_entries = index.get_firing_alarms();
            }
        }

        if !firing_entries.is_empty() {
            let store = self.controller.store.blocking_lock();
            return firing_entries_to_mobile(&store, firing_entries);
        }

        let index = AlarmIndex::load(self.ctx.as_ref());
        if !index.is_empty() {
            let firing_from_disk = index.get_firing_alarms();
            if !firing_from_disk.is_empty() {
                *self.alarm_index_cache.blocking_lock() = Some(index);
                let store = self.controller.store.blocking_lock();
                return firing_entries_to_mobile(&store, firing_from_disk);
            } else {
                return Vec::new();
            }
        }
        let store = self.controller.store.blocking_lock();
        let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        let default_time = NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M")
            .unwrap_or_else(|_| NaiveTime::from_hms_opt(9, 0, 0).unwrap());
        let now = Utc::now();
        let mut results = Vec::new();
        for tasks_map in store.calendars.values() {
            for task in tasks_map.values() {
                if task.status.is_done() || task.status == crate::model::TaskStatus::InProcess {
                    continue;
                }
                if crate::storage::is_system_calendar(&task.calendar_href) {
                    continue;
                }

                for alarm in &task.alarms {
                    if alarm.acknowledged.is_some() {
                        continue;
                    }
                    let trigger_dt = match alarm.trigger {
                        AlarmTrigger::Absolute(dt) => dt,
                        AlarmTrigger::Relative(mins) => {
                            let Some(anchor) = task.relative_alarm_anchor(default_time) else {
                                continue;
                            };
                            anchor + chrono::Duration::minutes(mins as i64)
                        }
                        // Location reminders are evaluated via evaluate_location_reminders.
                        AlarmTrigger::Location { .. } => continue,
                    };
                    if trigger_dt <= now
                        && (now - trigger_dt).num_seconds()
                            < crate::alarm_index::ALARM_FIRE_GRACE_SECS
                    {
                        results.push(MobileAlarmInfo {
                            task_uid: task.uid.clone(),
                            alarm_uid: alarm.uid.clone(),
                            title: task.summary.clone(),
                            body: alarm
                                .description
                                .clone()
                                .unwrap_or_else(|| rust_i18n::t!("reminder").to_string()),
                        });
                    }
                }
                if config.auto_reminders
                    && !task
                        .alarms
                        .iter()
                        .any(|a| a.acknowledged.is_none() && !a.is_snooze())
                {
                    let mut check_implicit = |dt: DateTime<Utc>, desc: &str, type_key: &str| {
                        if !task.has_alarm_at(dt, default_time)
                            && dt <= now
                            && (now - dt).num_seconds() < crate::alarm_index::ALARM_FIRE_GRACE_SECS
                        {
                            let synth_id =
                                format!("implicit_{}:|{}|{}", type_key, dt.to_rfc3339(), task.uid);
                            results.push(MobileAlarmInfo {
                                task_uid: task.uid.clone(),
                                alarm_uid: synth_id,
                                title: task.summary.clone(),
                                body: desc.to_string(),
                            });
                        }
                    };
                    if let Some(due) = &task.due {
                        let alarm_due_now = rust_i18n::t!("alarm_due_now");
                        check_implicit(
                            due.to_utc_with_default_time(default_time),
                            alarm_due_now.as_ref(),
                            "due",
                        );
                    }
                    if let Some(start) = &task.dtstart {
                        let alarm_task_starting = rust_i18n::t!("alarm_task_starting");
                        check_implicit(
                            start.to_utc_with_default_time(default_time),
                            alarm_task_starting.as_ref(),
                            "start",
                        );
                    }
                }
            }
        }
        results
    }

    /// Whether any task currently carries a location-based reminder. Cheap
    /// gate so the Android worker skips all location work (no permission
    /// check, no location lookup) when none exist.
    pub fn has_location_reminders(&self) -> bool {
        self.location_alarm_index().has_location_alarms()
    }

    /// All location-based reminders currently pending (for geofence
    /// registration), with a flag telling whether their locations resolve
    /// to coordinates (alias `geo:` values or inline `rem:geo:lat,lon`).
    pub fn get_location_reminders(&self) -> Vec<MobileLocationReminder> {
        self.location_alarm_index()
            .get_location_alarms()
            .iter()
            .map(|e| MobileLocationReminder {
                alarm_uid: e.alarm_uid.clone(),
                task_uid: e.task_uid.clone(),
                title: e.task_title.clone(),
                locations: e.locations.clone(),
                radius_m: e.radius_m,
                event: e.event.clone(),
                has_coords: e
                    .locations
                    .iter()
                    .any(|l| self.resolve_location_coords(l.clone()).is_some()),
            })
            .collect()
    }

    /// Location names -> coordinates, derived from the `geo:lat,lon` values of
    /// location aliases (`@@home := geo:50.19,4.53, ...`). Synced with the
    /// aliases themselves, so no separate settings entry is needed.
    pub fn get_location_coords(&self) -> HashMap<String, MobileLatLon> {
        let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        crate::model::parser::location_coords_from_aliases(&config.tag_aliases)
            .into_iter()
            .map(|(k, (lat, lon))| (k, MobileLatLon { lat, lon }))
            .collect()
    }

    /// Resolves one location reference to coordinates: an inline
    /// `geo:lat,lon` (from `rem:geo:...`) or a named location with
    /// alias-defined coordinates.
    pub fn resolve_location_coords(&self, name: String) -> Option<MobileLatLon> {
        if let Some((lat, lon)) = crate::model::parser::parse_geo_coords(&name) {
            return Some(MobileLatLon { lat, lon });
        }
        let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        crate::model::parser::location_coords_from_aliases(&config.tag_aliases)
            .get(&name)
            .map(|(lat, lon)| MobileLatLon {
                lat: *lat,
                lon: *lon,
            })
    }

    /// Sets (or clears, when `coords` is null) the coordinates of a named
    /// location. Stored as a `geo:lat,lon` value in the location's alias
    /// (`@@name`), so it syncs with the other settings; other alias values
    /// are preserved.
    pub fn set_location_coords(
        &self,
        name: String,
        coords: Option<MobileLatLon>,
    ) -> Result<(), MobileError> {
        let mut c = Config::load(self.ctx.as_ref()).unwrap_or_default();
        let parsed = coords.map(|c| (c.lat, c.lon));
        crate::model::parser::set_location_coords(&mut c.tag_aliases, &name, parsed)
            .map_err(MobileError::from)?;
        c.save(self.ctx.as_ref()).map_err(MobileError::from)
    }

    /// Splits an alias value list on commas, protecting the comma inside
    /// `geo:lat,lon` (and quotes). Used by the Android alias editor.
    pub fn parse_alias_values(&self, input: String) -> Vec<String> {
        crate::model::parser::parse_alias_values(&input)
    }

    /// Evaluates all pending location reminders against the device position
    /// (haversine, enter/leave transitions, 24h re-fire suppression) and
    /// returns the ones that should notify now. Persists the inside/outside
    /// state so reminders do not re-fire while the user stays in the area.
    pub fn evaluate_location_reminders(&self, lat: f64, lon: f64) -> Vec<MobileAlarmInfo> {
        let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        if !config.location_reminders_enabled {
            return Vec::new();
        }
        let index = self.location_alarm_index();
        if !index.has_location_alarms() {
            return Vec::new();
        }
        let coords: HashMap<String, (f64, f64)> =
            crate::model::parser::location_coords_from_aliases(&config.tag_aliases);
        let mut state = crate::alarm_index::load_location_state(self.ctx.as_ref());
        let eval = crate::alarm_index::LocationEval {
            coords: &coords,
            default_radius_m: config.default_location_radius_m,
            now: Utc::now(),
        };
        let fired = crate::alarm_index::evaluate_location_alarms(
            index.get_location_alarms(),
            &eval,
            lat,
            lon,
            &mut state,
        );
        crate::alarm_index::save_location_state(self.ctx.as_ref(), &state);
        self.fired_location_to_mobile(fired)
    }

    /// Evaluation driven by an Android proximity alert (system geofence): the
    /// system reports entering/leaving `location` at `radius_m`. Only entries
    /// whose resolved radius matches the alert radius fire. Same state file as
    /// the polling path.
    pub fn evaluate_location_alert(
        &self,
        location: String,
        radius_m: u32,
        entering: bool,
    ) -> Vec<MobileAlarmInfo> {
        let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        if !config.location_reminders_enabled {
            return Vec::new();
        }
        let index = self.location_alarm_index();
        if !index.has_location_alarms() {
            return Vec::new();
        }
        let coords: HashMap<String, (f64, f64)> =
            crate::model::parser::location_coords_from_aliases(&config.tag_aliases);
        let mut state = crate::alarm_index::load_location_state(self.ctx.as_ref());
        let eval = crate::alarm_index::LocationEval {
            coords: &coords,
            default_radius_m: config.default_location_radius_m,
            now: Utc::now(),
        };
        let fired = crate::alarm_index::evaluate_location_alert(
            index.get_location_alarms(),
            &eval,
            &location,
            radius_m,
            entering,
            &mut state,
        );
        crate::alarm_index::save_location_state(self.ctx.as_ref(), &state);
        self.fired_location_to_mobile(fired)
    }
}

// Block 2: Asynchronous functions
#[uniffi::export(async_runtime = "tokio")]
impl CfaitMobile {
    pub async fn add_alias(&self, key: String, tags: Vec<String>) -> Result<(), MobileError> {
        let mut c = Config::load(self.ctx.as_ref()).unwrap_or_default();
        let tags_str = tags.join(",");
        let proper_tags = crate::model::parser::parse_alias_values(&tags_str);
        crate::model::validate_alias_integrity(&key, &proper_tags, &c.tag_aliases)
            .map_err(MobileError::from)?;
        c.tag_aliases.insert(key.clone(), proper_tags.clone());
        c.save(self.ctx.as_ref()).map_err(MobileError::from)?;
        let mut store = self.controller.store.lock().await;
        let modified = store.apply_alias_retroactively(&key, &proper_tags);
        drop(store);
        if !modified.is_empty() {
            for t in modified {
                self.controller
                    .update_task(t)
                    .await
                    .map_err(MobileError::from)?;
            }
        }
        Ok(())
    }

    pub async fn add_dependency(
        &self,
        task_uid: String,
        blocker_uid: String,
    ) -> Result<(), MobileError> {
        if task_uid == blocker_uid {
            return Err(MobileError::from(
                rust_i18n::t!("error_cannot_depend_on_self").to_string(),
            ));
        }
        self.apply_store_mutation(&task_uid, |store, id| store.add_dependency(id, blocker_uid))
            .await
    }

    pub async fn remove_dependency(
        &self,
        task_uid: String,
        blocker_uid: String,
    ) -> Result<(), MobileError> {
        self.apply_store_mutation(&task_uid, |store, id| {
            store.remove_dependency(id, &blocker_uid)
        })
        .await
    }

    pub async fn set_parent(
        &self,
        child_uid: String,
        parent_uid: Option<String>,
    ) -> Result<(), MobileError> {
        let mut err_msg = None;
        let res = self
            .apply_store_mutation(&child_uid, |store, id| {
                match store.set_parent(id, parent_uid) {
                    Ok(t) => Some(t),
                    Err(e) => {
                        err_msg = Some(e);
                        None
                    }
                }
            })
            .await;

        if let Some(e) = err_msg {
            return Err(MobileError::from(e));
        }
        res
    }

    pub async fn add_related_to(
        &self,
        task_uid: String,
        related_uid: String,
    ) -> Result<(), MobileError> {
        if task_uid == related_uid {
            return Err(MobileError::from(
                rust_i18n::t!("error_cannot_relate_to_self").to_string(),
            ));
        }
        self.apply_store_mutation(&task_uid, |store, id| store.add_related_to(id, related_uid))
            .await
    }

    pub async fn remove_related_to(
        &self,
        task_uid: String,
        related_uid: String,
    ) -> Result<(), MobileError> {
        self.apply_store_mutation(&task_uid, |store, id| {
            store.remove_related_to(id, &related_uid)
        })
        .await
    }

    pub async fn get_tasks_related_to(&self, uid: String) -> Vec<MobileRelatedTask> {
        self.controller
            .store
            .lock()
            .await
            .get_tasks_related_to(&uid)
            .into_iter()
            .map(|(uid, summary)| MobileRelatedTask { uid, summary })
            .collect()
    }

    pub async fn sync_journal(&self) -> Result<bool, MobileError> {
        let (_warns, synced, _config_changed) = self
            .controller
            .sync_and_update_store()
            .await
            .map_err(MobileError::from)?;
        Ok(synced
            .iter()
            .any(|t| t.summary.ends_with("(Conflict Copy)")))
    }

    pub async fn sync(&self) -> Result<String, MobileError> {
        let config = Config::load_with_credentials(self.ctx.as_ref()).map_err(MobileError::from)?;

        let client_opt = self.controller.client.lock().await.clone();
        if let Some(client) = client_opt {
            // FAST PATH: Already connected
            // 1. Push local changes to the server
            let _ = self.controller.sync_and_update_store().await;

            // 2. Fetch remote tasks
            let cals = crate::cache::Cache::load_calendars(self.ctx.as_ref()).unwrap_or_default();
            match client.get_all_tasks(&cals).await {
                Ok(results) => {
                    let mut store_data = Vec::with_capacity(results.len());
                    for (href, mut tasks) in results {
                        crate::journal::Journal::apply_to_tasks(
                            self.ctx.as_ref(),
                            &mut tasks,
                            &href,
                        );
                        store_data.push((href, tasks));
                    }
                    let mut store = self.controller.store.lock().await;
                    store.insert_many(store_data);
                    drop(store);
                    self.rebuild_alarm_index().await;
                    return Ok(rust_i18n::t!("status_connected").to_string());
                }
                Err(e) => {
                    #[cfg(target_os = "android")]
                    log::warn!("Fast path sync failed: {}", e);
                    // Fall through to full reconnect
                    let _ = &e;
                }
            }
        }

        self.apply_connection(config).await
    }

    pub async fn connect(
        &self,
        url: String,
        user: String,
        pass: String,
        insecure: bool,
    ) -> Result<String, MobileError> {
        let mut config = load_mobile_config_with_credentials(self.ctx.as_ref());
        config.url = url;
        apply_mobile_credentials_update(&mut config, &user, &pass);
        config.allow_insecure_certs = insecure;
        self.apply_connection(config).await
    }

    pub async fn get_task_by_uid(&self, uid: String) -> Option<MobileTask> {
        let store = self.controller.store.lock().await;
        let config = Config::load(self.ctx.as_ref()).unwrap_or_default();

        if let Some(task) = store.get_task_ref(&uid) {
            let mut cloned = task.clone();
            populate_transient(&mut cloned, &store, &config.tag_aliases);
            let mut mobile = task_to_mobile(&cloned, &store);
            // The description editor loads — and saves back — this field,
            // so hand it the serialized subtree (child shadows render
            // inline): a save then re-binds exactly what the user saw.
            let cals = load_all_calendar_entries(self.ctx.as_ref());
            mobile.description = crate::model::calendar::tag_edit_buffer(
                crate::model::extractor::serialize_merged_description(&store, &uid, &cals),
            );
            // Calendar guard: the smart-string field is single-line, so it
            // can't carry a marker; record the rendering system by uid
            // instead (checked in update_task_smart).
            crate::model::calendar::record_inline_edit(&uid);
            Some(mobile)
        } else {
            None
        }
    }

    pub fn parse_snooze_target(&self, val: String) -> Option<u32> {
        let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
        crate::model::parser::parse_snooze_target(&val, config.parsed_default_reminder_time())
    }

    pub async fn get_view_tasks(&self, options: MobileFilterOptions) -> MobileViewData {
        // Acquire session lock first to match the order in dispatch()
        let mut session = self.session.lock().await;

        session.search_term = options.search_query.clone();
        session.selected_categories = options.filter_tags.clone();
        session.selected_locations = options.filter_locations.clone();
        session.expanded_done_groups = options.expanded_groups.clone();
        session.match_all_categories = options.match_all_categories;
        session.expanded_tags = options.expanded_tags.clone();
        session.expanded_locations = options.expanded_locations.clone();

        let mut search_collapsed_set: HashSet<String> =
            session.search_collapsed_tasks.iter().cloned().collect();
        let focused_task_uid = session.focused_task_uid.clone();
        let selected_journal_date_session = session.selected_journal_date.clone();
        let respect_tree_collapse = options.respect_tree_collapse;
        drop(session);

        // Calendar colors for the journal month view. Read the registry and
        // calendar cache directly instead of going through get_calendars(),
        // which would block on the store lock again from this async context.
        let all_calendars = load_all_calendar_entries(self.ctx.as_ref());
        let cal_colors: HashMap<String, String> = all_calendars
            .iter()
            .filter_map(|c| c.color.clone().map(|col| (c.href.clone(), col)))
            .collect();

        // Then acquire store lock
        let store = self.controller.store.lock().await;
        let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        let default_reminder_time = config.parsed_default_reminder_time();
        let mut hidden: HashSet<String> = config.hidden_calendars.into_iter().collect();
        hidden.extend(config.disabled_calendars);

        // When the caller asks us to respect the user's fold/unfold state, treat
        // every task that is currently collapsed as "manually collapsed during
        // search" so the filter does not force-expand it.
        if respect_tree_collapse {
            for tasks_map in store.calendars.values() {
                for t in tasks_map.values() {
                    if t.collapsed {
                        search_collapsed_set.insert(t.uid.clone());
                    }
                }
            }
        }

        let expanded_set: HashSet<String> = options.expanded_groups.into_iter().collect();
        let expanded_tags_set: HashSet<String> = options.expanded_tags.into_iter().collect();
        let expanded_locations_set: HashSet<String> =
            options.expanded_locations.into_iter().collect();

        let cutoff_date = config
            .sort_cutoff_days
            .map(|d| Utc::now() + chrono::Duration::days(d as i64));
        let filtered = store.filter(FilterOptions {
            active_cal_href: None,
            hidden_calendars: &hidden,
            calendars: &all_calendars,
            selected_categories: &options.filter_tags.into_iter().collect(),
            selected_locations: &options.filter_locations.into_iter().collect(),
            match_all_categories: options.match_all_categories,
            search_term: &options.search_query,
            hide_completed_global: config.hide_completed,
            hide_fully_completed_tags: config.hide_fully_completed_tags,
            hide_aliases_in_sidebar: config.hide_aliases_in_sidebar,
            cutoff_date,
            min_duration: None,
            max_duration: None,
            include_unset_duration: true,
            urgent_days: config.urgent_days_horizon,
            urgent_prio: config.urgent_priority_threshold,
            default_priority: config.default_priority,
            start_grace_period_days: config.start_grace_period_days,
            sort_standard_by_priority: config.sort_standard_by_priority,
            sort_preset: config.sort_preset,
            paused_sort_behavior: config.paused_sort_behavior,
            sort_tiebreak_recent: config.sort_tiebreak_recent,
            default_reminder_time,
            expanded_done_groups: &expanded_set,
            expanded_tags: &expanded_tags_set,
            expanded_locations: &expanded_locations_set,
            max_done_roots: config.max_done_roots,
            max_done_subtasks: config.max_done_subtasks,
            tag_aliases: &config.tag_aliases,
            search_collapsed_tasks: &search_collapsed_set,
            focused_task_uid: focused_task_uid.as_deref(),
        });

        // One bottom-up pass over the whole store instead of one O(subtree)
        // walk per visible task.
        let subtree_time = store.compute_subtree_time_seconds();

        let mut last_calendar_href = String::new();
        let tasks = filtered
            .items
            .into_iter()
            .filter_map(|item| {
                if let crate::store::TaskListItem::Task(t) = item {
                    let mt = task_to_summary(&t, &subtree_time);
                    last_calendar_href = mt.calendar_href.clone();
                    Some(mt)
                } else if let crate::store::TaskListItem::ExpandGroup(p_uid, depth) = item {
                    let mut vt = MobileTaskSummary::empty_virtual("expand", &p_uid, depth as u32);
                    vt.calendar_href = if p_uid.is_empty() {
                        last_calendar_href.clone()
                    } else if let Some(p) = store.get_task_ref(&p_uid) {
                        p.calendar_href.clone()
                    } else {
                        last_calendar_href.clone()
                    };
                    Some(vt)
                } else if let crate::store::TaskListItem::CollapseGroup(p_uid, depth) = item {
                    let mut vt = MobileTaskSummary::empty_virtual("collapse", &p_uid, depth as u32);
                    vt.calendar_href = if p_uid.is_empty() {
                        last_calendar_href.clone()
                    } else if let Some(p) = store.get_task_ref(&p_uid) {
                        p.calendar_href.clone()
                    } else {
                        last_calendar_href.clone()
                    };
                    Some(vt)
                } else {
                    None
                }
            })
            .skip(options.offset as usize)
            .take(options.limit as usize)
            .collect();

        let tags = filtered
            .categories
            .into_iter()
            .map(|item| MobileTag {
                name: item.full_key.clone(),
                display_name: item.display_name,
                count: item.count,
                depth: item.depth,
                has_children: item.has_children,
                is_expanded: item.is_expanded,
                is_uncategorized: item.full_key == UNCATEGORIZED_ID,
            })
            .collect();

        let locations = filtered
            .locations
            .into_iter()
            .map(|item| MobileLocation {
                name: item.full_key.clone(),
                display_name: item.display_name,
                count: item.count,
                depth: item.depth,
                has_children: item.has_children,
                is_expanded: item.is_expanded,
            })
            .collect();

        let mut evaluated_goals = Vec::new();
        for (key, goal) in &config.goals {
            let (progress, history) = store.calculate_goal_progress_and_history(key, goal, 7);
            let (progress_str, target_str) = if goal.goal_type == crate::config::GoalType::Duration
            {
                crate::model::parser::format_goal_duration(progress, goal.target)
            } else {
                (progress.to_string(), goal.target.to_string())
            };
            let pct = if goal.target > 0 {
                (progress as f32 / goal.target as f32).min(1.0)
            } else {
                0.0
            };

            evaluated_goals.push(MobileGoalProgress {
                key: key.clone(),
                progress_str,
                target_str: target_str.clone(),
                period_str: goal.format_target_display(&target_str),
                pct,
                history,
            });
        }

        if config.show_task_goals_in_sidebar {
            let mut task_goals = Vec::new();
            for (href, map) in store.calendars.iter() {
                if hidden.contains(href) || crate::storage::is_system_calendar(href) {
                    continue;
                }
                for t in map.values() {
                    if !t.goal_in_goals_tab() {
                        continue;
                    }
                    if let Some(goal) = &t.goal {
                        let (progress, history) = store.calculate_goal_progress_and_history(
                            &format!("task:{}", t.uid),
                            goal,
                            7,
                        );
                        let (progress_str, target_str) =
                            if goal.goal_type == crate::config::GoalType::Duration {
                                crate::model::parser::format_goal_duration(progress, goal.target)
                            } else {
                                (progress.to_string(), goal.target.to_string())
                            };
                        let pct = if goal.target > 0 {
                            (progress as f32 / goal.target as f32).min(1.0)
                        } else {
                            0.0
                        };
                        task_goals.push(MobileGoalProgress {
                            key: format!("task:{}", t.uid), // special prefix for UI to know it's a task jump
                            progress_str,
                            target_str: target_str.clone(),
                            period_str: format!(
                                "{} - {}",
                                t.summary,
                                goal.format_target_display(&target_str)
                            ),
                            pct,
                            history,
                        });
                    }
                }
            }
            // Sort task goals alphabetically by the period_str (which now contains the summary)
            task_goals.sort_by(|a, b| a.period_str.cmp(&b.period_str));
            evaluated_goals.extend(task_goals);
        }

        let selected_journal_date = if selected_journal_date_session.is_empty() {
            chrono::Local::now().date_naive()
        } else {
            chrono::NaiveDate::parse_from_str(&selected_journal_date_session, "%Y-%m-%d")
                .unwrap_or_else(|_| chrono::Local::now().date_naive())
        };

        let visible_cals_set: std::collections::HashSet<String> = store
            .calendars
            .keys()
            .filter(|href| !hidden.contains(*href))
            .cloned()
            .collect();

        let day_ctx = store.get_day_context(selected_journal_date, &visible_cals_set);

        use chrono::Datelike;
        let mut journal_days_in_month: HashMap<u32, Vec<String>> = HashMap::new();
        let target_month = selected_journal_date.month();
        let target_year = selected_journal_date.year();

        for (href, map) in store.calendars.iter() {
            if !visible_cals_set.contains(href) {
                continue;
            }
            let col_color = cal_colors
                .get(href)
                .cloned()
                .unwrap_or_else(|| "#4CAF50".to_string());

            for t in map.values() {
                if t.is_journal
                    && let Some(dt) = &t.dtstart
                {
                    let d = dt.to_date_naive();
                    if d.year() == target_year && d.month() == target_month {
                        journal_days_in_month
                            .entry(d.day())
                            .or_default()
                            .push(col_color.clone());
                    }
                }
            }
        }
        let mut journal_days_vec: Vec<MobileJournalDay> = journal_days_in_month
            .into_iter()
            .map(|(day, mut colors)| {
                colors.sort();
                colors.dedup();
                MobileJournalDay { day, colors }
            })
            .collect();
        journal_days_vec.sort_by_key(|d| d.day);

        let map_related = |tasks: Vec<crate::model::Task>| -> Vec<MobileRelatedTask> {
            tasks
                .into_iter()
                .map(|t| MobileRelatedTask {
                    uid: t.uid,
                    summary: t.summary,
                })
                .collect()
        };

        let journal_context = MobileDayContext {
            date: selected_journal_date.format("%Y-%m-%d").to_string(),
            total_tracked_mins: day_ctx.total_tracked_mins,
            due_tasks: map_related(day_ctx.due_tasks),
            started_tasks: map_related(day_ctx.started_tasks),
            ongoing_tasks: map_related(day_ctx.ongoing_tasks),
            session_tasks: map_related(day_ctx.session_tasks.into_iter().map(|(t, _)| t).collect()),
            completed_tasks: map_related(day_ctx.completed_tasks),
            journal_days_in_month: journal_days_vec,
        };

        let journal_pages: Vec<MobileJournalPage> = filtered
            .journal_pages
            .clone()
            .into_iter()
            .map(|p| {
                let parent_uid = store
                    .get_task_ref(&p.key)
                    .and_then(|t| t.parent_uid.clone());
                MobileJournalPage {
                    uid: p.key,
                    title: p.title,
                    depth: p.depth as u32,
                    has_children: p.has_children,
                    is_expanded: p.is_expanded,
                    is_task: p.is_task,
                    is_context: p.is_context,
                    calendar_href: p.calendar_href,
                    parent_uid,
                }
            })
            .collect();

        // Find the selected journal UID for the current date
        // by looking for a journal entry with a matching dtstart date
        let selected_journal_uid: Option<String> =
            filtered.journal_pages.into_iter().find_map(|p| {
                // Try to get the actual task from the store
                if let Some(task) = store.get_task_ref(&p.key)
                    && let Some(dt) = &task.dtstart
                {
                    let date = dt.to_date_naive();
                    if date == selected_journal_date {
                        return Some(p.key);
                    }
                }
                None
            });

        MobileViewData {
            tasks,
            tags,
            locations,
            goals: evaluated_goals,
            focused_task_uid,
            journal_context,
            journal_pages,
            selected_journal_date: selected_journal_date.format("%Y-%m-%d").to_string(),
            selected_journal_uid,
        }
    }

    pub async fn dispatch(&self, intent: crate::model::AppIntent) -> Result<String, MobileError> {
        let mut session = self.session.lock().await;
        let mut store = self.controller.store.lock().await;
        let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();

        session.apply_session_intent(&intent);

        // Only touch the config file when the expanded sidebar state actually
        // changed — most intents (toggles, timers, navigation) do not.
        if config.expanded_tags != session.expanded_tags
            || config.expanded_locations != session.expanded_locations
        {
            let mut config_to_save = config.clone();
            config_to_save.expanded_tags = session.expanded_tags.clone();
            config_to_save.expanded_locations = session.expanded_locations.clone();
            let _ = config_to_save.save(self.ctx.as_ref());
        }

        let (forward, reverse, desc, primary_uid) = store.apply_task_intent(&intent, &config);

        drop(store);
        drop(session);

        if !forward.is_empty() {
            let mut history = self.controller.undo_history.lock().await;
            history.push(crate::journal::UndoRecord {
                description: desc.clone(),
                primary_uid,
                forward: forward.clone(),
                reverse,
            });
            drop(history);

            // Await disk persistence synchronously so the app doesn't suspend
            // before the user's modifications are safely queued to disk.
            let _ = self.controller.persist_changes(forward).await;
        }

        let store_arc = self.controller.store.clone();
        let alarm_cache = self.alarm_index_cache.clone();
        let ctx_clone = self.ctx.clone();
        tokio::spawn(async move {
            // Snapshot under the lock, then rebuild without holding it: the
            // rebuild can be slow and must not block other store callers.
            let calendars_snapshot = {
                let s = store_arc.lock().await;
                s.calendars.clone()
            };
            let index = crate::alarm_index::AlarmIndex::rebuild_from_tasks(
                &calendars_snapshot,
                &config.disabled_calendars,
                config.auto_reminders,
                &config.default_reminder_time,
            );
            let _ = index.save(ctx_clone.as_ref());
            *alarm_cache.lock().await = Some(index);
        });

        Ok(desc)
    }

    pub async fn set_journal_date(&self, date: String) -> Result<(), MobileError> {
        self.dispatch(crate::model::AppIntent::SelectJournalDate { date })
            .await?;
        Ok(())
    }

    pub async fn get_or_create_daily_note(
        &self,
        date_str: String,
        calendar_href: String,
    ) -> Result<String, MobileError> {
        let nd = chrono::NaiveDate::parse_from_str(&date_str, "%Y-%m-%d")
            .map_err(|e| MobileError::from(e.to_string()))?;
        let target_href = journal_write_target(self.ctx.as_ref(), &calendar_href);
        let store = self.controller.store.lock().await;
        if let Some(entry) = store.get_journal_entry(&target_href, nd) {
            return Ok(entry.uid.clone());
        }
        drop(store);

        let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
        let mut new_note = crate::model::Task::new("", &config.tag_aliases, None);
        new_note.is_journal = true;
        new_note.calendar_href = target_href;
        new_note.dtstart = Some(crate::model::DateType::AllDay(nd));
        // Storage stays Gregorian: callers pass a Gregorian %Y-%m-%d string;
        // store the normalized form so the synced summary never carries
        // display state (the displayed title is derived from the date).
        new_note.summary = nd.format("%Y-%m-%d").to_string();
        let uid = new_note.uid.clone();

        self.controller
            .persist_changes(vec![crate::journal::Action::Create(new_note.clone())])
            .await
            .map_err(MobileError::from)?;
        self.controller.store.lock().await.add_task(new_note);

        Ok(uid)
    }

    pub async fn create_wiki_page(
        &self,
        title: String,
        calendar_href: String,
        parent_uid: Option<String>,
    ) -> Result<String, MobileError> {
        let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
        let mut new_page = crate::model::Task::new("", &config.tag_aliases, None);
        new_page.is_journal = true;
        new_page.calendar_href = journal_write_target(self.ctx.as_ref(), &calendar_href);
        new_page.parent_uid = parent_uid;
        new_page.summary = if title.is_empty() {
            rust_i18n::t!("untitled_page", default = "Untitled page").to_string()
        } else {
            title
        };
        let uid = new_page.uid.clone();

        self.controller
            .persist_changes(vec![crate::journal::Action::Create(new_page.clone())])
            .await
            .map_err(MobileError::from)?;
        self.controller.store.lock().await.add_task(new_page);

        Ok(uid)
    }

    /// Resolve a `[[wiki link]]` to an existing task, or create the missing
    /// page(s) along the path. Returns the final target UID.
    /// Mirrors the desktop `OpenWikiLink` handler.
    pub async fn open_wiki_link(
        &self,
        title: String,
        context_uid: Option<String>,
        calendar_href: Option<String>,
    ) -> Result<String, MobileError> {
        let clean_title = title.trim_start_matches("[[").trim_end_matches("]]").trim();
        let calendar_href = calendar_href.map(|h| journal_write_target(self.ctx.as_ref(), &h));

        // Try a direct resolution first (single-segment shortcut + full path match).
        {
            let store = self.controller.store.lock().await;
            match store.resolve_dependency_ref(clean_title, context_uid.as_deref()) {
                Ok(uid) => return Ok(uid),
                Err(ref e) if matches!(e, crate::store::DependencyRefError::Ambiguous { .. }) => {
                    return Err(MobileError::from(e.to_string()));
                }
                Err(_) => {}
            }
        }

        let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
        let def_time =
            chrono::NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M").ok();

        let (final_uid, actions) = {
            let mut store = self.controller.store.lock().await;
            let context_is_journal = context_uid
                .as_deref()
                .and_then(|uid| store.get_task_ref(uid))
                .map(|t| t.is_journal)
                .unwrap_or(false);
            store.walk_or_create_wiki_path(
                clean_title,
                context_uid.as_deref(),
                context_is_journal,
                &config.tag_aliases,
                def_time,
                calendar_href,
            )
        };

        if !actions.is_empty() {
            self.controller.persist_changes(actions).await?;
        }

        if final_uid.is_empty() {
            Err(MobileError::from(
                rust_i18n::t!("error_task_not_found_for_dep", reference = clean_title).to_string(),
            ))
        } else {
            Ok(final_uid)
        }
    }

    pub async fn get_random_task_uid(
        &self,
        filter_tags: Vec<String>,
        filter_locations: Vec<String>,
        search_query: String,
    ) -> Option<String> {
        let store = self.controller.store.lock().await;
        let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        let default_reminder_time = config.parsed_default_reminder_time();
        let mut hidden: HashSet<String> = config.hidden_calendars.into_iter().collect();
        hidden.extend(config.disabled_calendars);
        let cutoff_date = config
            .sort_cutoff_days
            .map(|d| Utc::now() + chrono::Duration::days(d as i64));
        let all_calendars = load_all_calendar_entries(self.ctx.as_ref());
        let filter_res = store.filter(FilterOptions {
            active_cal_href: None,
            hidden_calendars: &hidden,
            calendars: &all_calendars,
            selected_categories: &filter_tags.into_iter().collect(),
            selected_locations: &filter_locations.into_iter().collect(),
            match_all_categories: false,
            search_term: &search_query,
            hide_completed_global: config.hide_completed,
            hide_fully_completed_tags: config.hide_fully_completed_tags,
            hide_aliases_in_sidebar: config.hide_aliases_in_sidebar,
            cutoff_date,
            min_duration: None,
            max_duration: None,
            include_unset_duration: true,
            urgent_days: config.urgent_days_horizon,
            urgent_prio: config.urgent_priority_threshold,
            default_priority: config.default_priority,
            start_grace_period_days: config.start_grace_period_days,
            sort_standard_by_priority: config.sort_standard_by_priority,
            sort_preset: config.sort_preset,
            paused_sort_behavior: config.paused_sort_behavior,
            sort_tiebreak_recent: config.sort_tiebreak_recent,
            default_reminder_time,
            expanded_done_groups: &HashSet::new(),
            expanded_tags: &HashSet::new(),
            expanded_locations: &HashSet::new(),
            max_done_roots: config.max_done_roots,
            max_done_subtasks: config.max_done_subtasks,
            tag_aliases: &config.tag_aliases,
            search_collapsed_tasks: &HashSet::new(),
            focused_task_uid: None,
        });
        let filtered: Vec<crate::model::Task> = filter_res
            .items
            .iter()
            .filter_map(|item| {
                if let crate::store::TaskListItem::Task(t) = item {
                    Some((**t).clone())
                } else {
                    None
                }
            })
            .collect();
        let idx = crate::store::select_weighted_random_index(&filtered, config.default_priority)?;
        filtered.get(idx).map(|t| t.uid.clone())
    }

    pub async fn add_task_smart(&self, input: String) -> Result<String, MobileError> {
        #[cfg(target_os = "android")]
        log::debug!("add_task_smart: '{}'", input);
        let mut config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        let (clean_input, early_return) = self.apply_inline_metadata(&input, &mut config).await?;
        if let Some(ret) = early_return {
            return Ok(ret);
        }
        let def_time = NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M").ok();
        let mut task = Task::new(&clean_input, &config.tag_aliases, def_time);

        let store = self.controller.store.lock().await;
        let _warnings = store.resolve_dependencies(&mut task);
        drop(store);

        if task.summary.trim().is_empty() {
            if !clean_input.trim().is_empty() {
                // The parser swallowed the entire string as metadata.
                // To prevent data loss, force the summary to be the original input.
                task.summary = clean_input.clone();
            } else {
                return Ok("".to_string());
            }
        }
        #[cfg(target_os = "android")]
        log::debug!(
            "Created task: uid={}, summary='{}', alarms={}",
            task.uid,
            task.summary,
            !task.alarms.is_empty()
        );

        self.resolve_task_calendar(&mut task, &config).await;

        let uid = self
            .controller
            .create_task(task)
            .await
            .map_err(MobileError::from)?;

        #[cfg(target_os = "android")]
        log::debug!("Rebuilding alarm index after adding {}", uid);
        self.rebuild_alarm_index().await;
        #[cfg(target_os = "android")]
        log::debug!("Alarm index rebuilt. Returning uid: {}", uid);
        Ok(uid)
    }

    pub async fn add_task_with_description(
        &self,
        input: String,
        description: String,
    ) -> Result<String, MobileError> {
        #[cfg(target_os = "android")]
        log::debug!("add_task_with_description: '{}'", input);

        let mut config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        let (clean_input, early_return) = self.apply_inline_metadata(&input, &mut config).await?;
        if let Some(ret) = early_return {
            return Ok(ret);
        }

        let def_time =
            chrono::NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M").ok();

        let mut task = Task::new(&clean_input, &config.tag_aliases, def_time);
        let (cleaned_desc, extracted_subtasks) = crate::model::extractor::extract_markdown_tasks(
            &description,
            task.is_flat_doc(),
            &mut task.inline_media,
        );

        let store = self.controller.store.lock().await;
        let _warnings2 = store.resolve_dependencies(&mut task);
        drop(store);

        if task.summary.trim().is_empty() && cleaned_desc.is_empty() {
            if !clean_input.trim().is_empty() {
                // The parser swallowed the entire string as metadata.
                // To prevent data loss, force the summary to be the original input.
                task.summary = clean_input.clone();
            } else {
                return Ok("".to_string());
            }
        }
        if !cleaned_desc.is_empty() {
            if task.description.is_empty() {
                task.description = cleaned_desc;
            } else {
                task.description.push_str(&format!("\n\n{}", cleaned_desc));
            }
        }

        // Pasted lines may carry the uid tags of unrelated existing tasks:
        // re-mint them so the new tree is a copy, never a hijack.
        let store_guard = self.controller.store.lock().await;
        let extracted_subtasks = crate::model::extractor::remint_existing_uids(
            &store_guard,
            &mut task.description,
            extracted_subtasks,
        );
        drop(store_guard);

        // A plain task stores prose only: the extracted lines live on as
        // child tasks, not as shadow text in the description. Flat documents
        // (journal pages, is:flat/is:doc tasks) keep their shadows.
        task.description =
            crate::model::extractor::stored_description(&task.description, task.is_flat_doc());

        self.resolve_task_calendar(&mut task, &config).await;
        let parent_href = task.calendar_href.clone();

        let parent_props = (
            task.categories.clone(),
            task.locations.clone(),
            task.priority,
        );

        let parent_uid = self
            .controller
            .create_task(task)
            .await
            .map_err(MobileError::from)?;

        let mut resolved_props = std::collections::HashMap::new();
        resolved_props.insert(parent_uid.clone(), parent_props);

        let sub_calendars = mobile_calendars_to_model(&self.get_calendars());

        for ext in extracted_subtasks {
            let mut sub = Task::new(&ext.raw_text, &config.tag_aliases, def_time);
            sub.uid = ext.uid.clone();

            let p_uid_str = ext.parent_uid.clone().unwrap_or_else(|| parent_uid.clone());
            if let Some((p_cats, p_loc, p_prio)) = resolved_props.get(&p_uid_str) {
                sub.inherit_properties(p_cats, p_loc, *p_prio);
            }
            resolved_props.insert(
                sub.uid.clone(),
                (sub.categories.clone(), sub.locations.clone(), sub.priority),
            );

            let store = self.controller.store.lock().await;
            let _warnings2 = store.resolve_dependencies(&mut sub);
            drop(store);

            // A plain subtask stores prose only; a flat document (journal
            // sub-page, is:flat/is:doc task) keeps its shadow lines.
            let ext_desc =
                crate::model::extractor::stored_description(&ext.description, sub.is_flat_doc());
            if !ext_desc.is_empty() {
                if sub.description.is_empty() {
                    sub.description = ext_desc;
                } else {
                    sub.description.push_str(&format!("\n\n{ext_desc}"));
                }
            }
            sub.inline_media = ext.inline_media.clone();

            sub.apply_extracted_status(ext.status);

            sub.parent_uid = Some(ext.parent_uid.unwrap_or(parent_uid.clone()));
            sub.dependencies.extend(ext.dependencies);
            sub.dependencies.sort();
            sub.dependencies.dedup();
            if let Some(pc) = ext.percent_complete {
                sub.percent_complete = Some(pc);
            }
            // Journal components are never serialized with a checkbox, so
            // `ext.is_note` is noise for them; `Task::new` already derived the
            // note state from the explicit `is:note` token.
            if !sub.is_journal {
                sub.is_note = ext.is_note;
            }

            sub.calendar_href = if let Some(target) = sub.target_collection.take() {
                crate::model::resolve_collection(&target, &sub_calendars, &parent_href)
            } else {
                parent_href.clone()
            };

            self.controller
                .create_task(sub)
                .await
                .map_err(MobileError::from)?;
        }

        #[cfg(target_os = "android")]
        log::debug!("Rebuilding alarm index after adding {}", parent_uid);

        self.rebuild_alarm_index().await;

        Ok(parent_uid)
    }

    pub async fn change_priority(&self, uid: String, delta: i8) -> Result<String, MobileError> {
        self.dispatch(crate::model::AppIntent::ChangePriority { uid, delta })
            .await
    }

    pub async fn set_status_process(&self, uid: String) -> Result<String, MobileError> {
        self.dispatch(crate::model::AppIntent::StartTask { uid })
            .await
    }

    pub async fn set_status_cancelled(&self, uid: String) -> Result<String, MobileError> {
        self.dispatch(crate::model::AppIntent::CancelTask { uid })
            .await
    }

    pub async fn pause_task(&self, uid: String) -> Result<String, MobileError> {
        self.dispatch(crate::model::AppIntent::PauseTask { uid })
            .await
    }
    pub async fn stop_task(&self, uid: String) -> Result<String, MobileError> {
        self.dispatch(crate::model::AppIntent::StopTask { uid })
            .await
    }
    pub async fn start_task(&self, uid: String) -> Result<String, MobileError> {
        self.dispatch(crate::model::AppIntent::StartTask { uid })
            .await
    }

    pub async fn update_task_smart(
        &self,
        uid: String,
        smart_input: String,
    ) -> Result<(), MobileError> {
        // Calendar guard: refuse the save when the calendar system changed
        // since this edit session's buffer was rendered.
        crate::model::calendar::check_inline_edit(&uid).map_err(MobileError::from)?;
        let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        let def_time = NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M").ok();

        let calendars = self.get_calendars();
        let calendars_model = mobile_calendars_to_model(&calendars);

        let mut store = self.controller.store.lock().await;
        let mut temp_task = match store.get_task_ref(&uid) {
            Some(t) => t.clone(),
            None => return Err(MobileError::from("Task not found".to_string())),
        };
        let original_task = temp_task.clone();
        let old_href = temp_task.calendar_href.clone();

        temp_task.apply_smart_input(&smart_input, &config.tag_aliases, def_time);

        if let Some(target) = temp_task.target_collection.take() {
            temp_task.calendar_href =
                crate::model::resolve_collection(&target, &calendars_model, &old_href);
        }
        let new_href = temp_task.calendar_href.clone();

        let _warnings = store.resolve_dependencies(&mut temp_task);
        temp_task.sequence += 1;
        let final_task = temp_task.clone();

        store.update_or_add_task(temp_task);
        drop(store);

        let mut actions = Vec::new();
        if old_href != new_href {
            actions.push(crate::journal::Action::Move(
                original_task,
                new_href.clone(),
            ));
        }
        actions.push(crate::journal::Action::Update(final_task));

        self.controller
            .persist_changes(actions)
            .await
            .map_err(MobileError::from)?;
        self.rebuild_alarm_index().await;
        // The buffer just parsed successfully under the active system, so
        // it is known-good under it going forward.
        crate::model::calendar::record_inline_edit(&uid);

        Ok(())
    }

    pub async fn update_task_description(
        &self,
        uid: String,
        description: String,
    ) -> Result<(), MobileError> {
        // Calendar guard: refuse the save when the calendar system changed
        // since this edit session's buffer was rendered (recorded in
        // get_task_by_uid). Gregorian buffers carry no marker line, so the
        // registry is what catches a mid-edit switch for them.
        crate::model::calendar::check_inline_edit(&uid).map_err(MobileError::from)?;
        let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
        let def_time =
            chrono::NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M").ok();

        // `get_calendars` locks the store internally, so this must run before the lock below.
        let sub_calendars = mobile_calendars_to_model(&self.get_calendars());

        let mut store = self.controller.store.lock().await;
        if store.get_task_ref(&uid).is_none() {
            return Ok(());
        }
        let is_journal = store
            .get_task_ref(&uid)
            .map(|t| t.is_journal)
            .unwrap_or(false);

        let sync_options = crate::store::SyncTreeOptions {
            aliases: &config.tag_aliases,
            default_reminder_time: def_time,
            trash_retention_days: config.trash_retention_days,
            calendars: &sub_calendars,
        };
        // The description editor holds the serialized subtree minus the
        // root line (see get_task_by_uid): reconcile it as a tree so
        // shadow-bound children update in place instead of duplicating,
        // and deleted lines soft-delete.
        let (actions, _warnings, _mints) = store
            .sync_tree_from_markdown(&uid, &description, &sync_options, is_journal, false)
            .map_err(MobileError::from)?;

        drop(store);
        if !actions.is_empty() {
            self.controller
                .persist_changes(actions)
                .await
                .map_err(MobileError::from)?;
            self.rebuild_alarm_index().await;
        }
        Ok(())
    }

    pub async fn toggle_task(&self, uid: String) -> Result<String, MobileError> {
        self.dispatch(crate::model::AppIntent::ToggleTask { uid })
            .await
    }

    pub async fn toggle_task_shift(&self, uid: String) -> Result<String, MobileError> {
        self.dispatch(crate::model::AppIntent::ToggleTaskShift { uid })
            .await
    }

    pub async fn move_task(
        &self,
        uid: String,
        new_cal_href: String,
    ) -> Result<String, MobileError> {
        self.dispatch(crate::model::AppIntent::MoveTask {
            uid,
            target_href: new_cal_href,
        })
        .await
    }

    pub async fn move_task_tree(
        &self,
        uid: String,
        new_cal_href: String,
    ) -> Result<String, MobileError> {
        self.dispatch(crate::model::AppIntent::MoveTaskTree {
            uid,
            target_href: new_cal_href,
        })
        .await
    }

    pub async fn delete_task(&self, uid: String) -> Result<String, MobileError> {
        self.dispatch(crate::model::AppIntent::DeleteTask { uid })
            .await
    }

    pub async fn duplicate_task_tree(&self, uid: String) -> Result<String, MobileError> {
        self.dispatch(crate::model::AppIntent::DuplicateTaskTree { uid })
            .await
    }

    pub async fn delete_task_tree(&self, uid: String) -> Result<String, MobileError> {
        self.dispatch(crate::model::AppIntent::DeleteTaskTree { uid })
            .await
    }

    pub async fn restore_task_tree(&self, uid: String) -> Result<String, MobileError> {
        self.dispatch(crate::model::AppIntent::RestoreTaskTree { uid })
            .await
    }

    pub async fn toggle_pin(&self, uid: String) -> Result<String, MobileError> {
        self.dispatch(crate::model::AppIntent::TogglePin { uid })
            .await
    }

    pub async fn sync_task_tree_from_markdown(
        &self,
        uid: String,
        markdown: String,
    ) -> Result<(), MobileError> {
        // Calendar guard: same as update_task_description — the buffer was
        // rendered by get_task_by_uid, which recorded the system by uid.
        crate::model::calendar::check_inline_edit(&uid).map_err(MobileError::from)?;
        let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        let def_time =
            chrono::NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M").ok();

        let cals = load_all_calendar_entries(self.ctx.as_ref());

        let mut store = self.controller.store.lock().await;
        let is_journal = store
            .get_task_ref(&uid)
            .map(|t| t.is_journal)
            .unwrap_or(false);
        let sync_options = crate::store::SyncTreeOptions {
            aliases: &config.tag_aliases,
            default_reminder_time: def_time,
            trash_retention_days: config.trash_retention_days,
            calendars: &cals,
        };

        match store.sync_tree_from_markdown(&uid, &markdown, &sync_options, is_journal, true) {
            Ok((actions, warnings, _mints)) => {
                drop(store);
                if !warnings.is_empty() {
                    #[cfg(target_os = "android")]
                    for w in warnings {
                        log::warn!("Dependency resolution: {}", w);
                    }
                }
                if !actions.is_empty() {
                    self.controller
                        .persist_changes(actions)
                        .await
                        .map_err(MobileError::from)?;
                    self.rebuild_alarm_index().await;
                }
                Ok(())
            }
            Err(e) => Err(MobileError::from(e)),
        }
    }

    pub async fn migrate_local_to(
        &self,
        source_href: String,
        target_href: String,
    ) -> Result<String, MobileError> {
        let client = self
            .controller
            .client
            .lock()
            .await
            .as_ref()
            .ok_or(MobileError::from(
                rust_i18n::t!("error_client_not_connected").to_string(),
            ))?
            .clone();
        let tasks = LocalStorage::load_for_href(self.ctx.as_ref(), &source_href)
            .map_err(|e| MobileError::from(e.to_string()))?;
        if tasks.is_empty() {
            return Ok(rust_i18n::t!("status_no_tasks_to_migrate").to_string());
        }
        let count = client
            .migrate_tasks(tasks, &target_href)
            .await
            .map_err(MobileError::from)?;
        Ok(crate::i18n::t_plural("migration_complete_moved", count))
    }

    pub async fn create_local_calendar(
        &self,
        name: String,
        color: Option<String>,
    ) -> Result<String, MobileError> {
        let mut locals = LocalCalendarRegistry::load(self.ctx.as_ref())
            .map_err(|e| MobileError::from(e.to_string()))?;
        let href = format!("local://{}", Uuid::new_v4());
        locals.push(crate::model::CalendarListEntry {
            name,
            href: href.clone(),
            color,
            supports_vjournal: Some(true),
            supports_vevent: Some(true),
        });
        LocalCalendarRegistry::save(self.ctx.as_ref(), &locals)
            .map_err(|e| MobileError::from(e.to_string()))?;
        self.controller
            .store
            .lock()
            .await
            .insert(href.clone(), vec![]);
        Ok(href)
    }

    pub async fn create_remote_calendar(
        &self,
        name: String,
        color: Option<String>,
    ) -> Result<String, MobileError> {
        let client = self
            .controller
            .client
            .lock()
            .await
            .clone()
            .ok_or_else(|| MobileError::from("Offline"))?;
        let href = client
            .create_calendar(&name, color.as_deref())
            .await
            .map_err(|e| MobileError::from(e.to_string()))?;

        // Optimistic update to prevent Android UI jitter
        if let Ok(mut cals) = crate::cache::Cache::load_calendars(self.ctx.as_ref()) {
            cals.push(crate::model::CalendarListEntry {
                name,
                href: href.clone(),
                color,
                supports_vjournal: Some(true),
                supports_vevent: Some(true),
            });
            let _ = crate::cache::Cache::save_calendars(self.ctx.as_ref(), &cals);
        }
        Ok(href)
    }

    pub async fn update_remote_calendar(
        &self,
        href: String,
        name: String,
        color: Option<String>,
    ) -> Result<(), MobileError> {
        let client = self
            .controller
            .client
            .lock()
            .await
            .clone()
            .ok_or_else(|| MobileError::from("Offline"))?;
        client
            .update_calendar(&href, &name, color.as_deref())
            .await
            .map_err(|e| MobileError::from(e.to_string()))?;

        // Optimistic update to prevent Android UI jitter
        if let Ok(mut cals) = crate::cache::Cache::load_calendars(self.ctx.as_ref())
            && let Some(c) = cals.iter_mut().find(|c| c.href == href)
        {
            c.name = name;
            c.color = color;
            let _ = crate::cache::Cache::save_calendars(self.ctx.as_ref(), &cals);
        }
        Ok(())
    }

    pub async fn update_local_calendar(
        &self,
        href: String,
        name: String,
        color: Option<String>,
    ) -> Result<(), MobileError> {
        let mut locals = LocalCalendarRegistry::load(self.ctx.as_ref())
            .map_err(|e| MobileError::from(e.to_string()))?;
        if let Some(cal) = locals.iter_mut().find(|c| c.href == href) {
            cal.name = name;
            cal.color = color;
            LocalCalendarRegistry::save(self.ctx.as_ref(), &locals)
                .map_err(|e| MobileError::from(e.to_string()))?;
            Ok(())
        } else {
            Err(MobileError::from(
                rust_i18n::t!("error_no_calendar_available").to_string(),
            ))
        }
    }

    pub async fn delete_local_calendar(&self, href: String) -> Result<(), MobileError> {
        if href == LOCAL_CALENDAR_HREF {
            return Err(MobileError::from(
                rust_i18n::t!("error_cannot_delete_default_calendar").to_string(),
            ));
        }
        let mut locals = LocalCalendarRegistry::load(self.ctx.as_ref())
            .map_err(|e| MobileError::from(e.to_string()))?;
        if let Some(idx) = locals.iter().position(|c| c.href == href) {
            locals.remove(idx);
            LocalCalendarRegistry::save(self.ctx.as_ref(), &locals)
                .map_err(|e| MobileError::from(e.to_string()))?;
            if let Some(path) = LocalStorage::get_path_for_href(self.ctx.as_ref(), &href) {
                let _ = std::fs::remove_file(path);
            }
            let mut store = self.controller.store.lock().await;
            store.remove(&href);
            drop(store);
            self.rebuild_alarm_index().await;
            Ok(())
        } else {
            Err(MobileError::from(
                rust_i18n::t!("error_no_calendar_available").to_string(),
            ))
        }
    }

    pub async fn snooze_alarm(
        &self,
        task_uid: String,
        alarm_uid: String,
        minutes: u32,
    ) -> Result<(), MobileError> {
        self.apply_store_mutation(&task_uid, |store, id| {
            if let Some((task, _)) = store.get_task_mut(id)
                && task.handle_snooze(&alarm_uid, minutes)
            {
                return Some(task.clone());
            }
            None
        })
        .await?;
        // apply_store_mutation already rebuilds the alarm index
        Ok(())
    }

    pub async fn dismiss_alarm(
        &self,
        task_uid: String,
        alarm_uid: String,
    ) -> Result<(), MobileError> {
        #[cfg(target_os = "android")]
        log::debug!("dismiss_alarm: task={}, alarm={}", task_uid, alarm_uid);
        self.apply_store_mutation(&task_uid, |store, id| {
            if let Some((task, _)) = store.get_task_mut(id)
                && task.handle_dismiss(&alarm_uid)
            {
                return Some(task.clone());
            }
            None
        })
        .await?;
        // apply_store_mutation already rebuilds the alarm index
        #[cfg(target_os = "android")]
        log::debug!("Dismiss successful");
        Ok(())
    }

    pub async fn delete_all_calendar_events(&self) -> Result<u32, MobileError> {
        let client = {
            self.controller
                .client
                .lock()
                .await
                .as_ref()
                .ok_or(MobileError::from(rust_i18n::t!("offline").to_string()))?
                .clone()
        };

        let cals: Vec<String> = {
            self.controller
                .store
                .lock()
                .await
                .calendars
                .keys()
                .filter(|h| !h.starts_with("local://"))
                .cloned()
                .collect()
        };

        let mut total = 0;
        for cal_href in cals {
            if let Ok(count) = client.delete_all_companion_events(&cal_href).await {
                total += count as u32;
            }
        }

        Ok(total)
    }

    pub async fn create_missing_calendar_events(&self) -> Result<u32, MobileError> {
        let all_tasks: Vec<_> = {
            self.controller
                .store
                .lock()
                .await
                .calendars
                .values()
                .flat_map(|m| m.values())
                .cloned()
                .collect()
        };
        let client = {
            self.controller
                .client
                .lock()
                .await
                .as_ref()
                .ok_or(MobileError::from(rust_i18n::t!("offline").to_string()))?
                .clone()
        };

        let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        let count = client
            .sync_multiple_companion_events(&all_tasks, true, config.delete_events_on_completion)
            .await
            .unwrap_or(0);
        Ok(count as u32)
    }

    pub async fn should_keep_notification(
        &self,
        task_uid: String,
        notif_type: String,
        alarm_uid: Option<String>,
    ) -> bool {
        let store = self.controller.store.lock().await;
        let task = match store.get_task_ref(&task_uid) {
            Some(t) => t,
            None => return false,
        };

        if task.status.is_done() || crate::storage::is_system_calendar(&task.calendar_href) {
            return false;
        }

        // A done history snapshot covering the task's current stored occurrence
        // means that instance was completed — possibly on another device — even
        // if the local master has not advanced yet. History snapshots sync as
        // new uids, so trust them.
        let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
        let default_time = config.parsed_default_reminder_time();
        let occurrence_ts = task
            .due
            .as_ref()
            .map(|d| d.to_utc_with_default_time(default_time))
            .or_else(|| {
                task.dtstart
                    .as_ref()
                    .map(|d| d.to_utc_with_default_time(default_time))
            });
        if let Some(ts) = occurrence_ts
            && store.occurrence_completed_at(&task.uid, ts, default_time)
        {
            return false;
        }

        if notif_type == "ongoing" {
            let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
            if !config.show_ongoing_notifications {
                return false;
            }
            return task.status == crate::model::TaskStatus::InProcess;
        }

        if notif_type == "alarm" && task.status == crate::model::TaskStatus::InProcess {
            return false;
        }

        if notif_type == "alarm"
            && let Some(a_uid) = alarm_uid
        {
            if let Some(alarm) = task.alarms.iter().find(|a| a.uid == a_uid) {
                if alarm.acknowledged.is_some() {
                    return false;
                }
                let now = chrono::Utc::now();
                let trigger_dt = match alarm.trigger {
                    crate::model::AlarmTrigger::Absolute(dt) => dt,
                    crate::model::AlarmTrigger::Relative(mins) => {
                        let config =
                            crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
                        let default_time = config.parsed_default_reminder_time();
                        let Some(anchor) = task.relative_alarm_anchor(default_time) else {
                            return false;
                        };
                        anchor + chrono::Duration::minutes(mins as i64)
                    }
                    crate::model::AlarmTrigger::Location { .. } => return false,
                };
                if trigger_dt > now + chrono::Duration::minutes(5) {
                    return false;
                }
            } else if a_uid.starts_with("implicit_") {
                let parts: Vec<&str> = a_uid.split('|').collect();
                if parts.len() >= 2 {
                    let type_key_with_colon = parts[0];
                    let expected_ts = parts[1];

                    let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
                    let default_time =
                        chrono::NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M")
                            .unwrap_or_else(|_| chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap());

                    let mut current_ts = None;
                    if type_key_with_colon == "implicit_due:" {
                        // Accept the stored due date or any projected RRULE
                        // occurrence: by the time the reminder rings, the
                        // projection has already advanced to the next one.
                        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(expected_ts)
                            && RecurrenceEngine::is_due_moment(
                                task,
                                dt.with_timezone(&chrono::Utc),
                                default_time,
                            )
                        {
                            current_ts = Some(expected_ts.to_string());
                        }
                    } else if type_key_with_colon == "implicit_start:"
                        && let Some(start) = &task.dtstart
                    {
                        current_ts =
                            Some(start.to_utc_with_default_time(default_time).to_rfc3339());
                    }

                    if current_ts.as_deref() != Some(expected_ts) {
                        return false;
                    }

                    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(expected_ts)
                        && task.has_alarm_at(dt.with_timezone(&chrono::Utc), default_time)
                    {
                        return false;
                    }
                }
            } else {
                return false;
            }
        }

        true
    }

    /// Start an OIDC device-flow login (RFC 8628) for a CalDAV server that
    /// only accepts OIDC authorization (issue #118). Returns a pending login
    /// the user completes on any device: show `user_code` and open
    /// `verification_uri`, then call [`Self::finish_oidc_login`].
    pub async fn start_oidc_login(
        &self,
        issuer: String,
        client_id: String,
        client_secret: Option<String>,
        scope: Option<String>,
    ) -> Result<MobileOidcLogin, MobileError> {
        use crate::client::oidc::{HyperTransport, OidcClient, start_device_login};

        let transport = HyperTransport::new().map_err(|e| MobileError::Generic(e.to_string()))?;
        let client = OidcClient::new(transport);
        let (meta, authz) = start_device_login(
            &client,
            &issuer,
            &client_id,
            client_secret.as_deref(),
            scope.as_deref(),
        )
        .await
        .map_err(|e| MobileError::Generic(e.to_string()))?;

        Ok(MobileOidcLogin {
            user_code: authz.user_code,
            verification_uri: authz.verification_uri,
            verification_uri_complete: authz.verification_uri_complete,
            issuer: meta.issuer,
            client_id,
            client_secret,
            scope,
            device_code: authz.device_code,
            token_endpoint: meta.token_endpoint,
            expires_in: authz.expires_in as u32,
            interval: authz.interval as u32,
        })
    }

    /// Complete a device-flow login started with [`Self::start_oidc_login`].
    /// Polls the provider's token endpoint until the user authorizes (or the
    /// code expires), then persists the token bundle in the OS keyring and
    /// switches the account to OIDC authentication.
    pub async fn finish_oidc_login(&self, login: MobileOidcLogin) -> Result<(), MobileError> {
        use crate::client::oidc::{
            DeviceAuthorization, HyperTransport, OidcClient, OidcMetadata, finish_device_login,
            save_bundle,
        };

        let transport = HyperTransport::new().map_err(|e| MobileError::Generic(e.to_string()))?;
        let client = OidcClient::new(transport);
        let meta = OidcMetadata {
            issuer: login.issuer.clone(),
            authorization_endpoint: String::new(),
            token_endpoint: login.token_endpoint.clone(),
            device_authorization_endpoint: None,
        };
        let authz = DeviceAuthorization {
            device_code: login.device_code,
            user_code: login.user_code,
            verification_uri: login.verification_uri,
            verification_uri_complete: login.verification_uri_complete,
            expires_in: login.expires_in as u64,
            interval: login.interval as u64,
        };
        let bundle = finish_device_login(
            &client,
            &meta,
            &login.client_id,
            login.client_secret.as_deref(),
            &authz,
        )
        .await
        .map_err(|e| MobileError::Generic(e.to_string()))?;

        let mut c = load_mobile_config_with_credentials(self.ctx.as_ref());
        c.auth_mode = crate::config::AuthMode::Oidc;
        c.oidc_issuer = login.issuer;
        c.oidc_client_id = login.client_id;
        c.oidc_scope = login.scope;
        save_bundle(&c.oidc_keyring_key(), &bundle)
            .map_err(|e| MobileError::Generic(e.to_string()))?;
        c.save_with_credentials(self.ctx.as_ref())
            .map(|_| ())
            .map_err(MobileError::from)
    }
}

impl CfaitMobile {
    /// Maps fired location-reminder entries to notification payloads, skipping
    /// tasks that no longer exist or were completed on another device.
    fn fired_location_to_mobile(
        &self,
        fired: Vec<crate::alarm_index::LocationAlarmEntry>,
    ) -> Vec<MobileAlarmInfo> {
        let store = self.controller.store.blocking_lock();
        fired
            .into_iter()
            .filter(|e| {
                store.get_task_ref(&e.task_uid).is_some_and(|task| {
                    !task.status.is_done()
                        && !crate::storage::is_system_calendar(&task.calendar_href)
                })
            })
            .map(|e| {
                // Inline `geo:lat,lon` pseudo-locations display as bare coordinates.
                let locs = e
                    .locations
                    .iter()
                    .map(|l| l.strip_prefix("geo:").unwrap_or(l))
                    .collect::<Vec<_>>()
                    .join(", ");
                let body = if e.event == "leave" {
                    rust_i18n::t!("alarm_leaving_location", location = locs).to_string()
                } else {
                    rust_i18n::t!("alarm_at_location", location = locs).to_string()
                };
                MobileAlarmInfo {
                    task_uid: e.task_uid,
                    alarm_uid: e.alarm_uid,
                    title: e.task_title,
                    body,
                }
            })
            .collect()
    }

    /// Loads the alarm index (from the in-memory cache, disk, or a fresh
    /// rebuild) the same way the time-alarm path does.
    fn location_alarm_index(&self) -> AlarmIndex {
        {
            let cached = self.alarm_index_cache.blocking_lock();
            if let Some(ref index) = *cached {
                return index.clone();
            }
        }
        let index = AlarmIndex::load(self.ctx.as_ref());
        if !index.is_empty() || index.has_location_alarms() {
            *self.alarm_index_cache.blocking_lock() = Some(index.clone());
            return index;
        }
        // Empty index on disk: rebuild from the store once.
        let store = self.controller.store.blocking_lock();
        let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        let index = AlarmIndex::rebuild_from_tasks(
            &store.calendars,
            &config.disabled_calendars,
            config.auto_reminders,
            &config.default_reminder_time,
        );
        drop(store);
        let _ = index.save(self.ctx.as_ref());
        *self.alarm_index_cache.blocking_lock() = Some(index.clone());
        index
    }

    async fn apply_store_mutation<F>(&self, uid: &str, mutator: F) -> Result<(), MobileError>
    where
        F: FnOnce(&mut TaskStore, &str) -> Option<Task>,
    {
        let mut store = self.controller.store.lock().await;
        let task_to_save = mutator(&mut store, uid).ok_or(MobileError::from(
            rust_i18n::t!("error_task_not_found").to_string(),
        ))?;
        drop(store);

        self.controller
            .update_task(task_to_save)
            .await
            .map_err(MobileError::from)?;

        self.rebuild_alarm_index().await;

        Ok(())
    }

    /// Load every local calendar from disk, applying the journal, returning (href, tasks) pairs.
    fn load_all_local_calendars(&self) -> Vec<(String, Vec<Task>)> {
        let mut out = Vec::new();
        if let Ok(locals) = LocalCalendarRegistry::load(self.ctx.as_ref()) {
            for loc in locals {
                match LocalStorage::load_for_href(self.ctx.as_ref(), &loc.href) {
                    Ok(mut tasks) => {
                        crate::journal::Journal::apply_to_tasks(
                            self.ctx.as_ref(),
                            &mut tasks,
                            &loc.href,
                        );
                        out.push((loc.href, tasks));
                    }
                    Err(e) => {
                        #[cfg(target_os = "android")]
                        log::error!("Failed to load {} - data corruption: {}", loc.href, e);
                        #[cfg(not(target_os = "android"))]
                        eprintln!("Failed to load {} - data corruption: {}", loc.href, e);
                    }
                }
            }
        }
        out
    }

    /// Load the on-disk cache for a single remote href into the store (no-op if unreadable).
    fn load_cached_remote_into_store(&self, store: &mut TaskStore, href: &str) {
        if let Ok((mut cached, _)) = Cache::load(self.ctx.as_ref(), href) {
            crate::journal::Journal::apply_to_tasks(self.ctx.as_ref(), &mut cached, href);
            store.insert(href.to_string(), cached);
        }
    }

    /// Extract inline goals/aliases from `input`, persist config changes, and apply alias
    /// retroactions to existing tasks. Returns `(clean_input, early_return)` where
    /// `early_return = Some(value)` means the caller should `return Ok(value)` immediately.
    async fn apply_inline_metadata(
        &self,
        input: &str,
        config: &mut Config,
    ) -> Result<(String, Option<String>), MobileError> {
        let (clean_input_1, new_goals) = crate::model::extract_inline_goals(input);
        let (clean_input, new_aliases) = crate::model::extract_inline_aliases(&clean_input_1);

        let config_changed = !new_goals.is_empty() || !new_aliases.is_empty();

        if !new_goals.is_empty() {
            config.goals.extend(new_goals);
        }

        if !new_aliases.is_empty() {
            for (k, v) in &new_aliases {
                crate::model::validate_alias_integrity(k, v, &config.tag_aliases)
                    .map_err(MobileError::from)?;
            }
            config.tag_aliases.extend(new_aliases.clone());

            let mut store = self.controller.store.lock().await;
            let all_modified: Vec<_> = new_aliases
                .iter()
                .flat_map(|(key, tags)| store.apply_alias_retroactively(key, tags))
                .collect();
            drop(store);
            for t in all_modified {
                self.controller
                    .update_task(t)
                    .await
                    .map_err(MobileError::from)?;
            }
        }

        if config_changed {
            let old_config = Config::load(self.ctx.as_ref()).unwrap_or_default();
            config.update_sync_timestamp_if_changed(&old_config);
            config.save(self.ctx.as_ref()).map_err(MobileError::from)?;

            let trimmed = clean_input.trim();
            if trimmed.is_empty()
                || (!trimmed.contains(' ')
                    && (trimmed.starts_with('#')
                        || trimmed.starts_with("@@")
                        || trimmed.to_lowercase().starts_with("loc:")))
            {
                return Ok((clean_input, Some("ALIAS_UPDATED".to_string())));
            }
        }
        if clean_input.trim().is_empty() {
            return Ok((clean_input, Some(String::new())));
        }
        Ok((clean_input, None))
    }

    /// Resolve the destination calendar for a freshly-parsed task, honouring an explicit
    /// `target_collection`, the active session calendar, the config default, and the first
    /// visible calendar as a last resort. Mutates `task.calendar_href` accordingly.
    async fn resolve_task_calendar(&self, task: &mut Task, config: &Config) {
        let mobile_calendars = self.get_calendars();
        let calendars = mobile_calendars_to_model(&mobile_calendars);
        let active_cal = self.session.lock().await.active_calendar_href.clone();
        let inherited_href = active_cal
            .or(config.default_calendar.clone())
            .unwrap_or_else(|| {
                mobile_calendars
                    .iter()
                    .find(|c| c.is_visible && !c.is_disabled)
                    .map(|c| c.href.clone())
                    .unwrap_or_else(|| LOCAL_CALENDAR_HREF.to_string())
            });

        task.calendar_href = if let Some(target) = task.target_collection.take() {
            crate::model::resolve_collection(&target, &calendars, &inherited_href)
        } else {
            inherited_href
        };
    }

    async fn apply_connection(&self, config: Config) -> Result<String, MobileError> {
        let (client, cals, _, _, warning) =
            RustyClient::connect_with_fallback(self.ctx.clone(), config, Some("Android"))
                .await
                .map_err(MobileError::from)?;
        *self.controller.client.lock().await = Some(client.clone());
        let fetch_result = client.get_all_tasks(&cals).await;
        let mut store = self.controller.store.lock().await;
        store.clear();
        for (href, tasks) in self.load_all_local_calendars() {
            store.insert(href, tasks);
        }
        match fetch_result {
            Ok(results) => {
                let mut fetched_hrefs = HashSet::new();
                for (href, mut tasks) in results {
                    crate::journal::Journal::apply_to_tasks(self.ctx.as_ref(), &mut tasks, &href);
                    store.insert(href.clone(), tasks);
                    fetched_hrefs.insert(href);
                }
                for cal in &cals {
                    if !cal.href.starts_with("local://") && !fetched_hrefs.contains(&cal.href) {
                        self.load_cached_remote_into_store(&mut store, &cal.href);
                    }
                }
            }
            Err(e) => {
                for cal in &cals {
                    if !cal.href.starts_with("local://") && !store.calendars.contains_key(&cal.href)
                    {
                        self.load_cached_remote_into_store(&mut store, &cal.href);
                    }
                }
                drop(store);
                self.rebuild_alarm_index().await;
                if let Some(w) = warning {
                    return Err(MobileError::from(w));
                } else {
                    return Err(MobileError::from(e));
                }
            }
        }
        drop(store);

        self.rebuild_alarm_index().await;
        Ok(warning.unwrap_or_else(|| rust_i18n::t!("status_connected").to_string()))
    }

    async fn rebuild_alarm_index(&self) {
        let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
        // Snapshot under the lock, then rebuild without holding it (see
        // load_from_cache): a slow rebuild must not block the store.
        let calendars_snapshot = {
            let store = self.controller.store.lock().await;
            store.calendars.clone()
        };
        let index = AlarmIndex::rebuild_from_tasks(
            &calendars_snapshot,
            &config.disabled_calendars,
            config.auto_reminders,
            &config.default_reminder_time,
        );
        match index.save(self.ctx.as_ref()) {
            Ok(_) => {
                #[cfg(target_os = "android")]
                log::debug!("Alarm index rebuilt with {} alarms", index.len());
                *self.alarm_index_cache.lock().await = Some(index);
            }
            Err(e) => {
                #[cfg(target_os = "android")]
                log::warn!("Failed to save alarm index: {}", e);
                #[cfg(not(target_os = "android"))]
                let _ = e;
            }
        }
    }

    fn create_debug_export_internal(&self) -> Result<String, MobileError> {
        #[cfg(target_os = "android")]
        {
            log::logger().flush();

            let data_dir = self
                .ctx
                .get_data_dir()
                .map_err(|e| MobileError::from(e.to_string()))?;
            let cache_dir = self
                .ctx
                .get_cache_dir()
                .map_err(|e| MobileError::from(e.to_string()))?;
            let config_dir = self
                .ctx
                .get_config_dir()
                .map_err(|e| MobileError::from(e.to_string()))?;
            let export_path = cache_dir.join("cfait_debug_export.zip");
            let file = std::fs::File::create(&export_path)
                .map_err(|e| MobileError::from(e.to_string()))?;
            let mut zip = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .unix_permissions(0o755);
            let mut add_dir = |dir: &std::path::Path, prefix: &str| -> Result<(), MobileError> {
                if let Ok(entries) = std::fs::read_dir(dir) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if path.is_file() {
                            let file_name = path.file_name().unwrap().to_string_lossy();
                            if file_name.ends_with(".lock") || file_name == "cfait_debug_export.zip"
                            {
                                continue;
                            }
                            zip.start_file(format!("{}{}", prefix, file_name), options)
                                .map_err(|e| MobileError::from(e.to_string()))?;
                            if file_name == "config.toml" {
                                let mut config =
                                    Config::load(self.ctx.as_ref()).unwrap_or_default();
                                config.username = "[REDACTED]".to_string();
                                config.password = "[REDACTED]".to_string();
                                use std::io::Write;
                                zip.write_all(
                                    toml::to_string_pretty(&config)
                                        .unwrap_or_default()
                                        .as_bytes(),
                                )
                                .map_err(|e| MobileError::from(e.to_string()))?;
                            } else {
                                let mut f = std::fs::File::open(&path)
                                    .map_err(|e| MobileError::from(e.to_string()))?;
                                let mut buffer = Vec::new();
                                use std::io::Read;
                                f.read_to_end(&mut buffer)
                                    .map_err(|e| MobileError::from(e.to_string()))?;
                                use std::io::Write;
                                zip.write_all(&buffer)
                                    .map_err(|e| MobileError::from(e.to_string()))?;
                            }
                        }
                    }
                }
                Ok(())
            };
            add_dir(&data_dir, "data/")?;
            add_dir(&config_dir, "config/")?;
            add_dir(&cache_dir, "cache/")?;

            // If a custom data dir is set, also export the internal one as a backup
            let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
            if let Some(custom_dir) = config.data_dir {
                if let Ok(conf_dir) = self.ctx.get_config_dir() {
                    if let Some(parent) = conf_dir.parent() {
                        let internal_data_dir = parent.join("data");
                        if internal_data_dir != data_dir && internal_data_dir.exists() {
                            add_dir(&internal_data_dir, "data_internal/")?;
                        }
                    }
                }

                let custom_path = std::path::PathBuf::from(custom_dir);
                if custom_path != data_dir && custom_path.exists() {
                    add_dir(&custom_path, "data_custom/")?;
                }
            }

            zip.finish().map_err(|e| MobileError::from(e.to_string()))?;
            return Ok(export_path.to_string_lossy().to_string());
        }
        #[cfg(not(target_os = "android"))]
        {
            Err(MobileError::from(
                rust_i18n::t!("debug_export_android_only").to_string(),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CfaitMobile, LOCAL_CALENDAR_HREF, Uuid, apply_mobile_credentials_update,
        firing_entries_to_mobile, task_to_summary,
    };
    use crate::alarm_index::AlarmIndexEntry;
    use crate::config::Config;
    use crate::model::Task;
    use crate::store::TaskStore;
    use std::collections::HashMap;
    use std::sync::Arc;

    #[test]
    fn preserves_existing_password_when_android_ui_leaves_password_blank() {
        let mut config = Config {
            username: "alice".to_string(),
            password: "secret".to_string(),
            ..Config::default()
        };

        apply_mobile_credentials_update(&mut config, "alice", "");

        assert_eq!(config.username, "alice");
        assert_eq!(config.password, "secret");
    }

    #[test]
    fn clears_password_when_username_changes_without_new_password() {
        let mut config = Config {
            username: "alice".to_string(),
            password: "secret".to_string(),
            ..Config::default()
        };

        apply_mobile_credentials_update(&mut config, "bob", "");

        assert_eq!(config.username, "bob");
        assert!(config.password.is_empty());
    }

    #[test]
    fn replaces_password_when_user_enters_a_new_one() {
        let mut config = Config {
            username: "alice".to_string(),
            password: "secret".to_string(),
            ..Config::default()
        };

        apply_mobile_credentials_update(&mut config, "alice", "new-secret");

        assert_eq!(config.username, "alice");
        assert_eq!(config.password, "new-secret");
    }

    #[test]
    fn description_subtasks_follow_the_parent_target_collection() {
        let root = std::env::temp_dir().join(format!("cfait-mobile-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();

        let mobile = CfaitMobile::new(root.to_string_lossy().to_string());
        let herbary_href =
            futures::executor::block_on(mobile.create_local_calendar("herbary".to_string(), None))
                .unwrap();
        let balcony_href =
            futures::executor::block_on(mobile.create_local_calendar("balcony".to_string(), None))
                .unwrap();
        mobile
            .set_default_calendar(LOCAL_CALENDAR_HREF.to_string())
            .unwrap();

        let parent_uid = futures::executor::block_on(mobile.add_task_with_description(
            "water the tomatoes col:herbary".to_string(),
            "pick the herbs\n- [ ] rinse the herbs\n- [ ] wash the leaves col:balcony".to_string(),
        ))
        .unwrap();
        assert!(!parent_uid.is_empty());

        let store = mobile.controller.store.blocking_lock();
        assert_eq!(
            store.index.get(&parent_uid).map(String::as_str),
            Some(herbary_href.as_str()),
            "parent should land in its col: target"
        );
        let subtasks: Vec<&crate::model::Task> = store
            .calendars
            .values()
            .flat_map(|tasks| tasks.values())
            .filter(|t| t.parent_uid.as_deref() == Some(parent_uid.as_str()))
            .collect();
        assert_eq!(subtasks.len(), 2);
        let plain = subtasks
            .iter()
            .copied()
            .find(|t| t.summary.contains("rinse the herbs"))
            .expect("plain subtask should follow the parent's target collection");
        assert_eq!(plain.calendar_href, herbary_href);
        let moved = subtasks
            .iter()
            .copied()
            .find(|t| t.summary.contains("wash the leaves"))
            .expect("col:-tagged subtask should exist");
        assert_eq!(
            moved.calendar_href, balcony_href,
            "a subtask's own col: should override the inherited collection"
        );
        drop(store);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn description_subtask_preserves_explicit_dep_alongside_numbering() {
        let root = std::env::temp_dir().join(format!("cfait-mobile-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();

        let mobile = CfaitMobile::new(root.to_string_lossy().to_string());

        // A blocker that the subtask will reference by short uid via dep:.
        let blocker_uid =
            futures::executor::block_on(mobile.add_task_smart("mix the potting soil".to_string()))
                .unwrap();
        assert!(!blocker_uid.is_empty());

        // "water the seedlings" is numbered (so it depends on "loosen the soil")
        // AND carries an explicit dep: on the blocker. Both must survive.
        let parent_uid = futures::executor::block_on(mobile.add_task_with_description(
            "pot up the seedlings".to_string(),
            format!(
                "1. [ ] loosen the soil\n2. [ ] water the seedlings dep:{}",
                &blocker_uid[..8]
            ),
        ))
        .unwrap();
        assert!(!parent_uid.is_empty());

        let store = mobile.controller.store.blocking_lock();
        let subtasks: Vec<&crate::model::Task> = store
            .calendars
            .values()
            .flat_map(|tasks| tasks.values())
            .filter(|t| t.parent_uid.as_deref() == Some(parent_uid.as_str()))
            .collect();
        assert_eq!(subtasks.len(), 2);

        let loosened_uid = subtasks
            .iter()
            .copied()
            .find(|t| t.summary.contains("loosen the soil"))
            .expect("first subtask should exist")
            .uid
            .clone();
        let watered = subtasks
            .iter()
            .copied()
            .find(|t| t.summary.contains("water the seedlings"))
            .expect("numbered subtask should exist");

        assert!(
            watered.dependencies.contains(&loosened_uid),
            "numbering-derived dependency should be preserved"
        );
        assert!(
            watered.dependencies.contains(&blocker_uid),
            "explicit dep: token should be preserved alongside numbering"
        );
        drop(store);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn flat_documents_do_not_preview_their_body_in_task_rows() {
        // A journal page stores its whole document in the description. Its
        // headers and plain list items must not render as indented sub-items
        // in task list rows (mirrors the TUI and GUI guards); the row stays
        // marked as openable so the content is one tap away.
        let mut page =
            crate::model::Task::new("field notes", &std::collections::HashMap::new(), None);
        page.is_journal = true;
        page.description = "# Overview\n- [ ] a real task\n- plain list line".to_string();

        let summary = task_to_summary(&page, &std::collections::HashMap::new());
        assert!(
            summary.description_inline.is_empty(),
            "a journal page's headers and list items must not render as row sub-items"
        );
        assert!(
            summary.has_description,
            "a page with content still shows the openable indicator"
        );

        let mut flat = crate::model::Task::new("flat doc", &std::collections::HashMap::new(), None);
        flat.flat = true;
        flat.description = "## Heading\n- [ ] a real task\n- plain list line".to_string();

        let flat_summary = task_to_summary(&flat, &std::collections::HashMap::new());
        assert!(
            flat_summary.description_inline.is_empty(),
            "an is:flat document must not preview its body in the row"
        );
        assert!(flat_summary.has_description);

        // A regular task with prose still previews normally.
        let mut plain =
            crate::model::Task::new("water the plants", &std::collections::HashMap::new(), None);
        plain.description = "do it in the morning\nbefore the heat".to_string();

        let plain_summary = task_to_summary(&plain, &std::collections::HashMap::new());
        assert!(!plain_summary.description_inline.is_empty());
        assert!(plain_summary.has_description);
    }

    #[test]
    fn firing_entries_dedupe_same_moment_per_task() {
        let mut store = TaskStore::new(Arc::new(crate::context::TestContext::new()));
        for (uid, summary) in [
            ("task-1", "water the tomatoes"),
            ("task-2", "bake the sourdough"),
        ] {
            let mut task = Task::new(summary, &HashMap::new(), None);
            task.uid = uid.to_string();
            store.add_task(task);
        }

        let t_ms = 1_700_000_000_000;
        let entry = |task_uid: &str, alarm_uid: &str, trigger_ms: i64| AlarmIndexEntry {
            trigger_ms,
            task_uid: task_uid.to_string(),
            alarm_uid: alarm_uid.to_string(),
            task_title: "a task".to_string(),
            calendar_href: "cal".to_string(),
            is_implicit: false,
            description: None,
        };

        // Entries arrive sorted by trigger_ms: two snooze chains of task-1 are
        // 6s apart, with an unrelated task's alarm in between.
        let entries = vec![
            entry("task-1", "snooze-a", t_ms),
            entry("task-2", "other-task-alarm", t_ms + 2_000),
            entry("task-1", "snooze-b", t_ms + 6_000),
        ];

        let infos = firing_entries_to_mobile(&store, entries);
        let alarm_uids: Vec<_> = infos.iter().map(|i| i.alarm_uid.clone()).collect();
        assert_eq!(alarm_uids, vec!["snooze-a", "other-task-alarm"]);
    }
}
