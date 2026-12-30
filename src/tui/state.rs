// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./src/tui/state.rs
// Manages the application state for the TUI.
use crate::context::AppContext;
use crate::model::{AppIntent, CalendarListEntry, Task};
use crate::store::{FilterOptions, TaskListItem, TaskStore};
use crate::system::SystemEvent;
use crate::tui::action::SidebarMode;
use fastrand;
use ratatui::layout::{Position, Rect};
use ratatui::widgets::ListState;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use tokio::sync::mpsc; // Add import

const GOAL_ICONS: &[char] = &[
    '\u{ebf8}',
    '\u{f04fe}',
    '\u{f0a77}',
    '\u{f4de}',
    '\u{f11e}',
    '\u{f023c}',
    '\u{f140}',
    '\u{f05dd}',
    '\u{f08c9}',
    '\u{f295}',
    '\u{f1a04}',
    '\u{f029a}',
    '\u{f0873}',
    '\u{f0874}',
    '\u{f0875}',
    '\u{f0995}',
];

const JOURNAL_ICONS: &[char] = &[
    '\u{f02d}',
    '\u{ede2}',
    '\u{f14f7}',
    '\u{f05da}',
    '\u{f125f}',
    '\u{edf7}',
    '\u{ee34}',
    '\u{f06d3}',
    '\u{e7d8}',
    '\u{f040}',
    '\u{f064f}',
    '\u{f0776}',
];

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Focus {
    Sidebar,
    Main,
    /// The journal date grid (only valid while the journal tab is active).
    Calendar,
}

#[derive(PartialEq, Clone)]
pub enum InputMode {
    Normal,
    Creating,
    Searching,
    Editing,
    EditingDescription,
    EditingTree(String),
    ViewingDetails,
    Moving,
    SelectingExportSource,
    Exporting,
    Snoozing,
    RelationshipBrowsing,
    AddingSession,
    ManagingSessions,
    EditingSession(String, usize),
    JumpingToDate,
    /// Editing the GPS coordinates of a named location; carries the
    /// location's full key (e.g. "home" or "home:garden").
    EditingLocationCoords(String),
    /// Editing this device's current-location pointer (a place name or raw
    /// coordinates); no payload — the input buffer holds the value.
    EditingCurrentLocation,
    ActionMenu,
    ConfirmDeleteAll,
    Help(crate::help::HelpTab),
}

pub struct AppState {
    // Data
    pub ctx: Arc<dyn AppContext>,
    pub store: TaskStore,
    pub tasks: Vec<TaskListItem>,
    pub calendars: Vec<CalendarListEntry>,

    // UI State
    pub list_state: ListState,
    pub cal_state: ListState,
    pub active_focus: Focus,
    pub mode: InputMode,
    pub message: String,
    pub loading: bool,
    /// Monotonically incremented on every user-initiated store mutation.
    pub edit_generation: u64,
    /// Snapshot of edit_generation when an async refresh was started.
    pub pending_refresh_generation: u64,

    // Filter State
    pub sidebar_mode: SidebarMode,
    pub active_cal_href: Option<String>,
    pub hidden_calendars: HashSet<String>,
    pub disabled_calendars: HashSet<String>,
    pub local_mode_enabled: bool,
    pub selected_categories: HashSet<String>,
    pub selected_locations: HashSet<String>, // NEW
    pub match_all_categories: bool,
    pub hide_completed: bool,
    pub hide_fully_completed_tags: bool,
    pub hide_aliases_in_sidebar: bool,
    pub show_inline_descriptions: bool,
    pub strikethrough_completed: bool,
    pub dim_future_tasks: bool,
    pub show_priority_numbers: bool,
    pub sort_cutoff_days: Option<u32>,
    pub sort_standard_by_priority: bool,
    pub paused_sort_behavior: crate::config::PausedSortBehavior,
    pub sort_tiebreak_recent: bool,

    pub theme: crate::config::AppTheme,

    pub quick_filter_term: String,
    pub quick_filter_icon: String,
    pub show_quick_filter: bool,
    pub show_calendars_tab: bool,
    pub show_tags_tab: bool,
    pub show_locations_tab: bool,
    pub show_goals_tab: bool,
    pub show_journal_tab: bool,
    pub goal_icon: char,
    pub journal_icon: char,

    // Cached sidebar values (derived from the last filter result)
    pub cached_categories: Vec<crate::store::AggregateItem>,
    pub cached_locations: Vec<crate::store::AggregateItem>,
    pub cached_journal_pages: Vec<crate::store::JournalPageItem>,

    pub urgent_days: u32,
    pub urgent_prio: u8,
    pub default_priority: u8,
    pub start_grace_period_days: u32,

    // Snooze configuration
    pub snooze_short_mins: u32,
    pub snooze_long_mins: u32,

    // Input Buffers
    pub input_buffer: String,
    pub active_search_query: String, // Holds the committed search term
    pub cursor_position: usize,
    /// Set when a location prompt (coordinates or current location) rejected
    /// the input; the footer input title then shows the error in red until
    /// the user types.
    pub prompt_error: bool,
    /// This device's current-location pointer: a place name or canonical
    /// `geo:lat,lon`. Per-device, never synced.
    pub current_location: Option<String>,
    pub focused_task_uid: Option<String>,
    pub edit_scroll_offset: u16,
    pub edit_scroll_x: u16,
    pub details_scroll: u16,
    pub help_scroll_offset: u16,
    pub alarm_scroll: u16,
    pub editing_uid: Option<String>,
    pub editing_tree_uid: Option<String>,
    pub move_selection_state: ListState,
    pub move_targets: Vec<CalendarListEntry>,
    pub moving_tree: bool,
    pub moving_task_uid: Option<String>,
    pub export_source_selection_state: ListState,
    pub export_source_calendars: Vec<CalendarListEntry>,
    pub export_selection_state: ListState,
    pub export_targets: Vec<CalendarListEntry>,

    pub yanked_uid: Option<String>,
    pub yank_lock_active: bool,
    pub creating_child_of: Option<String>,
    pub creating_with_desc: bool,
    pub new_task_title: String,
    pub tag_aliases: HashMap<String, Vec<String>>,

    // Auto-complete state for the smart-input buffer (Creating/Editing only)
    pub suggestions: Option<(Range<usize>, Vec<crate::model::autocomplete::Suggestion>)>,
    pub suggestion_selection: usize,

    // Relationship browsing state
    pub relationship_items: Vec<(String, String, String)>, // (uid, display_name, rel_type)
    pub relationship_selection_state: ListState,

    // Session management state (for quick-log and session editor)
    pub session_items: Vec<(usize, String)>,
    pub session_selection_state: ListState,

    // Action menu state
    pub available_actions: Vec<crate::config::TaskAction>,
    pub action_menu_items: Vec<crate::config::TaskAction>,
    pub action_selection_state: ListState,
    pub action_filter: String,

    // Track unsynced status
    pub unsynced_changes: bool,
    pub alarm_actor_tx: Option<mpsc::Sender<SystemEvent>>,
    pub active_alarm: Option<(Task, String)>, // (Task, AlarmUID) to render popup

    // Expanded Done Groups (keys are parent UIDs; empty string for root group)
    pub expanded_done_groups: HashSet<String>,
    pub expanded_tags: HashSet<String>,
    pub expanded_locations: HashSet<String>,
    pub search_collapsed_tasks: HashSet<String>,
    pub journal_date: chrono::NaiveDate,
    pub first_day_of_week: crate::config::FirstDayOfWeek,
    pub journal_editing_uid: Option<String>,
    pub goals: HashMap<String, crate::config::Goal>,
    pub cached_goals_progress: HashMap<String, (u32, Vec<f32>)>,
    pub cached_task_goals: Vec<(String, String, crate::config::Goal, u32, Vec<f32>)>,
    pub needs_redraw: bool,

    /// Render inline images in the journal body (`show_images` in the config).
    pub show_images: bool,
    /// Inline image protocol cache (the picker is probed once at startup).
    pub image_cache: crate::tui::images::ImageCache,

    // Layout rects captured during the last draw(), so a mouse click can be
    // mapped to the pane and list row that is actually on screen.
    pub sidebar_pane_rect: Rect,
    pub main_pane_rect: Rect,
    pub sidebar_list_rect: Rect,
    pub main_list_rect: Rect,
    pub calendar_pane_rect: Rect,

    pub undo_history: crate::journal::UndoHistory,

    pub text_history: crate::model::session::TextHistory,
    pub search_highlight_regex: Option<std::rc::Rc<regex::Regex>>,
}

impl Default for AppState {
    fn default() -> Self {
        // Backwards compatible default for codepaths that still call `AppState::default()`.
        // This uses the platform default context; prefer constructing with an explicit context.
        Self::new()
    }
}

