// SPDX-License-Identifier: GPL-3.0-or-later
// Manages the application state for the GUI (Iced).

use crate::client::RustyClient;
use crate::config::{AppTheme, Config, LogLevel};
use crate::context::AppContext;
use crate::gui::icon;
use crate::model::{Alarm, CalendarListEntry, Task as TodoTask};
use crate::store::TaskStore;
use crate::system::SystemEvent;
use iced::widget::text_editor;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use strum::IntoEnumIterator;
use tokio::sync::mpsc;

#[derive(PartialEq, Clone, Copy, Debug, Default)]
pub enum AppState {
    #[default]
    Loading,
    Onboarding,
    Active,
    Settings,
    Help(crate::help::HelpTab, u8),
}

#[derive(Default, PartialEq, Clone, Copy, Debug)]
pub enum SidebarMode {
    #[default]
    Calendars,
    Categories,
    Locations,
    Journal,
    Goals,
}

#[derive(PartialEq, Clone, Copy, Debug, Default)]
pub enum Focus {
    #[default]
    MainList,
    Sidebar,
    SearchInput,
    AddTaskInput,
    Journal,
    JournalTitle,
}

#[derive(Debug, Clone, Copy)]
pub enum ResizeDirection {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

/// Which editor a suggestion cycle (or the context banner) is attached to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionEditor {
    TaskInput,
    TaskDescription,
    Journal,
    Search,
}

/// Repeated Tab presses cycle through the suggestion list produced for a
/// single word. `range` is the byte range of the completed word *after* the
/// last application, so the next Tab can verify the word is still intact and
/// swap in the next match.
pub struct SuggestionCycle {
    pub range: std::ops::Range<usize>,
    /// Byte offset where the caret was left after the last application:
    /// `range.end`, plus one when a trailing space was auto-appended because
    /// the word ended the buffer. The cycle ends as soon as the caret moves
    /// past this offset (typing a space or any other key).
    pub caret_end: usize,
    pub index: usize,
    pub suggestions: Vec<crate::model::autocomplete::Suggestion>,
    pub editor: SuggestionEditor,
}

impl SuggestionCycle {
    /// Caret offset after applying `replacement` over `range` in a buffer of
    /// length `text_len` (mirrors `apply_suggestion_to_content`: a trailing
    /// space is appended when the word ended the buffer).
    pub fn caret_after_apply(
        range: &std::ops::Range<usize>,
        replacement: &str,
        text_len: usize,
    ) -> usize {
        range.start + replacement.len() + usize::from(range.end == text_len)
    }

    /// Whether the cycle is still live at `cursor`: the completed word must
    /// still be intact at `range` and the caret must still be on it (or on
    /// the auto-appended space right after it). Moving the caret anywhere
    /// else — e.g. pressing space to start a new word — ends the cycle.
    pub fn is_live_at(&self, text: &str, cursor: usize) -> bool {
        cursor >= self.range.start
            && cursor <= self.caret_end
            && text.get(self.range.clone())
                == Some(self.suggestions[self.index].replacement.as_str())
    }
}

pub struct GuiApp {
    pub core_config: Config,
    pub state: AppState,
    pub ctx: Arc<dyn AppContext>,
    pub store: TaskStore,
    pub controller: crate::controller::TaskController,
    pub session: crate::model::SessionState,
    pub tasks: Vec<crate::store::TaskListItem>,
    pub calendars: Vec<CalendarListEntry>,
    pub client: Option<RustyClient>,
    pub tag_aliases: HashMap<String, Vec<String>>,
    pub bg_tx: Option<tokio::sync::mpsc::Sender<crate::gui::async_ops::WorkerCommand>>,

    // Cached Sidebar Data (computed once, not in view())
    pub cached_categories: Vec<crate::store::AggregateItem>,
    pub cached_locations: Vec<crate::store::AggregateItem>,
    pub cached_journal_pages: Vec<crate::store::JournalPageItem>,

    // --- Stable ID Cache ---
    // Maps Task UID -> Iced Widget ID. Ensures the View and Update loops use the exact same ID instance.
    pub task_ids: HashMap<String, iced::widget::Id>,

    // UI State
    pub sidebar_mode: SidebarMode,
    pub active_cal_href: Option<String>,
    pub hidden_calendars: HashSet<String>,
    pub disabled_calendars: HashSet<String>,
    pub yanked_uid: Option<String>,
    pub yank_lock_active: bool,

    pub hovered_tag_uid: Option<String>,

    // Track selected task for highlighting
    pub selected_uid: Option<String>,