impl AppState {
    /// Creates a new AppState with the default platform context.
    pub fn new() -> Self {
        // Provide a convenient no-arg constructor that uses the platform default context.
        // Call sites that need test isolation or custom roots should call `new_with_ctx`.
        let ctx = Arc::new(crate::context::StandardContext::new(None));
        Self::new_with_ctx(ctx)
    }

    /// Creates a new AppState with an explicit AppContext.
    pub fn new_with_ctx(ctx: Arc<dyn AppContext>) -> Self {
        let mut l_state = ListState::default();
        l_state.select(Some(0));
        let mut c_state = ListState::default();
        c_state.select(Some(0));

        let config = crate::config::Config::load(ctx.as_ref()).unwrap_or_default();

        Self {
            ctx: ctx.clone(),
            store: TaskStore::new(ctx.clone()),
            tasks: vec![],
            calendars: vec![],
            list_state: l_state,
            cal_state: c_state,
            active_focus: Focus::Main,
            mode: InputMode::Normal,
            message: "Loading...".to_string(),
            loading: true,
            edit_generation: 0,
            pending_refresh_generation: 0,

            sidebar_mode: SidebarMode::Calendars,
            active_cal_href: None,
            hidden_calendars: HashSet::new(),
            disabled_calendars: HashSet::new(),
            local_mode_enabled: true,
            selected_categories: HashSet::new(),
            selected_locations: HashSet::new(), // Init
            match_all_categories: true,
            hide_completed: false,
            strikethrough_completed: false,
            dim_future_tasks: false,
            hide_fully_completed_tags: false,
            hide_aliases_in_sidebar: true,
            show_inline_descriptions: config.show_inline_descriptions,
            show_images: config.show_images,
            show_priority_numbers: true,
            quick_filter_term: "is:ready".to_string(),
            quick_filter_icon: "f0fa9".to_string(),
            show_quick_filter: true,
            show_calendars_tab: config.show_calendars_tab,
            show_tags_tab: config.show_tags_tab,
            show_locations_tab: config.show_locations_tab,
            current_location: config.current_location.clone(),
            show_goals_tab: config.show_goals_tab,
            show_journal_tab: config.show_journal_tab,
            goal_icon: GOAL_ICONS[fastrand::usize(..GOAL_ICONS.len())],
            journal_icon: JOURNAL_ICONS[fastrand::usize(..JOURNAL_ICONS.len())],
            sort_cutoff_days: Some(30),
            sort_standard_by_priority: false,
            paused_sort_behavior: crate::config::PausedSortBehavior::default(),
            sort_tiebreak_recent: config.sort_tiebreak_recent,
            theme: crate::config::AppTheme::default(),
            // Initialize sidebar caches as empty; they will be populated by refresh_filtered_view()
            cached_categories: Vec::new(),
            cached_locations: Vec::new(),
            cached_journal_pages: Vec::new(),
            urgent_days: 1,
            urgent_prio: 1,
            default_priority: 5,
            start_grace_period_days: 1,

            snooze_short_mins: 60,
            snooze_long_mins: 1440,

            input_buffer: String::new(),
            active_search_query: String::new(),
            prompt_error: false,
            cursor_position: 0,
            focused_task_uid: None,
            edit_scroll_offset: 0,
            edit_scroll_x: 0,
            details_scroll: 0,
            help_scroll_offset: 0,
            alarm_scroll: 0,
            editing_uid: None,
            editing_tree_uid: None,
            move_selection_state: ListState::default(),
            move_targets: Vec::new(),
            moving_tree: false,
            moving_task_uid: None,
            yanked_uid: None,
            yank_lock_active: false,
            creating_child_of: None,
            creating_with_desc: false,
            new_task_title: String::new(),

            tag_aliases: HashMap::new(),
            suggestions: None,
            suggestion_selection: 0,
            export_source_selection_state: ListState::default(),
            export_source_calendars: Vec::new(),
            export_selection_state: ListState::default(),
            export_targets: Vec::new(),

            relationship_items: Vec::new(),
            relationship_selection_state: ListState::default(),
            session_items: Vec::new(),
            session_selection_state: ListState::default(),

            available_actions: Vec::new(),
            action_menu_items: Vec::new(),
            action_selection_state: ListState::default(),
            action_filter: String::new(),

            unsynced_changes: false, // Default false
            alarm_actor_tx: None,
            active_alarm: None,

            // Track expanded completed groups (keys are parent UIDs, empty string for roots)
            expanded_done_groups: HashSet::new(),
            expanded_tags: HashSet::new(),
            expanded_locations: HashSet::new(),
            search_collapsed_tasks: HashSet::new(),
            journal_date: chrono::Local::now().date_naive(),
            first_day_of_week: config.first_day_of_week,
            journal_editing_uid: None,
            goals: config.goals,
            cached_goals_progress: HashMap::new(),
            cached_task_goals: Vec::new(),
            needs_redraw: false,
            image_cache: crate::tui::images::ImageCache::default(),
            sidebar_pane_rect: Rect::default(),
            main_pane_rect: Rect::default(),
            sidebar_list_rect: Rect::default(),
            main_list_rect: Rect::default(),
            calendar_pane_rect: Rect::default(),
            undo_history: crate::journal::UndoHistory::new(),
            text_history: crate::model::session::TextHistory::default(),
            search_highlight_regex: None,
        }
    }