    pub active_focus: Focus,
    pub sidebar_selection_idx: usize,
    pub journal_date: chrono::NaiveDate,
    pub journal_editor_content: text_editor::Content,
    /// Word/character counts for the journal editor's status line. Counts the
    /// selection when one is active, the whole document otherwise. Cached and
    /// refreshed on editor actions rather than computed per frame.
    pub journal_count_words: usize,
    pub journal_count_chars: usize,
    pub journal_count_is_selection: bool,
    /// Approximate scroll offset (in lines) of the journal editor. iced's
    /// `text_editor::Content` does not expose its scroll position, so the app
    /// tracks it here to keep the caret visible while typing.
    pub journal_editor_scroll: i32,
    pub journal_editing_href: Option<String>,
    pub journal_editing_uid: Option<String>,
    pub journal_title_input: String,
    pub journal_debounce_version: usize,
    pub journal_title_debounce_version: usize,
    /// Whether the Journal tab has been opened at least once since app start.
    /// The first visit defaults to today's daily note; later visits restore
    /// whatever page/date the user left the tab on.
    pub journal_initialized: bool,

    // Preferences
    pub hide_completed: bool,
    pub strikethrough_completed: bool,
    pub dim_future_tasks: bool,
    pub hide_fully_completed_tags: bool,
    pub hide_aliases_in_sidebar: bool,
    pub show_inline_descriptions: bool,
    pub sort_cutoff_days: Option<u32>,
    pub sort_standard_by_priority: bool,
    pub paused_sort_behavior: crate::config::PausedSortBehavior,
    pub sort_tiebreak_recent: bool,
    pub sort_preset: crate::config::SortPreset,
    pub date_format: crate::config::DateFormat,
    pub calendar_system: crate::config::CalendarSystem,
    pub current_theme: AppTheme,

    // Store the resolved random theme for this session
    pub resolved_random_theme: AppTheme,

    // Filter State
    pub filter_min_duration: Option<u32>,
    pub filter_max_duration: Option<u32>,
    pub filter_include_unset_duration: bool,

    pub quick_filter_term: String,
    pub quick_filter_icon: String,
    pub show_quick_filter: bool,
    pub show_calendars_tab: bool,
    pub show_tags_tab: bool,
    pub show_locations_tab: bool,
    pub show_goals_tab: bool,
    pub show_journal_tab: bool,
    pub blur_when_unfocused: bool,
    pub is_window_focused: bool,
    pub cached_goals_progress: HashMap<String, (u32, Vec<f32>)>,
    pub cached_task_goals: Vec<(String, String, crate::config::Goal, u32, Vec<f32>)>,
    pub sidebar_is_hidden: bool,
    pub sort_collections_by_size: bool,
    pub ob_quick_filter_term_input: String,
    pub ob_quick_filter_icon_input: String,

    // Inputs - Main
    pub input_value: text_editor::Content,
    pub description_value: text_editor::Content,
    pub search_value: text_editor::Content,
    pub search_debounce_version: usize,
    pub search_highlight_regex: Option<std::rc::Rc<regex::Regex>>,
    pub editing_uid: Option<String>,
    pub editing_tree_uid: Option<String>,
    pub creating_child_of: Option<String>,
    pub moving_task_uid: Option<String>,
    pub moving_task_is_tree: bool,
    pub move_target_idx: usize,
    pub child_lock_active: bool,
    pub creating_with_desc: bool,
    pub new_task_title: String,
    pub expanded_tasks: HashSet<String>,
    pub unsynced_changes: bool,
    pub unsynced_tooltip: String,
    pub last_sync_failed: bool,
    /// True while a remote synchronization is in flight (drives the spinner).
    pub syncing: bool,
    /// Current frame of the sync spinner animation.
    pub spinner_frame: usize,

    // Session UI state
    pub adding_session_uid: Option<String>,
    pub editing_session_idx: Option<usize>,
    pub session_input: iced::widget::text_editor::Content,
    pub show_all_sessions: HashSet<String>,

    // Computed State (Persisted for view borrowing)
    pub current_placeholder: String,
    pub search_placeholder: String,
    pub notes_placeholder: String,

    // UI Visuals
    pub location_tab_icon: char,
    pub random_icon: char, // NEW
    pub goal_icon: char,
    pub focus_icon: char,
    pub journal_icon: char,
    pub create_journal_icon: char,

    // Inputs - Settings (Aliases)
    pub alias_input_key: String,
    pub alias_input_values: String,
    pub editing_alias_key: Option<String>,

    // Inputs - Settings (Goals)
    pub goal_input_key: String,
    pub goal_input_type: crate::config::GoalType,
    pub goal_input_target: String,
    pub goal_input_amount: String,
    pub goal_input_unit: crate::config::IntervalUnit,
    pub editing_goal_key: Option<String>,

    pub ob_trash_retention_input: String,
    pub trash_retention_days: u32,

    pub ob_default_duration_goal_mins_input: String,
    pub sessions_count_as_completions: bool,

    // System
    pub loading: bool,
    pub error_msg: Option<String>,
    pub info_msg: Option<String>,
    pub info_msg_version: usize,
    /// Which form (Onboarding/Settings) submitted the in-flight connect via
    /// Save & connect, so a failure can return there with the error banner
    /// instead of dumping the user into the empty main view.
    pub connect_form_origin: Option<AppState>,
    /// True after the app version was copied from the About tab; the version
    /// tooltip shows "copied" until the cursor leaves the version text.
    pub version_copied: bool,
    /// Monotonically incremented on every user-initiated store mutation.
    /// Used to detect if edits happened during an async refresh load.
    pub edit_generation: u64,
    /// Snapshot of edit_generation when an async local refresh was started.
    /// Compared on LocalLoaded to decide whether a full store replace is safe.
    pub pending_refresh_generation: u64,
    /// An external change was detected while a load was in flight; the reload
    /// is re-dispatched once the load finishes (see `release_loading`).
    pub pending_external_reload: bool,
    /// A manual refresh was requested while a load was in flight; the refresh
    /// is re-dispatched once the load finishes (see `release_loading`).
    pub pending_refresh: bool,

    // Onboarding / Config
    pub ob_url: String,
    pub ob_local_url: String,
    pub ob_local_url_expanded: bool,
    pub ob_user: String,
    pub ob_pass: String,
    pub ob_password_visible: bool,
    pub ob_auth_mode: crate::config::AuthMode,
    pub ob_oidc_issuer: String,
    pub ob_oidc_client_id: String,
    pub ob_oidc_signed_in: bool,
    pub ob_oidc_signing_in: bool,
    pub ob_default_cal: Option<String>,
    pub ob_sort_days_input: String,
    pub ob_insecure: bool,
    pub ob_tls_client_cert_path: String,
    pub ob_tls_client_key_path: String,
    /// If true, the config file exists but is invalid. We must block overwrites.
    pub config_was_corrupted: bool,
    /// False until the initial `ConfigLoaded` message has been processed.
    /// Saves are skipped before this: `ConfigLoaded` is async and can block on
    /// the keyring unlock prompt, while window events can trigger saves before
    /// it lands, which would persist the empty pre-load defaults over a real
    /// config.toml.
    pub config_loaded: bool,

    // Local Calendar Management
    pub local_cals_editing: Vec<CalendarListEntry>,
    pub remote_cals_editing: Vec<CalendarListEntry>,
    pub color_picker_active_href: Option<String>,
    pub temp_color: iced::Color,
    // Location coordinates dialog (opened from the Locations sidebar tab)
    pub location_coords_target: Option<String>,
    pub location_coords_input: String,
    // Current-location dialog (this device's position pointer)
    pub current_location_target: Option<String>,
    pub current_location_input: String,
    pub scrollable_id: iced::widget::Id,
    pub sidebar_scrollable_id: iced::widget::Id,

    // Window Resizing State
    pub resize_direction: Option<ResizeDirection>,
    pub current_window_size: iced::Size,
    /// Whether the window is currently maximized. A maximized window reports
    /// the full monitor size, which must not be persisted as the window size.
    pub is_maximized: bool,
    /// Last known normal (non-maximized) window size, kept so the persisted
    /// size survives maximize/unmaximize transitions.
    pub last_normal_size: iced::Size,
    pub resize_debounce_version: usize,

    /// Active confetti burst, spawned when the user completes a task with the
    /// per-device `celebrate_completions` setting enabled. Cleared by
    /// `Message::ConfettiTick` once the burst is over.
    pub confetti: Option<crate::gui::confetti::Confetti>,
    /// Monotonic count of confetti bursts, mixed into the burst seed.
    pub confetti_bursts: u64,
    pub ob_urgent_days_input: String,
    pub ob_urgent_prio_input: String,
    pub ob_default_priority_input: String,
    pub ob_start_grace_input: String,
    pub urgent_days: u32,
    pub urgent_prio: u8,
    pub default_priority: u8,
    pub start_grace_period_days: u32,
    pub alarm_tx: Option<mpsc::Sender<SystemEvent>>, // Send tasks to actor
    pub ringing_tasks: Vec<(TodoTask, Alarm)>,       // Stack of firing alarms