    pub fn get_filtered_calendars(&self) -> Vec<&CalendarListEntry> {
        self.calendars
            .iter()
            .filter(|c| self.local_mode_enabled || !c.href.starts_with("local://"))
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

    pub fn sort_calendars(&mut self) {
        let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
        let order = config.collection_order.clone();
        let sort_by_size = config.sort_collections_by_size;
        let mut sizes = std::collections::HashMap::new();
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
                    &a.href, &a.name, *count_a, &b.href, &b.name, *count_b, &order,
                )
            } else {
                crate::model::compare_calendars(&a.href, &a.name, &b.href, &b.name, &order)
            }
        });
    }

    pub fn refresh_filtered_view(&mut self) {
        self.sort_calendars();

        let search_term = if self.mode == InputMode::Searching {
            &self.input_buffer
        } else {
            &self.active_search_query
        };

        let cutoff_date = if let Some(days) = self.sort_cutoff_days {
            let now = chrono::Utc::now();
            Some(now + chrono::Duration::days(days as i64))
        } else {
            None
        };

        let mut effective_hidden = self.hidden_calendars.clone();
        effective_hidden.extend(self.disabled_calendars.clone());
        if !self.local_mode_enabled {
            for href in self.store.calendars.keys() {
                if href.starts_with("local://") {
                    effective_hidden.insert(href.clone());
                }
            }
        }

        // Load config to get limits
        let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();

        // Use the store.filter() that returns a FilterResult so we can populate
        // both the task list and the sidebar caches for categories/locations.
        let filter_res = self.store.filter(FilterOptions {
            active_cal_href: None, // Logic handled by hidden_calendars
            hidden_calendars: &effective_hidden,
            calendars: &self.calendars,
            selected_categories: &self.selected_categories,
            selected_locations: &self.selected_locations,
            match_all_categories: self.match_all_categories,
            search_term,
            hide_completed_global: self.hide_completed,
            hide_fully_completed_tags: self.hide_fully_completed_tags,
            hide_aliases_in_sidebar: self.hide_aliases_in_sidebar,
            cutoff_date,
            min_duration: None,
            max_duration: None,
            include_unset_duration: true,
            urgent_days: self.urgent_days,
            urgent_prio: self.urgent_prio,
            default_priority: self.default_priority,
            start_grace_period_days: self.start_grace_period_days,
            sort_standard_by_priority: self.sort_standard_by_priority,
            sort_preset: config.sort_preset,
            paused_sort_behavior: self.paused_sort_behavior,
            sort_tiebreak_recent: self.sort_tiebreak_recent,
            default_reminder_time: config.parsed_default_reminder_time(),
            expanded_done_groups: &self.expanded_done_groups,
            expanded_tags: &self.expanded_tags,
            expanded_locations: &self.expanded_locations,
            max_done_roots: config.max_done_roots,
            max_done_subtasks: config.max_done_subtasks,
            tag_aliases: &config.tag_aliases,
            search_collapsed_tasks: &self.search_collapsed_tasks,
            focused_task_uid: self.focused_task_uid.as_deref(),
        });

        self.tasks = filter_res.items;
        self.cached_categories = filter_res.categories;
        self.cached_locations = filter_res.locations;
        self.cached_journal_pages = filter_res.journal_pages;

        let len = self.tasks.len();
        if len == 0 {
            self.list_state.select(None);
        } else {
            let current = self.list_state.selected().unwrap_or(0);
            if current >= len {
                self.list_state.select(Some(len - 1)); // Clamp
            } else {
                self.list_state.select(Some(current));
            }
        }

        let mut goals_progress = HashMap::new();
        for (key, goal) in &self.goals {
            let (prog, history) = self.store.calculate_goal_progress_and_history(key, goal, 7);
            goals_progress.insert(key.clone(), (prog, history));
        }
        self.cached_goals_progress = goals_progress;

        let mut task_goals = Vec::new();
        if config.show_task_goals_in_sidebar {
            for (href, map) in self.store.calendars.iter() {
                if self.hidden_calendars.contains(href)
                    || self.disabled_calendars.contains(href)
                    || crate::storage::is_system_calendar(href)
                {
                    continue;
                }
                for t in map.values() {
                    if !t.goal_in_goals_tab() {
                        continue;
                    }
                    if let Some(goal) = &t.goal {
                        let (progress, history) = self.store.calculate_goal_progress_and_history(
                            &format!("task:{}", t.uid),
                            goal,
                            7,
                        );
                        task_goals.push((
                            t.uid.clone(),
                            t.summary.clone(),
                            goal.clone(),
                            progress,
                            history,
                        ));
                    }
                }
            }
        }
        task_goals.sort_by(|a, b| a.1.cmp(&b.1));
        self.cached_task_goals = task_goals;

        // The sidebar shrank (e.g. a calendar was hidden); clamp the selection
        // so the highlight does not vanish past the end of the list. A cleared
        // selection (e.g. after visiting an empty tab) is re-anchored to the
        // first item so keys like Enter are never a silent no-op.
        let sidebar_len = self.get_sidebar_len();
        match self.cal_state.selected() {
            Some(current) if current >= sidebar_len => {
                self.cal_state.select(if sidebar_len == 0 {
                    None
                } else {
                    Some(sidebar_len - 1)
                });
            }
            None if sidebar_len > 0 => self.cal_state.select(Some(0)),
            _ => {}
        }

        self.search_highlight_regex = if !search_term.trim().is_empty() {
            let terms = crate::model::matcher::extract_highlight_terms(search_term);
            if terms.is_empty() {
                None
            } else {
                let pattern = format!("(?i)({})", terms.join("|"));
                regex::Regex::new(&pattern).ok().map(std::rc::Rc::new)
            }
        } else {
            None
        };
    }

    pub fn get_selected_task(&self) -> Option<&Task> {
        if self.sidebar_mode == SidebarMode::Journal && self.active_focus == Focus::Main {
            return None;
        }
        if let Some(idx) = self.list_state.selected() {
            match &self.tasks.get(idx) {
                Some(TaskListItem::Task(task)) => Some(task),
                _ => None,
            }
        } else {
            None
        }
    }

    /// Get the task at a specific index, returning None for control items
    pub fn get_task_at_index(&self, idx: usize) -> Option<&Task> {
        match &self.tasks.get(idx) {
            Some(TaskListItem::Task(task)) => Some(task),
            _ => None,
        }
    }

    /// The (selected task uid, yanked uid) pair, if both exist.
    pub fn yank_pair(&self) -> Option<(String, String)> {
        let yanked = self.yanked_uid.as_ref()?;
        let selected = self.get_selected_task()?;
        Some((selected.uid.clone(), yanked.clone()))
    }

    /// Find the index of a task by UID, ignoring control items
    pub fn find_task_index_by_uid(&self, uid: &str) -> Option<usize> {
        self.tasks.iter().position(|item| {
            if let TaskListItem::Task(task) = item {
                task.uid == uid
            } else {
                false
            }
        })
    }

    /// Handles Intents directly to keep state synced without a controller
    pub fn apply_task_intent(
        &mut self,
        intent: &AppIntent,
        config: &crate::config::Config,
    ) -> Vec<crate::journal::Action> {
        if let AppIntent::FocusTaskTree { uid } = intent {
            self.focused_task_uid = uid.clone();
            return Vec::new();
        }
        let (forward, reverse, desc, primary_uid) = self.store.apply_task_intent(intent, config);
        if !forward.is_empty() {
            self.edit_generation = self.edit_generation.wrapping_add(1);
            self.undo_history.push(crate::journal::UndoRecord {
                description: desc,
                primary_uid,
                forward: forward.clone(),
                reverse,
            });
        }
        forward
    }

    /// Get all real tasks (excluding control items)
    pub fn get_all_real_tasks(&self) -> Vec<&Task> {
        self.tasks
            .iter()
            .filter_map(|item| {
                if let TaskListItem::Task(task) = item {
                    Some(task.as_ref())
                } else {
                    None
                }
            })
            .collect()
    }

    // --- INPUT HELPERS ---
    pub fn move_cursor_left(&mut self) {
        let cursor_moved_left = self.cursor_position.saturating_sub(1);
        self.cursor_position = self.clamp_cursor(cursor_moved_left);
    }
    pub fn move_cursor_right(&mut self) {
        let cursor_moved_right = self.cursor_position.saturating_add(1);
        self.cursor_position = self.clamp_cursor(cursor_moved_right);
    }
    pub fn enter_char(&mut self, new_char: char) {
        let old = self.input_buffer.clone();
        // Safe insertion for UTF-8 strings
        let byte_index = self
            .input_buffer
            .char_indices()
            .map(|(i, _)| i)
            .nth(self.cursor_position)
            .unwrap_or(self.input_buffer.len());

        self.input_buffer.insert(byte_index, new_char);
        self.move_cursor_right();
        if old != self.input_buffer {
            self.text_history.push(old);
        }
    }
    pub fn delete_char(&mut self) {
        if self.cursor_position != 0 {
            let old = self.input_buffer.clone();
            let current_index = self.cursor_position;
            let before = self.input_buffer.chars().take(current_index - 1);
            let after = self.input_buffer.chars().skip(current_index);
            self.input_buffer = before.chain(after).collect();
            self.move_cursor_left();
            if old != self.input_buffer {
                self.text_history.push(old);
            }
        }
    }
    pub fn indent_line(&mut self, n: usize) {
        let old = self.input_buffer.clone();
        let chars: Vec<char> = self.input_buffer.chars().collect();
        let pos = self.cursor_position.min(chars.len());
        let line_start = chars[..pos]
            .iter()
            .rposition(|&c| c == '\n')
            .map(|i| i + 1)
            .unwrap_or(0);
        let byte_index = self
            .input_buffer
            .char_indices()
            .map(|(i, _)| i)
            .nth(line_start)
            .unwrap_or(self.input_buffer.len());
        for _ in 0..n {
            self.input_buffer.insert(byte_index, ' ');
        }
        self.cursor_position = pos + n;
        if old != self.input_buffer {
            self.text_history.push(old);
        }
    }
    pub fn outdent_line(&mut self, n: usize) {
        let chars: Vec<char> = self.input_buffer.chars().collect();
        let pos = self.cursor_position.min(chars.len());
        let line_start = chars[..pos]
            .iter()
            .rposition(|&c| c == '\n')
            .map(|i| i + 1)
            .unwrap_or(0);
        let leading = chars[line_start..]
            .iter()
            .take_while(|&&c| c == ' ')
            .count();
        let removed = n.min(leading);
        if removed == 0 {
            return;
        }
        let old = self.input_buffer.clone();
        let end = line_start + removed;
        self.input_buffer = chars[..line_start]
            .iter()
            .chain(chars[end..].iter())
            .collect();
        self.cursor_position = pos.saturating_sub(removed);
        self.text_history.push(old);
    }

    // --- WORD-LEVEL EDITING ---
    // UAX#29 word boundaries (unicode-segmentation), the same semantics the
    // GUI's cosmic-text word motions use, so both clients agree on where a
    // word starts and ends.

    /// Char position of the word boundary to the left of `pos`: the last word
    /// start strictly left of the cursor on the same line, or the newline
    /// before the line when the cursor is at a line start.
    fn word_left_position(&self, pos: usize) -> usize {
        use unicode_segmentation::UnicodeSegmentation;
        let total = self.input_buffer.chars().count();
        let pos = pos.min(total);
        let chars: Vec<char> = self.input_buffer.chars().collect();
        let line_start = chars[..pos]
            .iter()
            .rposition(|&c| c == '\n')
            .map(|i| i + 1)
            .unwrap_or(0);
        let col = pos - line_start;
        if col == 0 {
            return line_start.saturating_sub(1);
        }
        let line_end = chars[line_start..]
            .iter()
            .position(|&c| c == '\n')
            .map(|i| line_start + i)
            .unwrap_or(total);
        let line: String = chars[line_start..line_end].iter().collect();
        let col_bytes: usize = line.chars().take(col).map(char::len_utf8).sum();
        let start_bytes = line
            .unicode_word_indices()
            .map(|(i, _)| i)
            .rfind(|&i| i < col_bytes)
            .unwrap_or(0);
        line_start + line[..start_bytes].chars().count()
    }

    /// Char position of the word boundary to the right of `pos`: the first word
    /// end strictly right of the cursor on the same line, or the newline after
    /// the line when the cursor is at a line end.
    fn word_right_position(&self, pos: usize) -> usize {
        use unicode_segmentation::UnicodeSegmentation;
        let total = self.input_buffer.chars().count();
        let pos = pos.min(total);
        let chars: Vec<char> = self.input_buffer.chars().collect();
        let line_start = chars[..pos]
            .iter()
            .rposition(|&c| c == '\n')
            .map(|i| i + 1)
            .unwrap_or(0);
        let line_end = chars[line_start..]
            .iter()
            .position(|&c| c == '\n')
            .map(|i| line_start + i)
            .unwrap_or(total);
        let col = pos - line_start;
        if col == line_end - line_start {
            return if line_end < total {
                line_end + 1
            } else {
                total
            };
        }
        let line: String = chars[line_start..line_end].iter().collect();
        let col_bytes: usize = line.chars().take(col).map(char::len_utf8).sum();
        let end_bytes = line
            .unicode_word_indices()
            .map(|(i, w)| i + w.len())
            .find(|&e| e > col_bytes)
            .unwrap_or(line.len());
        line_start + line[..end_bytes].chars().count()
    }

    pub fn move_cursor_word_left(&mut self) {
        self.cursor_position = self.word_left_position(self.cursor_position);
    }
    pub fn move_cursor_word_right(&mut self) {
        self.cursor_position = self.word_right_position(self.cursor_position);
    }
    pub fn delete_word_backward(&mut self) {
        let start = self.word_left_position(self.cursor_position);
        if start < self.cursor_position {
            let old = self.input_buffer.clone();
            let chars: Vec<char> = self.input_buffer.chars().collect();
            self.input_buffer = chars[..start]
                .iter()
                .chain(chars[self.cursor_position..].iter())
                .collect();
            self.cursor_position = start;
            if old != self.input_buffer {
                self.text_history.push(old);
            }
        }
    }
    pub fn delete_word_forward(&mut self) {
        let end = self.word_right_position(self.cursor_position);
        if end > self.cursor_position {
            let old = self.input_buffer.clone();
            let chars: Vec<char> = self.input_buffer.chars().collect();
            self.input_buffer = chars[..self.cursor_position]
                .iter()
                .chain(chars[end..].iter())
                .collect();
            if old != self.input_buffer {
                self.text_history.push(old);
            }
        }
    }
    pub fn reset_input(&mut self) {
        self.input_buffer.clear();
        self.cursor_position = 0;
        self.text_history.clear();
    }
    fn clamp_cursor(&self, new_cursor_pos: usize) -> usize {
        new_cursor_pos.clamp(0, self.input_buffer.chars().count())
    }

    // --- AUTO-COMPLETE ---

    /// Recompute suggestions for the current buffer and cursor. Suggestions
    /// are offered while creating or editing a task (full syntax) and while
    /// searching (search operators only); any stale popup state is cleared
    /// in every other mode.
    pub fn refresh_suggestions(&mut self) {
        if !matches!(
            self.mode,
            InputMode::Creating | InputMode::Editing | InputMode::Searching
        ) {
            if self.suggestions.is_some() {
                self.dismiss_suggestions();
            }
            return;
        }
        // cursor_position is a char count; convert to a byte offset before
        // slicing so multibyte text can't panic.
        let cursor_byte = self
            .input_buffer
            .char_indices()
            .map(|(i, _)| i)
            .nth(self.cursor_position)
            .unwrap_or(self.input_buffer.len());
        let result = if self.mode == InputMode::Searching {
            crate::model::autocomplete::suggest_search(
                &self.input_buffer,
                cursor_byte,
                &self.store,
                &self.tag_aliases,
                &self.calendars,
                &self.visible_calendar_hrefs(),
            )
        } else {
            crate::model::autocomplete::suggest(
                &self.input_buffer,
                cursor_byte,
                &self.store,
                &self.tag_aliases,
                &self.calendars,
                &self.visible_calendar_hrefs(),
            )
        };
        let range_changed = match (&self.suggestions, &result) {
            (Some((r, _)), Some((nr, _))) => r != nr,
            (None, Some(_)) | (Some(_), None) => true,
            (None, None) => false,
        };
        if range_changed {
            self.suggestion_selection = 0;
        }
        if let Some((_, items)) = &result
            && self.suggestion_selection >= items.len()
        {
            self.suggestion_selection = items.len().saturating_sub(1);
        }
        self.suggestions = result;
    }

    /// Dismiss the open suggestion popup without touching the buffer.
    pub fn dismiss_suggestions(&mut self) {
        self.suggestions = None;
        self.suggestion_selection = 0;
    }

    /// Move the highlighted suggestion up or down, wrapping around.
    pub fn move_suggestion_cursor(&mut self, up: bool) {
        if let Some((_, items)) = &self.suggestions
            && !items.is_empty()
        {
            self.suggestion_selection = if up {
                (self.suggestion_selection + items.len() - 1) % items.len()
            } else {
                (self.suggestion_selection + 1) % items.len()
            };
        }
    }

    /// Replace the current token with the highlighted suggestion and move the
    /// cursor past it. Pushes the previous buffer onto the undo history.
    pub fn apply_suggestion(&mut self) -> bool {
        let Some((range, items)) = self.suggestions.take() else {
            return false;
        };
        let Some(suggestion) = items.get(self.suggestion_selection) else {
            self.suggestions = Some((range, items));
            return false;
        };
        let old = self.input_buffer.clone();
        // Range is not Copy in this toolchain, so capture what we need before
        // moving it into replace_range.
        let range_start = range.start;
        let at_end = range.end == old.len();
        let mut buffer = old.clone();
        buffer.replace_range(range, &suggestion.replacement);
        let mut cursor_chars =
            old[..range_start].chars().count() + suggestion.replacement.chars().count();
        // Append a space when completing at the end of the buffer so the next
        // typed character starts a new token (matches the GUI).
        if at_end {
            buffer.push(' ');
            cursor_chars += 1;
        }
        self.input_buffer = buffer;
        self.cursor_position = cursor_chars;
        self.text_history.push(old);
        self.refresh_suggestions();
        true
    }

    /// Hrefs of the collections currently visible in the main view: hidden and
    /// disabled collections are excluded, local collections only show up in
    /// local mode, and system calendars (trash/recovery) never qualify. Used
    /// to scope autocomplete suggestions to what the user can actually see.
    pub fn visible_calendar_hrefs(&self) -> Vec<String> {
        let mut effective_hidden = self.hidden_calendars.clone();
        effective_hidden.extend(self.disabled_calendars.iter().cloned());
        if !self.local_mode_enabled {
            for href in self.store.calendars.keys() {
                if href.starts_with("local://") {
                    effective_hidden.insert(href.clone());
                }
            }
        }
        self.calendars
            .iter()
            .filter(|c| {
                !effective_hidden.contains(&c.href) && !crate::storage::is_system_calendar(&c.href)
            })
            .map(|c| c.href.clone())
            .collect()
    }

    /// Journal-capable calendars that are currently visible (not hidden,
    /// disabled, or reserved for trash/recovery).
    pub fn visible_journal_calendars(&self) -> Vec<&CalendarListEntry> {
        self.calendars
            .iter()
            .filter(|c| {
                let supports = if c.href.starts_with("local://") {
                    true
                } else {
                    c.supports_vjournal.unwrap_or(false)
                };
                !self.hidden_calendars.contains(&c.href)
                    && !self.disabled_calendars.contains(&c.href)
                    && !crate::storage::is_system_calendar(&c.href)
                    && supports
            })
            .collect()
    }

    /// Cycle the active journal calendar to the next (forward) or previous
    /// visible one, wrapping around at the ends.
    pub fn cycle_journal_calendar(&mut self, forward: bool) {
        let visible = self.visible_journal_calendars();
        if visible.is_empty() {
            return;
        }
        let current_idx = visible
            .iter()
            .position(|c| Some(&c.href) == self.active_cal_href.as_ref())
            .unwrap_or(0);
        let next_idx = if forward {
            (current_idx + 1) % visible.len()
        } else if current_idx == 0 {
            visible.len() - 1
        } else {
            current_idx - 1
        };
        self.active_cal_href = Some(visible[next_idx].href.clone());
        self.journal_editing_uid = None;
        self.refresh_filtered_view();
    }

    /// Calendars a task currently in `current_href` can be moved to. When
    /// `include_current` is set, the current calendar is offered as well (moving
    /// a whole tree back to its own calendar is allowed).
    pub fn move_targets_for(
        &self,
        current_href: &str,
        include_current: bool,
    ) -> Vec<CalendarListEntry> {
        self.calendars
            .iter()
            .filter(|c| {
                (include_current || c.href != current_href)
                    && !self.disabled_calendars.contains(&c.href)
                    && !crate::storage::is_system_calendar(&c.href)
            })
            .cloned()
            .collect()
    }

    /// Toggles `key` in the expanded-tags set, refreshes the view, and
    /// persists the change to the config.
    pub fn toggle_expanded_tag(&mut self, key: String) {
        if !self.expanded_tags.remove(&key) {
            self.expanded_tags.insert(key);
        }
        self.refresh_filtered_view();
        if let Ok(mut cfg) = crate::config::Config::load(self.ctx.as_ref()) {
            cfg.expanded_tags = self.expanded_tags.iter().cloned().collect();
            let _ = cfg.save(self.ctx.as_ref());
        }
    }

    // --- HELPER FOR SIDEBAR LENGTH ---
    fn get_sidebar_len(&self) -> usize {
        match self.sidebar_mode {
            SidebarMode::Calendars => self.get_filtered_calendars().len(),
            SidebarMode::Categories => self.cached_categories.len(),
            SidebarMode::Locations => self.cached_locations.len(),
            SidebarMode::Journal => self.cached_journal_pages.len(),
            SidebarMode::Goals => self.goals.len() + self.cached_task_goals.len(),
        }
    }

    // --- NAVIGATION ---
    pub fn next(&mut self) {
        match self.active_focus {
            Focus::Calendar => {
                // Only reachable in journal mode: step forward a week.
                self.journal_date += chrono::Duration::days(7);
                self.journal_editing_uid = None;
                self.refresh_filtered_view();
            }
            Focus::Main => {
                if self.sidebar_mode == SidebarMode::Journal {
                    self.details_scroll = self.details_scroll.saturating_add(1);
                    return;
                }
                if self.tasks.is_empty() {
                    return;
                }
                let i = match self.list_state.selected() {
                    Some(i) => {
                        if i >= self.tasks.len() - 1 {
                            0
                        } else {
                            i + 1
                        }
                    }
                    None => 0,
                };
                self.list_state.select(Some(i));
                self.details_scroll = 0;
            }
            Focus::Sidebar => {
                let len = self.get_sidebar_len();
                if len == 0 {
                    return;
                }
                let i = match self.cal_state.selected() {
                    Some(i) => {
                        if i >= len - 1 {
                            0
                        } else {
                            i + 1
                        }
                    }
                    None => 0,
                };
                self.cal_state.select(Some(i));

                if self.sidebar_mode == SidebarMode::Journal
                    && let Some(page) = self.cached_journal_pages.get(i)
                    && page.is_task
                {
                    self.journal_editing_uid = Some(page.key.clone());
                    if let Some(task) = self.store.get_task_ref(&page.key) {
                        self.active_cal_href = Some(task.calendar_href.clone());
                    }
                }
            }
        }
    }
    pub fn previous(&mut self) {
        match self.active_focus {
            Focus::Calendar => {
                // Only reachable in journal mode: step back a week.
                self.journal_date -= chrono::Duration::days(7);
                self.journal_editing_uid = None;
                self.refresh_filtered_view();
            }
            Focus::Main => {
                if self.sidebar_mode == SidebarMode::Journal {
                    self.details_scroll = self.details_scroll.saturating_sub(1);
                    return;
                }
                if self.tasks.is_empty() {
                    return;
                }
                let i = match self.list_state.selected() {
                    Some(i) => {
                        if i == 0 {
                            self.tasks.len() - 1
                        } else {
                            i - 1
                        }
                    }
                    None => 0,
                };
                self.list_state.select(Some(i));
                self.details_scroll = 0;
            }
            Focus::Sidebar => {
                let len = self.get_sidebar_len();
                if len == 0 {
                    return;
                }
                let i = match self.cal_state.selected() {
                    Some(i) => {
                        if i == 0 {
                            len - 1
                        } else {
                            i - 1
                        }
                    }
                    None => 0,
                };
                self.cal_state.select(Some(i));

                if self.sidebar_mode == SidebarMode::Journal
                    && let Some(page) = self.cached_journal_pages.get(i)
                    && page.is_task
                {
                    self.journal_editing_uid = Some(page.key.clone());
                    if let Some(task) = self.store.get_task_ref(&page.key) {
                        self.active_cal_href = Some(task.calendar_href.clone());
                    }
                }
            }
        }
    }
    pub fn jump_forward(&mut self, step: usize) {
        match self.active_focus {
            Focus::Calendar => {
                // Only reachable in journal mode: step forward several weeks.
                self.journal_date += chrono::Duration::days((7 * step) as i64);
                self.journal_editing_uid = None;
                self.refresh_filtered_view();
            }
            Focus::Main => {
                // In journal mode the main pane *is* the body text: paging must
                // scroll it. Resetting details_scroll here jumps to the top.
                if self.sidebar_mode == SidebarMode::Journal {
                    self.details_scroll = self.details_scroll.saturating_add(step as u16);
                    return;
                }
                if !self.tasks.is_empty() {
                    let current = self.list_state.selected().unwrap_or(0);
                    self.list_state
                        .select(Some((current + step).min(self.tasks.len() - 1)));
                    self.details_scroll = 0;
                }
            }
            Focus::Sidebar => {
                let len = self.get_sidebar_len();
                if len > 0 {
                    let current = self.cal_state.selected().unwrap_or(0);
                    let i = (current + step).min(len - 1);
                    self.cal_state.select(Some(i));

                    if self.sidebar_mode == SidebarMode::Journal
                        && let Some(page) = self.cached_journal_pages.get(i)
                        && page.is_task
                    {
                        let uid = page.key.clone();
                        self.journal_editing_uid = Some(uid.clone());
                        if let Some(task) = self.store.get_task_ref(&uid) {
                            self.active_cal_href = Some(task.calendar_href.clone());
                        }
                    }
                }
            }
        }
    }
    pub fn jump_backward(&mut self, step: usize) {
        match self.active_focus {
            Focus::Calendar => {
                // Only reachable in journal mode: step back several weeks.
                self.journal_date -= chrono::Duration::days((7 * step) as i64);
                self.journal_editing_uid = None;
                self.refresh_filtered_view();
            }
            Focus::Main => {
                // Journal mode: paging scrolls the body, see jump_forward.
                if self.sidebar_mode == SidebarMode::Journal {
                    self.details_scroll = self.details_scroll.saturating_sub(step as u16);
                    return;
                }
                if !self.tasks.is_empty() {
                    let current = self.list_state.selected().unwrap_or(0);
                    self.list_state.select(Some(current.saturating_sub(step)));
                    self.details_scroll = 0;
                }
            }
            Focus::Sidebar => {
                let len = self.get_sidebar_len();
                if len > 0 {
                    let current = self.cal_state.selected().unwrap_or(0);
                    let i = current.saturating_sub(step).min(len - 1);
                    self.cal_state.select(Some(i));

                    if self.sidebar_mode == SidebarMode::Journal
                        && let Some(page) = self.cached_journal_pages.get(i)
                        && page.is_task
                    {
                        let uid = page.key.clone();
                        self.journal_editing_uid = Some(uid.clone());
                        if let Some(task) = self.store.get_task_ref(&uid) {
                            self.active_cal_href = Some(task.calendar_href.clone());
                        }
                    }
                }
            }
        }
    }
    /// Jumps the selection to the first row of the focused list (Home).
    pub fn jump_to_start(&mut self) {
        self.jump_to_list_edge(false);
    }

    /// Jumps the selection to the last row of the focused list (End).
    pub fn jump_to_end(&mut self) {
        self.jump_to_list_edge(true);
    }

    /// Shared implementation of `jump_to_start`/`jump_to_end`, mirroring
    /// `next`/`previous`: the main list, the sidebar list, or — in journal
    /// mode — the scrolled panes.
    fn jump_to_list_edge(&mut self, to_end: bool) {
        match self.active_focus {
            Focus::Calendar => {
                // The calendar pane steps by weeks, not rows: no edge to jump
                // to.
            }
            Focus::Main => {
                if self.sidebar_mode == SidebarMode::Journal {
                    // The main pane is the journal body: Home scrolls it to
                    // the top. End has no target here because the body height
                    // is only known at render time.
                    if !to_end {
                        self.details_scroll = 0;
                    }
                    return;
                }
                if self.tasks.is_empty() {
                    return;
                }
                let i = if to_end { self.tasks.len() - 1 } else { 0 };
                self.list_state.select(Some(i));
                self.details_scroll = 0;
            }
            Focus::Sidebar => {
                let len = self.get_sidebar_len();
                if len == 0 {
                    return;
                }
                let i = if to_end { len - 1 } else { 0 };
                self.cal_state.select(Some(i));

                if self.sidebar_mode == SidebarMode::Journal
                    && let Some(page) = self.cached_journal_pages.get(i)
                    && page.is_task
                {
                    let uid = page.key.clone();
                    self.journal_editing_uid = Some(uid.clone());
                    if let Some(task) = self.store.get_task_ref(&uid) {
                        self.active_cal_href = Some(task.calendar_href.clone());
                    }
                }
            }
        }
    }

    /// Cycles focus between panes. In journal mode the sidebar column is split
    /// into two panes (calendar and page list), so Tab walks
    /// Calendar -> Sidebar -> Main -> Calendar (or the reverse). In the other
    /// tabs it simply toggles Main <-> Sidebar.
    pub fn cycle_focus(&mut self, forward: bool) {
        let journal = self.sidebar_mode == SidebarMode::Journal;
        self.active_focus = match (self.active_focus, forward) {
            (Focus::Main, true) if journal => Focus::Calendar,
            (Focus::Main, _) => Focus::Sidebar,
            (Focus::Sidebar, true) => Focus::Main,
            (Focus::Sidebar, false) if journal => Focus::Calendar,
            (Focus::Sidebar, false) => Focus::Main,
            (Focus::Calendar, true) => Focus::Sidebar,
            (Focus::Calendar, false) => Focus::Main,
        }
    }

    /// Resets `Focus::Calendar` to `Focus::Sidebar` when the journal tab is no
    /// longer active, since the calendar pane only exists there.
    pub fn normalize_focus(&mut self) {
        if self.active_focus == Focus::Calendar && self.sidebar_mode != SidebarMode::Journal {
            self.active_focus = Focus::Sidebar;
        }
    }

    /// Handles a left mouse click at `(x, y)` in terminal coordinates.
    ///
    /// Clicking a pane moves focus to it (the mouse equivalent of `Tab`).
    /// Clicking a row in a list also selects that row. The layout rects are
    /// read from the last `draw()`, so the mapping always matches the screen.
    pub fn handle_mouse_click(&mut self, x: u16, y: u16) {
        let point = Position { x, y };

        if self.sidebar_mode == SidebarMode::Journal && self.calendar_pane_rect.contains(point) {
            self.active_focus = Focus::Calendar;
        } else if self.sidebar_pane_rect.contains(point) {
            self.active_focus = Focus::Sidebar;
            if self.sidebar_list_rect.contains(point) {
                self.select_sidebar_row_at(y);
            }
        } else if self.main_pane_rect.contains(point) {
            self.active_focus = Focus::Main;
            // With inline descriptions enabled, task rows are multi-line, so a
            // row index cannot be derived from the y coordinate; only focus.
            if self.main_list_rect.contains(point) && !self.show_inline_descriptions {
                self.select_main_row_at(y);
            }
        }
    }

    /// Handles a mouse scroll-wheel event.
    ///
    /// Modal popups (help, details, description editor, reminder) scroll
    /// their own content while open; otherwise the wheel moves the list
    /// selection. The reminder popup is checked first because it can be up
    /// in any mode (e.g. Snoozing) and covers the list.
    pub fn handle_mouse_scroll(&mut self, down: bool) {
        if self.active_alarm.is_some() {
            self.alarm_scroll = if down {
                self.alarm_scroll.saturating_add(1)
            } else {
                self.alarm_scroll.saturating_sub(1)
            };
            return;
        }
        match self.mode {
            InputMode::Help(_) => {
                self.help_scroll_offset = if down {
                    self.help_scroll_offset.saturating_add(1)
                } else {
                    self.help_scroll_offset.saturating_sub(1)
                };
            }
            InputMode::ViewingDetails => {
                self.details_scroll = if down {
                    self.details_scroll.saturating_add(1)
                } else {
                    self.details_scroll.saturating_sub(1)
                };
            }
            InputMode::EditingDescription | InputMode::EditingTree(_) => {
                self.edit_scroll_offset = if down {
                    self.edit_scroll_offset.saturating_add(1)
                } else {
                    self.edit_scroll_offset.saturating_sub(1)
                };
            }
            _ => {
                if down {
                    self.next();
                } else {
                    self.previous();
                }
            }
        }
    }

    /// Selects the sidebar row rendered on the line `y` (within
    /// `sidebar_list_rect`), mirroring the side effects of keyboard navigation.
    fn select_sidebar_row_at(&mut self, y: u16) {
        let row = self
            .cal_state
            .offset()
            .saturating_add((y.saturating_sub(self.sidebar_list_rect.y)) as usize);
        if row < self.get_sidebar_len() {
            self.cal_state.select(Some(row));

            if self.sidebar_mode == SidebarMode::Journal
                && let Some(page) = self.cached_journal_pages.get(row)
                && page.is_task
            {
                self.journal_editing_uid = Some(page.key.clone());
                if let Some(task) = self.store.get_task_ref(&page.key) {
                    self.active_cal_href = Some(task.calendar_href.clone());
                }
            }
        }
    }

    /// Selects the main-list row rendered on the line `y` (within
    /// `main_list_rect`).
    fn select_main_row_at(&mut self, y: u16) {
        let row = self
            .list_state
            .offset()
            .saturating_add((y.saturating_sub(self.main_list_rect.y)) as usize);
        if row < self.tasks.len() {
            self.list_state.select(Some(row));
            self.details_scroll = 0;
        }
    }

    /// Steps `selection` to the next (forward) or previous index among `len`
    /// items, wrapping around at the ends. No-op when the list is empty.
    fn step_selection(selection: &mut ListState, len: usize, forward: bool) {
        if len == 0 {
            return;
        }
        let i = match selection.selected() {
            Some(i) if forward => {
                if i >= len - 1 {
                    0
                } else {
                    i + 1
                }
            }
            Some(i) => {
                if i == 0 {
                    len - 1
                } else {
                    i - 1
                }
            }
            None => 0,
        };
        selection.select(Some(i));
    }

    pub fn next_move_target(&mut self) {
        Self::step_selection(
            &mut self.move_selection_state,
            self.move_targets.len(),
            true,
        );
    }

    pub fn previous_move_target(&mut self) {
        Self::step_selection(
            &mut self.move_selection_state,
            self.move_targets.len(),
            false,
        );
    }
    pub fn next_export_source(&mut self) {
        Self::step_selection(
            &mut self.export_source_selection_state,
            self.export_source_calendars.len(),
            true,
        );
    }

    pub fn previous_export_source(&mut self) {
        Self::step_selection(
            &mut self.export_source_selection_state,
            self.export_source_calendars.len(),
            false,
        );
    }

    pub fn next_export_target(&mut self) {
        Self::step_selection(
            &mut self.export_selection_state,
            self.export_targets.len(),
            true,
        );
    }

    pub fn previous_export_target(&mut self) {
        Self::step_selection(
            &mut self.export_selection_state,
            self.export_targets.len(),
            false,
        );
    }

    pub fn next_session(&mut self) {
        Self::step_selection(
            &mut self.session_selection_state,
            self.session_items.len(),
            true,
        );
    }

    pub fn previous_session(&mut self) {
        Self::step_selection(
            &mut self.session_selection_state,
            self.session_items.len(),
            false,
        );
    }

    pub fn next_relationship(&mut self) {
        Self::step_selection(
            &mut self.relationship_selection_state,
            self.relationship_items.len(),
            true,
        );
    }

    pub fn previous_relationship(&mut self) {
        Self::step_selection(
            &mut self.relationship_selection_state,
            self.relationship_items.len(),
            false,
        );
    }

    /// Sets journal_editing_uid to the journal entry UID for the current journal_date,
    /// if such an entry exists. This should be called after changing journal_date
    /// to ensure the current page is properly highlighted in the sidebar.
    pub fn update_journal_editing_uid(&mut self) {
        let href = self.active_cal_href.clone().unwrap_or_else(|| {
            self.calendars
                .first()
                .map(|c| c.href.clone())
                .unwrap_or_default()
        });
        if let Some(entry) = self.store.get_journal_entry(&href, self.journal_date) {
            self.journal_editing_uid = Some(entry.uid.clone());
        }
    }

    /// The uid of the journal entry currently in view: the one being edited, or
    /// the entry of the active calendar's journal date if none is being edited.
    pub fn journal_target_uid(&self) -> Option<String> {
        if let Some(uid) = &self.journal_editing_uid {
            return Some(uid.clone());
        }
        let target_href = self
            .active_cal_href
            .clone()
            .unwrap_or_else(|| crate::storage::LOCAL_CALENDAR_HREF.to_string());
        self.store
            .get_journal_entry(&target_href, self.journal_date)
            .map(|t| t.uid.clone())
    }

    pub fn verify_sidebar_mode(&mut self) {
        use crate::tui::action::SidebarMode;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn dummy_task() -> Task {
        Task::new("test", &HashMap::new(), None)
    }

    #[test]
    fn test_navigation_next_wraps() {
        let mut state = AppState::new();
        // Add 3 dummy tasks
        state.tasks = vec![
            TaskListItem::Task(Box::new(dummy_task())),
            TaskListItem::Task(Box::new(dummy_task())),
            TaskListItem::Task(Box::new(dummy_task())),
        ];

        // Start at 0
        state.list_state.select(Some(0));

        state.next(); // 1
        assert_eq!(state.list_state.selected(), Some(1));

        state.next(); // 2
        assert_eq!(state.list_state.selected(), Some(2));

        state.next(); // Wrap to 0
        assert_eq!(state.list_state.selected(), Some(0));
    }

    #[test]
    fn test_navigation_previous_wraps() {
        let mut state = AppState::new();
        state.tasks = vec![
            TaskListItem::Task(Box::new(dummy_task())),
            TaskListItem::Task(Box::new(dummy_task())),
            TaskListItem::Task(Box::new(dummy_task())),
        ];

        state.list_state.select(Some(0));

        state.previous(); // Wrap to last (2)
        assert_eq!(state.list_state.selected(), Some(2));

        state.previous(); // 1
        assert_eq!(state.list_state.selected(), Some(1));
    }

    #[test]
    fn test_jump_to_list_edges() {
        let mut state = AppState::new();
        state.tasks = vec![
            TaskListItem::Task(Box::new(dummy_task())),
            TaskListItem::Task(Box::new(dummy_task())),
            TaskListItem::Task(Box::new(dummy_task())),
        ];

        state.list_state.select(Some(1));
        state.details_scroll = 5;

        state.jump_to_end();
        assert_eq!(state.list_state.selected(), Some(2));
        assert_eq!(state.details_scroll, 0);

        state.jump_to_start();
        assert_eq!(state.list_state.selected(), Some(0));

        // Empty list: no panic, selection untouched.
        state.tasks = vec![];
        state.jump_to_end();
        state.jump_to_start();
        assert_eq!(state.list_state.selected(), Some(0));
    }

    #[test]
    fn test_navigation_empty_list_safety() {
        let mut state = AppState::new();
        state.tasks = vec![]; // Empty

        // Should not panic
        state.next();
        state.previous();

        // Selection should stay None or safe default, but definitely no panic
    }

    #[test]
    fn test_mouse_scroll_moves_selection_without_popup() {
        let mut state = AppState::new();
        state.tasks = vec![
            TaskListItem::Task(Box::new(dummy_task())),
            TaskListItem::Task(Box::new(dummy_task())),
        ];
        state.list_state.select(Some(0));

        state.handle_mouse_scroll(true); // 1
        assert_eq!(state.list_state.selected(), Some(1));
        state.handle_mouse_scroll(false); // 0
        assert_eq!(state.list_state.selected(), Some(0));
    }

    #[test]
    fn test_mouse_scroll_scrolls_alarm_popup_not_list() {
        let mut state = AppState::new();
        state.tasks = vec![
            TaskListItem::Task(Box::new(dummy_task())),
            TaskListItem::Task(Box::new(dummy_task())),
        ];
        state.list_state.select(Some(0));
        state.active_alarm = Some((dummy_task(), "alarm-1".to_string()));

        state.handle_mouse_scroll(true);
        state.handle_mouse_scroll(true);
        assert_eq!(state.alarm_scroll, 2);
        // The list selection must not move while the popup is open.
        assert_eq!(state.list_state.selected(), Some(0));

        state.handle_mouse_scroll(false);
        assert_eq!(state.alarm_scroll, 1);

        state.active_alarm = None;
        state.handle_mouse_scroll(false); // Back to list navigation (wraps)
        assert_eq!(state.list_state.selected(), Some(1));
    }

    #[test]
    fn test_cursor_clamping() {
        let mut state = AppState::new();
        state.input_buffer = "abc".to_string(); // len 3
        state.cursor_position = 0;

        state.move_cursor_right(); // 1
        state.move_cursor_right(); // 2
        state.move_cursor_right(); // 3 (after 'c')
        state.move_cursor_right(); // Should stay 3

        assert_eq!(state.cursor_position, 3);

        state.move_cursor_left(); // 2
        state.move_cursor_left(); // 1
        state.move_cursor_left(); // 0
        state.move_cursor_left(); // Should stay 0

        assert_eq!(state.cursor_position, 0);
    }

    #[test]
    fn test_word_left_position() {
        let mut state = AppState::new();
        state.input_buffer = "water the garden".to_string();

        // Words (byte starts): "water"(0) "the"(6) "garden"(10). Spaces are not
        // words, so the cursor jumps word-start to word-start: 10 -> 6 -> 0.
        assert_eq!(state.word_left_position(16), 10); // end -> before "garden"
        assert_eq!(state.word_left_position(8), 6); // inside "the" -> before "the"
        assert_eq!(state.word_left_position(6), 0); // before "the" -> start (no word-start in between)
        assert_eq!(state.word_left_position(5), 0); // after "water" -> start
        assert_eq!(state.word_left_position(0), 0); // start -> no-op
    }

    #[test]
    fn test_word_right_position() {
        let mut state = AppState::new();
        state.input_buffer = "water the garden".to_string();

        // Words (byte ends): "water"(5) "the"(9) "garden"(16). The cursor jumps
        // word-end to word-end: 5 -> 9 -> 16.
        assert_eq!(state.word_right_position(0), 5); // start -> after "water"
        assert_eq!(state.word_right_position(5), 9); // after "water" -> after "the"
        assert_eq!(state.word_right_position(6), 9); // before "the" -> after "the"
        assert_eq!(state.word_right_position(9), 16); // after "the" -> end
        assert_eq!(state.word_right_position(10), 16); // before "garden" -> end
        assert_eq!(state.word_right_position(16), 16); // end -> no-op
    }

    #[test]
    fn test_word_positions_cross_lines() {
        let mut state = AppState::new();
        state.input_buffer = "abc\ndef".to_string();

        // At the start of line 2 / end of line 1 the boundary is the newline,
        // so a word delete from there merges the lines.
        assert_eq!(state.word_left_position(4), 3); // start of line 2 -> the newline
        assert_eq!(state.word_right_position(3), 4); // end of line 1 -> start of line 2
        assert_eq!(state.word_left_position(0), 0); // buffer start -> no-op
        assert_eq!(state.word_right_position(7), 7); // buffer end -> no-op
    }

    #[test]
    fn test_word_positions_multibyte() {
        let mut state = AppState::new();
        // "café" (4 chars, 5 bytes) + space + "thé" (3 chars, 4 bytes) = 8 chars, 10 bytes
        state.input_buffer = "café thé".to_string();

        assert_eq!(state.word_left_position(8), 5); // end -> before "thé" (after the space)
        assert_eq!(state.word_left_position(4), 0); // inside "café" -> start
        assert_eq!(state.word_right_position(0), 4); // start -> after "café"
        assert_eq!(state.word_right_position(5), 8); // after the space -> end
    }

    #[test]
    fn test_delete_word_backward() {
        let mut state = AppState::new();
        state.input_buffer = "water the garden".to_string();
        state.cursor_position = 16;

        state.delete_word_backward();
        assert_eq!(state.input_buffer, "water the "); // deleted "garden"
        assert_eq!(state.cursor_position, 10);

        state.delete_word_backward();
        assert_eq!(state.input_buffer, "water "); // deleted "the " (word + trailing space)
        assert_eq!(state.cursor_position, 6);

        state.delete_word_backward();
        assert_eq!(state.input_buffer, ""); // deleted "water "
        assert_eq!(state.cursor_position, 0);

        // Each word delete is a single undo step
        let restored = state.text_history.pop_undo(state.input_buffer.clone());
        assert_eq!(restored, Some("water ".to_string()));

        // At position 0 the delete is a no-op
        state.input_buffer.clear();
        state.cursor_position = 0;
        state.delete_word_backward();
        assert_eq!(state.input_buffer, "");
    }

    #[test]
    fn test_delete_word_forward() {
        let mut state = AppState::new();
        state.input_buffer = "water the garden".to_string();
        state.cursor_position = 0;

        state.delete_word_forward();
        assert_eq!(state.input_buffer, " the garden"); // deleted "water"
        assert_eq!(state.cursor_position, 0);

        state.delete_word_forward();
        assert_eq!(state.input_buffer, " garden"); // deleted " the" (space + "the"); the second space remains
        assert_eq!(state.cursor_position, 0);

        state.delete_word_forward();
        assert_eq!(state.input_buffer, ""); // deleted " garden"
        assert_eq!(state.cursor_position, 0);

        // At the end of the buffer the delete is a no-op
        state.input_buffer.clear();
        state.cursor_position = 0;
        state.delete_word_forward();
        assert_eq!(state.input_buffer, "");
    }

    #[test]
    fn test_delete_word_merges_lines() {
        let mut state = AppState::new();
        state.input_buffer = "abc\ndef".to_string();
        state.cursor_position = 4; // start of line 2
        state.delete_word_backward();
        assert_eq!(state.input_buffer, "abcdef");
        assert_eq!(state.cursor_position, 3);

        let mut state = AppState::new();
        state.input_buffer = "abc\ndef".to_string();
        state.cursor_position = 3; // end of line 1
        state.delete_word_forward();
        assert_eq!(state.input_buffer, "abcdef");
        assert_eq!(state.cursor_position, 3);
    }

    fn state_with_tag_popup() -> AppState {
        let mut state = AppState::new();
        state.mode = InputMode::Creating;
        state.input_buffer = "#gard".to_string();
        state.cursor_position = 5; // end of buffer
        state.tag_aliases.insert("#garden".to_string(), vec![]);
        state.tag_aliases.insert("#gardening".to_string(), vec![]);
        state.refresh_suggestions();
        state
    }

    #[test]
    fn test_suggestions_offered_for_tag_prefix() {
        let state = state_with_tag_popup();

        let (range, items) = state.suggestions.as_ref().expect("tag suggestions");
        assert_eq!(*range, 0..5);
        // Alias-only matches sort alphabetically at equal counts.
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].replacement, "#garden");
        assert_eq!(items[1].replacement, "#gardening");
        assert_eq!(state.suggestion_selection, 0);
    }

    #[test]
    fn test_suggestions_cleared_outside_input_modes() {
        let mut state = state_with_tag_popup();
        assert!(state.suggestions.is_some());

        state.mode = InputMode::Normal;
        state.refresh_suggestions();

        assert!(state.suggestions.is_none());
        assert_eq!(state.suggestion_selection, 0);
    }

    #[test]
    fn test_apply_suggestion_appends_space_at_buffer_end() {
        let mut state = state_with_tag_popup();

        assert!(state.apply_suggestion());
        assert_eq!(state.input_buffer, "#garden ");
        assert_eq!(state.cursor_position, 8);

        // Undo restores the pre-completion buffer.
        let restored = state.text_history.pop_undo(state.input_buffer.clone());
        assert_eq!(restored, Some("#gard".to_string()));
    }

    #[test]
    fn test_apply_suggestion_mid_buffer_keeps_rest() {
        let mut state = state_with_tag_popup();
        state.input_buffer = "#gard and more".to_string();
        state.cursor_position = 5;
        state.refresh_suggestions();

        assert!(state.apply_suggestion());
        assert_eq!(state.input_buffer, "#garden and more");
        assert_eq!(state.cursor_position, 7);
    }

    #[test]
    fn test_apply_suggestion_without_popup_is_noop() {
        let mut state = AppState::new();
        state.mode = InputMode::Creating;
        state.input_buffer = "water the garden".to_string();
        state.cursor_position = 0;

        assert!(!state.apply_suggestion());
        assert_eq!(state.input_buffer, "water the garden");
    }

    #[test]
    fn test_move_suggestion_cursor_wraps_and_applies_selection() {
        let mut state = state_with_tag_popup();

        state.move_suggestion_cursor(false); // down: 0 -> 1
        assert_eq!(state.suggestion_selection, 1);
        state.move_suggestion_cursor(false); // down: wraps 1 -> 0
        assert_eq!(state.suggestion_selection, 0);
        state.move_suggestion_cursor(true); // up: wraps 0 -> 1
        assert_eq!(state.suggestion_selection, 1);

        // Applying uses the highlighted entry, not always the first.
        assert!(state.apply_suggestion());
        assert_eq!(state.input_buffer, "#gardening ");
        assert_eq!(state.cursor_position, 11);
    }

    #[test]
    fn test_refresh_keeps_selection_within_same_token() {
        let mut state = state_with_tag_popup();
        state.suggestion_selection = 1;

        // Moving the cursor inside the same token keeps the selection.
        state.cursor_position = 3;
        state.refresh_suggestions();
        assert_eq!(state.suggestion_selection, 1);

        // A token change resets the selection to the top.
        state.input_buffer = "#gard more #gard".to_string();
        state.cursor_position = 14;
        state.refresh_suggestions();
        assert_eq!(state.suggestion_selection, 0);
    }

    #[test]
    fn test_dismiss_suggestions_clears_state() {
        let mut state = state_with_tag_popup();
        assert!(state.suggestions.is_some());

        state.dismiss_suggestions();

        assert!(state.suggestions.is_none());
        assert_eq!(state.suggestion_selection, 0);
    }

    #[test]
    fn test_cycle_focus_walks_three_panes_in_journal() {
        let mut state = AppState::new();
        state.sidebar_mode = SidebarMode::Journal;
        state.active_focus = Focus::Main;

        // Forward: Main -> Calendar -> Sidebar -> Main.
        state.cycle_focus(true);
        assert_eq!(state.active_focus, Focus::Calendar);
        state.cycle_focus(true);
        assert_eq!(state.active_focus, Focus::Sidebar);
        state.cycle_focus(true);
        assert_eq!(state.active_focus, Focus::Main);

        // Backward: Main -> Sidebar -> Calendar -> Main.
        state.cycle_focus(false);
        assert_eq!(state.active_focus, Focus::Sidebar);
        state.cycle_focus(false);
        assert_eq!(state.active_focus, Focus::Calendar);
        state.cycle_focus(false);
        assert_eq!(state.active_focus, Focus::Main);
    }

    #[test]
    fn test_cycle_focus_toggles_two_panes_outside_journal() {
        let mut state = AppState::new();
        state.sidebar_mode = SidebarMode::Calendars;
        state.active_focus = Focus::Main;

        state.cycle_focus(true);
        assert_eq!(state.active_focus, Focus::Sidebar);
        state.cycle_focus(true);
        assert_eq!(state.active_focus, Focus::Main);
    }

    #[test]
    fn test_normalize_focus_drops_calendar_outside_journal() {
        let mut state = AppState::new();
        state.sidebar_mode = SidebarMode::Journal;
        state.active_focus = Focus::Calendar;

        state.normalize_focus(); // Still in journal: unchanged.
        assert_eq!(state.active_focus, Focus::Calendar);

        state.sidebar_mode = SidebarMode::Calendars;
        state.normalize_focus();
        assert_eq!(state.active_focus, Focus::Sidebar);
    }

    #[test]
    fn test_calendar_focus_steps_the_month() {
        let mut state = AppState::new();
        state.sidebar_mode = SidebarMode::Journal;
        state.active_focus = Focus::Calendar;
        state.journal_date = chrono::NaiveDate::from_ymd_opt(2026, 10, 18).unwrap();

        state.next(); // +1 week
        assert_eq!(
            state.journal_date,
            chrono::NaiveDate::from_ymd_opt(2026, 10, 25).unwrap()
        );
        state.previous(); // -1 week
        assert_eq!(
            state.journal_date,
            chrono::NaiveDate::from_ymd_opt(2026, 10, 18).unwrap()
        );
        state.jump_forward(3); // +3 weeks
        assert_eq!(
            state.journal_date,
            chrono::NaiveDate::from_ymd_opt(2026, 11, 8).unwrap()
        );
        state.jump_backward(3); // -3 weeks
        assert_eq!(
            state.journal_date,
            chrono::NaiveDate::from_ymd_opt(2026, 10, 18).unwrap()
        );
    }

    #[test]
    fn test_journal_main_focus_scrolls_instead_of_dating() {
        let mut state = AppState::new();
        state.sidebar_mode = SidebarMode::Journal;
        state.active_focus = Focus::Main;
        state.journal_date = chrono::NaiveDate::from_ymd_opt(2026, 10, 18).unwrap();

        state.next();
        state.next();
        assert_eq!(state.details_scroll, 2);
        assert_eq!(
            state.journal_date,
            chrono::NaiveDate::from_ymd_opt(2026, 10, 18).unwrap(),
            "main focus must not move the date"
        );
    }
}