    // Snooze Custom Input
    pub snooze_custom_input: String,

    // ICS Import Dialog State
    pub ics_import_dialog_open: bool,
    pub ics_import_file_path: Option<String>,
    pub ics_import_content: Option<String>,
    pub ics_import_selected_calendar: Option<String>,
    pub ics_import_task_count: Option<usize>,

    pub confirm_delete_all_open: bool,

    // Double click tracking
    pub last_click: Option<(std::time::Instant, String)>, // Added
    pub last_title_click: Option<std::time::Instant>,

    pub pinned_actions: Vec<crate::config::TaskAction>,
    pub active_context_menu: Option<(String, bool, iced::Point)>, // (UID, is_full_menu, pt)
    /// Keyboard-selected entry in the open context menu (index into
    /// `context_menu_actions`), when navigating with Up/Down/Enter.
    pub context_menu_cursor: Option<usize>,

    // Config cache (New fields)
    // Optional selected language for the GUI. `None` => use system default.
    pub language: Option<String>,
    pub auto_reminders: bool,
    pub default_reminder_time: String,
    pub snooze_short_mins: u32,
    pub snooze_long_mins: u32,
    pub create_events_for_tasks: bool,
    pub delete_events_on_completion: bool,
    pub deleting_events: bool,

    // Settings input buffers for duration strings
    pub ob_snooze_short_input: String,
    pub ob_snooze_long_input: String,
    pub ob_auto_refresh_input: String, // Added

    // Advanced Settings Inputs
    pub show_advanced_settings: bool,
    pub ob_max_done_roots_input: String,
    pub ob_max_done_subtasks_input: String,

    pub show_priority_numbers: bool,
    pub sync_settings: bool,

    // Logging level
    pub log_level: LogLevel,

    // Force Server-Side Decorations
    pub force_ssd: bool,

    // ADDED: Auto Refresh
    pub auto_refresh_interval_mins: u32,
    pub first_day_of_week: crate::config::FirstDayOfWeek,
    pub journal_date_input: String,

    // ADDED: UI Scale (for global zooming)
    pub ui_scale: f32,

    pub undo_history: crate::journal::UndoHistory,

    pub input_history: crate::model::session::TextHistory,
    pub desc_history: crate::model::session::TextHistory,
    pub journal_history: crate::model::session::TextHistory,
    pub suggestion_cycle: Option<SuggestionCycle>,
    pub last_edited_field: u8, // 0 for main input, 1 for description
    pub editor_maximized: bool,
}

impl GuiApp {
    /// Replace the journal editor content. Setting new text resets the
    /// editor's scroll to the top, so the tracked scroll offset resets too.
    pub fn set_journal_editor_content(&mut self, content: text_editor::Content) {
        self.journal_editor_content = content;
        self.journal_editor_scroll = 0;
        self.refresh_journal_counts();
    }

    /// Recompute the journal editor's word/character counts from the current
    /// selection (when non-empty) or the whole document.
    pub fn refresh_journal_counts(&mut self) {
        let (text, is_selection) = match self.journal_editor_content.selection() {
            Some(sel) if !sel.is_empty() => (sel, true),
            _ => (self.journal_editor_content.text(), false),
        };
        self.journal_count_words = text.split_whitespace().count();
        self.journal_count_chars = text.chars().count();
        self.journal_count_is_selection = is_selection;
    }

    /// Start a confetti burst if celebrations are enabled and the task is not
    /// done yet. Call before dispatching the completion intent, so the
    /// pre-completion status decides whether this is a completion or an undo.
    pub fn maybe_celebrate(&mut self, uid: &str) {
        if !self.core_config.celebrate_completions {
            return;
        }
        if let Some(task) = self.store.get_task_ref(uid)
            && !task.status.is_done()
        {
            let uid_hash = uid.bytes().fold(0x9E37_79B9_7F4A_7C15u64, |acc, b| {
                acc.wrapping_mul(31).wrapping_add(b as u64)
            });
            self.confetti_bursts = self.confetti_bursts.wrapping_add(1);
            // Mix the uid with the burst counter so consecutive completions
            // produce completely different bursts.
            let seed = crate::gui::confetti::mix64(uid_hash)
                ^ crate::gui::confetti::mix64(self.confetti_bursts);
            self.confetti = Some(crate::gui::confetti::Confetti::new(
                self.current_window_size,
                seed,
            ));
        }
    }

    pub fn get_sidebar_len(&self) -> usize {
        match self.sidebar_mode {
            SidebarMode::Calendars => self.get_filtered_calendars().len(),
            SidebarMode::Categories => self.cached_categories.len(),
            SidebarMode::Locations => self.cached_locations.len(),
            SidebarMode::Journal => 31,
            SidebarMode::Goals => self.core_config.goals.len(),
        }
    }

    pub fn get_sidebar_action(&self, is_enter: bool) -> Option<crate::gui::message::Message> {
        let idx = self.sidebar_selection_idx;
        match self.sidebar_mode {
            SidebarMode::Calendars => self.get_filtered_calendars().get(idx).map(|c| {
                if is_enter {
                    crate::gui::message::Message::SelectCalendar(c.href.clone())
                } else {
                    crate::gui::message::Message::ToggleCalendarVisibility(
                        c.href.clone(),
                        self.hidden_calendars.contains(&c.href),
                    )
                }
            }),
            SidebarMode::Categories => self
                .cached_categories
                .get(idx)
                .map(|c| crate::gui::message::Message::CategoryToggled(c.full_key.clone())),
            SidebarMode::Locations => self
                .cached_locations
                .get(idx)
                .map(|c| crate::gui::message::Message::LocationToggled(c.full_key.clone())),
            SidebarMode::Goals => {
                let mut keys: Vec<_> = self.core_config.goals.keys().cloned().collect();
                keys.sort();
                keys.get(idx).and_then(|key| {
                    if key.starts_with('#') {
                        Some(crate::gui::message::Message::JumpToTag(
                            key.trim_start_matches('#').to_string(),
                        ))
                    } else if key.starts_with("@@") {
                        Some(crate::gui::message::Message::JumpToLocation(
                            key.trim_start_matches("@@").to_string(),
                        ))
                    } else {
                        None
                    }
                })
            }
            SidebarMode::Journal => None,
        }
    }

    /// Resolve the collection (calendar href) the journal editor should bind to
    /// for the given date: an explicitly chosen journal collection, then the
    /// active (write) collection, then the first visible journal-supporting
    /// calendar (preferring one that already has an entry for `date`), finally
    /// the local calendar. Mirrors the resolution used by the journal main pane
    /// so the editor and the highlighted collection button stay in sync.
    pub fn resolve_journal_href(&self, date: chrono::NaiveDate) -> String {
        if let Some(h) = self
            .journal_editing_href
            .as_ref()
            .or(self.active_cal_href.as_ref())
        {
            return h.clone();
        }
        let mut visible: Vec<&CalendarListEntry> = self
            .calendars
            .iter()
            .filter(|c| {
                let supports = if c.href.starts_with("local://") {
                    true
                } else {
                    c.supports_vjournal.unwrap_or(false)
                };
                supports
                    && !self.hidden_calendars.contains(&c.href)
                    && !self.disabled_calendars.contains(&c.href)
                    && !crate::storage::is_system_calendar(&c.href)
            })
            .collect();
        visible.sort_by_key(|c| {
            if self.store.get_journal_entry(&c.href, date).is_some() {
                0
            } else {
                1
            }
        });
        visible
            .first()
            .map(|c| c.href.clone())
            .unwrap_or_else(|| crate::storage::LOCAL_CALENDAR_HREF.to_string())
    }

    /// Whether a collection is present and currently visible (not hidden or
    /// disabled, not the trash/recovery pseudo-calendars).
    pub fn collection_visible(&self, href: &str) -> bool {
        self.calendars.iter().any(|c| {
            c.href == href
                && !self.hidden_calendars.contains(&c.href)
                && !self.disabled_calendars.contains(&c.href)
                && !crate::storage::is_system_calendar(&c.href)
        })
    }

    /// Hrefs of all currently visible collections. Used to scope autocomplete
    /// suggestions so hidden collections never leak their task summaries.
    pub fn visible_calendar_hrefs(&self) -> Vec<String> {
        self.calendars
            .iter()
            .filter(|c| {
                !self.hidden_calendars.contains(&c.href)
                    && !self.disabled_calendars.contains(&c.href)
                    && !crate::storage::is_system_calendar(&c.href)
            })
            .map(|c| c.href.clone())
            .collect()
    }

    pub fn sort_calendars(&mut self) {
        let order = &self.core_config.collection_order;
        let sort_by_size = self.sort_collections_by_size;
        let mut sizes = HashMap::new();
        if sort_by_size {
            for cal in &self.calendars {
                let count = self
                    .store
                    .calendars
                    .get(&cal.href)
                    .map(|m| m.len())
                    .unwrap_or(0);
                sizes.insert(cal.href.clone(), count);
            }
        }
        self.calendars.sort_by(|a, b| {
            if sort_by_size {
                let count_a = sizes.get(&a.href).unwrap_or(&0);
                let count_b = sizes.get(&b.href).unwrap_or(&0);
                crate::model::compare_calendars_with_size(
                    &a.href, &a.name, *count_a, &b.href, &b.name, *count_b, order,
                )
            } else {
                crate::model::compare_calendars(&a.href, &a.name, &b.href, &b.name, order)
            }
        });
    }

    pub fn get_filtered_calendars(&self) -> Vec<&CalendarListEntry> {
        self.calendars
            .iter()
            .filter(|c| !self.disabled_calendars.contains(&c.href))
            .filter(|c| {
                if crate::storage::is_system_calendar(&c.href) {
                    self.store
                        .calendars
                        .get(&c.href)
                        .is_some_and(|map| !map.is_empty())
                } else {
                    true
                }
            })
            .collect()
    }

    pub fn get_task_at_index(&self, idx: usize) -> Option<&TodoTask> {
        match self.tasks.get(idx) {
            Some(crate::store::TaskListItem::Task(t)) => Some(t),
            _ => None,
        }
    }

    pub fn find_task_index_by_uid(&self, uid: &str) -> Option<usize> {
        self.tasks.iter().position(|item| {
            if let crate::store::TaskListItem::Task(t) = item {
                t.uid == uid
            } else {
                false
            }
        })
    }

    pub fn get_move_targets(
        &self,
        task_calendar_href: &str,
        include_current: bool,
    ) -> Vec<&CalendarListEntry> {
        self.calendars
            .iter()
            .filter(|c| {
                (include_current || c.href != task_calendar_href)
                    && !self.disabled_calendars.contains(&c.href)
                    && !crate::storage::is_system_calendar(&c.href)
            })
            .collect()
    }

    pub fn verify_sidebar_mode(&mut self) {
        let valid = match self.sidebar_mode {
            SidebarMode::Calendars => self.show_calendars_tab,
            SidebarMode::Categories => self.show_tags_tab,
            SidebarMode::Locations => self.show_locations_tab,
            SidebarMode::Goals => self.show_goals_tab,
            SidebarMode::Journal => self.show_journal_tab,
        };
        if !valid {
            self.sidebar_mode = if self.show_calendars_tab {
                SidebarMode::Calendars
            } else if self.show_tags_tab {
                SidebarMode::Categories
            } else if self.show_locations_tab {
                SidebarMode::Locations
            } else if self.show_goals_tab {
                SidebarMode::Goals
            } else {
                SidebarMode::Journal
            };
        }
    }
}

impl Default for GuiApp {
    fn default() -> Self {
        // Randomize Location Icon
        let loc_icons = [
            icon::LOCATION,
            icon::EARTH_ASIA,
            icon::EARTH_AMERICAS,
            icon::EARTH_AFRICA,
            icon::EARTH_GENERIC,
            icon::PLANET,
            icon::GALAXY,
            icon::ISLAND,
            icon::COMPASS,
            icon::MOUNTAINS,
            icon::GLOBE,
            icon::GLOBEMODEL,
            icon::MOON,
        ];

        let mut rng = fastrand::Rng::new();

        let location_tab_icon = loc_icons[rng.usize(..loc_icons.len())];

        // Pick initial random icon for the random-jump button
        let random_icon =
            crate::gui::icon::RANDOM_ICONS[rng.usize(..crate::gui::icon::RANDOM_ICONS.len())];

        let goal_icon =
            crate::gui::icon::GOAL_ICONS[rng.usize(..crate::gui::icon::GOAL_ICONS.len())];

        let focus_icon =
            crate::gui::icon::FOCUS_ICONS[rng.usize(..crate::gui::icon::FOCUS_ICONS.len())];

        let journal_icon =
            crate::gui::icon::JOURNAL_ICONS[rng.usize(..crate::gui::icon::JOURNAL_ICONS.len())];

        let create_journal_icon = crate::gui::icon::CREATE_JOURNAL_ICONS
            [rng.usize(..crate::gui::icon::CREATE_JOURNAL_ICONS.len())];

        // Select a random theme (excluding Random itself)
        let themes: Vec<AppTheme> = AppTheme::iter()
            .filter(|&t| t != AppTheme::Random)
            .collect();
        let resolved_random_theme = if !themes.is_empty() {
            themes[rng.usize(..themes.len())]
        } else {
            AppTheme::RustyDark
        };

        let config = Config::default();
        let ctx = Arc::new(crate::context::StandardContext::new(None));
        let store = TaskStore::new(ctx.clone());
        let client = Arc::new(tokio::sync::Mutex::new(None));
        let controller = crate::controller::TaskController::new(
            Arc::new(tokio::sync::Mutex::new(store.clone())),
            client,
            ctx.clone(),
        );
        Self {
            core_config: config.clone(),
            ctx: ctx.clone(),
            state: AppState::Loading,
            store,
            controller,
            session: crate::model::SessionState::default(),
            tasks: vec![],
            calendars: vec![],
            client: None,
            tag_aliases: HashMap::new(),
            bg_tx: None,

            cached_categories: Vec::new(),
            cached_locations: Vec::new(),
            cached_journal_pages: Vec::new(),

            task_ids: HashMap::new(),

            sidebar_mode: SidebarMode::Calendars,
            active_cal_href: None,
            hidden_calendars: HashSet::new(),
            disabled_calendars: HashSet::new(),
            yanked_uid: None,
            yank_lock_active: false,
            selected_uid: None,

            active_focus: Focus::MainList,
            sidebar_selection_idx: 0,
            journal_date: chrono::Local::now().date_naive(),
            journal_editor_content: text_editor::Content::new(),
            journal_count_words: 0,
            journal_count_chars: 0,
            journal_count_is_selection: false,
            journal_editor_scroll: 0,
            journal_editing_href: None,
            journal_editing_uid: None,
            journal_title_input: String::new(),
            journal_debounce_version: 0,
            journal_title_debounce_version: 0,
            journal_initialized: false,

            hovered_tag_uid: None,

            hide_completed: false,
            hide_fully_completed_tags: true,
            hide_aliases_in_sidebar: true,
            show_inline_descriptions: true,
            sort_cutoff_days: Some(30),
            sort_standard_by_priority: false,
            paused_sort_behavior: crate::config::PausedSortBehavior::default(),
            sort_tiebreak_recent: config.sort_tiebreak_recent,
            sort_preset: crate::config::SortPreset::default(),
            date_format: crate::config::DateFormat::default(),
            calendar_system: crate::config::CalendarSystem::default(),
            ob_sort_days_input: "30".to_string(),
            current_theme: AppTheme::default(),
            resolved_random_theme,

            filter_min_duration: None,
            filter_max_duration: None,
            filter_include_unset_duration: true,

            quick_filter_term: "is:ready".to_string(),
            quick_filter_icon: "f0fa9".to_string(),
            show_quick_filter: true,
            show_calendars_tab: true,
            show_tags_tab: true,
            show_locations_tab: true,
            show_goals_tab: true,
            show_journal_tab: true,
            blur_when_unfocused: false,
            is_window_focused: true,
            cached_goals_progress: HashMap::new(),
            cached_task_goals: Vec::new(),
            sidebar_is_hidden: false,
            sort_collections_by_size: true,
            ob_quick_filter_term_input: "is:ready".to_string(),
            ob_quick_filter_icon_input: "f0fa9".to_string(),

            input_value: text_editor::Content::new(),
            description_value: text_editor::Content::new(),
            search_value: text_editor::Content::new(),
            search_debounce_version: 0,
            search_highlight_regex: None,
            editing_uid: None,
            editing_tree_uid: None,
            creating_child_of: None,
            moving_task_uid: None,
            moving_task_is_tree: false,
            move_target_idx: 0,
            child_lock_active: false,
            creating_with_desc: false,
            new_task_title: String::new(),
            expanded_tasks: HashSet::new(),
            unsynced_changes: false,
            unsynced_tooltip: String::new(),
            last_sync_failed: false,
            syncing: false,
            spinner_frame: 0,

            // Session UI defaults
            adding_session_uid: None,
            editing_session_idx: None,
            session_input: iced::widget::text_editor::Content::new(),
            show_all_sessions: HashSet::new(),

            current_placeholder: rust_i18n::t!("new_task_prompt").to_string(),
            search_placeholder: rust_i18n::t!("search_placeholder").to_string(),
            notes_placeholder: rust_i18n::t!("notes_placeholder").to_string(),

            location_tab_icon,
            random_icon,
            goal_icon,
            focus_icon,
            journal_icon,
            create_journal_icon,
            alias_input_key: String::new(),
            alias_input_values: String::new(),
            editing_alias_key: None,
            goal_input_key: String::new(),
            goal_input_type: crate::config::GoalType::Count,
            goal_input_target: String::new(),
            goal_input_amount: "1".to_string(),
            goal_input_unit: crate::config::IntervalUnit::Weeks,
            editing_goal_key: None,
            ob_trash_retention_input: "14".to_string(),
            trash_retention_days: 14,

            ob_default_duration_goal_mins_input: "60".to_string(),
            sessions_count_as_completions: false,

            loading: true,
            error_msg: None,
            info_msg: None,
            info_msg_version: 0,
            connect_form_origin: None,
            version_copied: false,
            edit_generation: 0,
            pending_refresh_generation: 0,
            pending_external_reload: false,
            pending_refresh: false,
            ob_url: String::new(),
            ob_local_url: String::new(),
            ob_local_url_expanded: false,
            ob_user: String::new(),
            ob_pass: String::new(),
            ob_password_visible: false,
            ob_auth_mode: crate::config::AuthMode::default(),
            ob_oidc_issuer: String::new(),
            ob_oidc_client_id: String::new(),
            ob_oidc_signed_in: false,
            ob_oidc_signing_in: false,
            ob_default_cal: None,
            ob_insecure: false,
            ob_tls_client_cert_path: String::new(),
            ob_tls_client_key_path: String::new(),
            config_was_corrupted: false,
            config_loaded: false,

            local_cals_editing: vec![],
            remote_cals_editing: vec![],
            color_picker_active_href: None,
            temp_color: iced::Color::WHITE,
            location_coords_target: None,
            location_coords_input: String::new(),
            current_location_target: None,
            current_location_input: String::new(),
            scrollable_id: iced::widget::Id::unique(),
            sidebar_scrollable_id: iced::widget::Id::unique(),

            resize_direction: None,
            current_window_size: iced::Size::new(1024.0, 768.0),
            is_maximized: false,
            last_normal_size: iced::Size::new(1024.0, 768.0),
            resize_debounce_version: 0,
            confetti: None,
            confetti_bursts: 0,
            ob_urgent_days_input: "1".to_string(),
            ob_urgent_prio_input: "1".to_string(),
            ob_default_priority_input: "5".to_string(),
            ob_start_grace_input: "1".to_string(),
            urgent_days: 1,
            urgent_prio: 1,
            default_priority: 5,
            start_grace_period_days: 1,
            alarm_tx: None,
            ringing_tasks: Vec::new(),
            snooze_custom_input: String::new(),

            language: None,
            auto_reminders: true,
            default_reminder_time: "08:00".to_string(),
            snooze_short_mins: 60,
            snooze_long_mins: 1440,
            create_events_for_tasks: false,
            delete_events_on_completion: false,
            strikethrough_completed: false,
            dim_future_tasks: false,
            deleting_events: false,
            ob_snooze_short_input: "1h".to_string(),
            ob_snooze_long_input: "1d".to_string(),
            ob_auto_refresh_input: "30m".to_string(),

            show_advanced_settings: false,
            ob_max_done_roots_input: "20".to_string(),
            ob_max_done_subtasks_input: "5".to_string(),
            show_priority_numbers: true,
            sync_settings: true,
            log_level: LogLevel::Info,

            force_ssd: {
                #[cfg(target_os = "windows")]
                {
                    let info = os_info::get();
                    matches!(info.os_type(), os_info::Type::Windows)
                        && info.version().to_string().starts_with("10")
                }
                #[cfg(not(target_os = "windows"))]
                {
                    false
                }
            },

            auto_refresh_interval_mins: 30,
            first_day_of_week: crate::config::FirstDayOfWeek::default(),
            journal_date_input: String::new(),

            // Default UI scale
            ui_scale: 1.0,

            pinned_actions: config.pinned_actions,
            active_context_menu: None,
            context_menu_cursor: None,

            last_click: None,
            last_title_click: None,

            ics_import_dialog_open: false,
            ics_import_file_path: None,
            ics_import_content: None,
            ics_import_selected_calendar: None,
            ics_import_task_count: None,

            confirm_delete_all_open: false,

            undo_history: crate::journal::UndoHistory::new(),

            input_history: crate::model::session::TextHistory::default(),
            desc_history: crate::model::session::TextHistory::default(),
            journal_history: crate::model::session::TextHistory::default(),
            suggestion_cycle: None,
            last_edited_field: 0,
            editor_maximized: false,
        }
    }
}
