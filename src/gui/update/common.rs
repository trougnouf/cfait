// SPDX-License-Identifier: GPL-3.0-or-later
//! Common utilities for GUI update handlers.
//!
//! This module implements shared helper routines used by the GUI update flow:
//!   - building the filtered task list for the UI,
//!   - saving configuration back to disk,
//!   - applying alias changes retroactively,
//!   - and helper scrolling/focus utilities used by the view layer.
//!
//! Key design notes:
//!   - The filter pipeline is intentionally split so that most predicate checks
//!     operate on &Task references (no clones). Only the final, visible tasks are
//!     cloned for UI rendering. This keeps memory churn low on frequent refreshes.
//!   - We maintain a small parent-attribute cache here (tags/location) to avoid
//!     repeated lookups while rendering task rows.
//!   - The scrolling helpers attempt a bounds-aware snap (pixel-accurate) when a
//!     widget Id and its layout bounds are available; they fall back to index-based
//!     heuristics when bounds are not yet registered.

use crate::cache::Cache;
use crate::config::Config;
use crate::context::AppContext;
use crate::gui::message::Message;
use crate::gui::state::{Focus, GuiApp, SidebarMode, SuggestionEditor};
use crate::gui::subscription::ACTIVE_FOCUS;
use crate::gui::view::focusable::{clear_focus_bounds, get_all_focus_bounds, get_focus_bounds};
use crate::model::CalendarListEntry;
use crate::storage::{
    LOCAL_CALENDAR_HREF, LOCAL_CALENDAR_NAME, LocalCalendarRegistry, LocalStorage,
};

use crate::system::SystemEvent;

use iced::Task;
use iced::widget::operation;
use iced::widget::scrollable::RelativeOffset;
use std::time::Duration as StdDuration;

/// Set the keyboard focus in both the app state and the global subscription,
/// keeping the two in sync.
pub fn set_active_focus(app: &mut GuiApp, focus: Focus) {
    app.active_focus = focus;
    if let Ok(mut g) = ACTIVE_FOCUS.write() {
        *g = focus;
    }
}

/// Which editor the suggestion banner (and a Tab-triggered suggestion cycle)
/// currently targets: the journal editor while its tab is active, otherwise
/// the description/tree editor when it was the last one edited, else the
/// add-task input.
pub fn active_suggestion_editor(app: &GuiApp) -> SuggestionEditor {
    if app.active_focus == Focus::SearchInput {
        SuggestionEditor::Search
    } else if app.sidebar_mode == SidebarMode::Journal {
        SuggestionEditor::Journal
    } else if app.last_edited_field == 1 || app.editing_tree_uid.is_some() {
        SuggestionEditor::TaskDescription
    } else {
        SuggestionEditor::TaskInput
    }
}

/// The (first, last) line indices covered by the editor's current selection,
/// or just the caret's line when nothing is selected.
fn selected_line_range(content: &iced::widget::text_editor::Content) -> (usize, usize) {
    let cursor = content.cursor();
    match cursor.selection {
        Some(anchor) => (
            cursor.position.line.min(anchor.line),
            cursor.position.line.max(anchor.line),
        ),
        None => (cursor.position.line, cursor.position.line),
    }
}

/// Collapse any active selection so the edits that follow insert at the caret
/// instead of replacing the selected text.
fn collapse_selection(content: &mut iced::widget::text_editor::Content) {
    use iced::widget::text_editor::{Action, Motion};
    content.perform(Action::Move(Motion::DocumentStart));
}

/// Indent the caret's line — or every line of the active selection — by two
/// spaces (Tab), keeping the caret and selection at the same position
/// relative to the line text.
pub fn indent_line(content: &mut iced::widget::text_editor::Content) {
    use iced::widget::text_editor::{Action, Cursor, Edit, Position};

    let cursor = content.cursor();
    let (first_line, last_line) = selected_line_range(content);

    collapse_selection(content);
    for line in first_line..=last_line {
        content.move_to(Cursor {
            position: Position { line, column: 0 },
            selection: None,
        });
        content.perform(Action::Edit(Edit::Insert(' ')));
        content.perform(Action::Edit(Edit::Insert(' ')));
    }

    let shift = |pos: Position| Position {
        line: pos.line,
        column: pos.column + 2,
    };
    let position = shift(cursor.position);
    let selection = cursor
        .selection
        .map(shift)
        .filter(|anchor| *anchor != position);
    content.move_to(Cursor {
        position,
        selection,
    });
}

/// Remove up to two leading spaces from the caret's line — or every line of
/// the active selection — (Shift+Tab), keeping the caret and selection at
/// the same position relative to the line text.
pub fn outdent_line(content: &mut iced::widget::text_editor::Content) {
    use iced::widget::text_editor::{Action, Cursor, Edit, Position};

    let cursor = content.cursor();
    let (first_line, last_line) = selected_line_range(content);

    // How many leading spaces each affected line will lose.
    let removed: Vec<usize> = (first_line..=last_line)
        .map(|line| {
            content
                .line(line)
                .map(|line| line.text.chars().take_while(|c| *c == ' ').count().min(2))
                .unwrap_or(0)
        })
        .collect();
    if removed.iter().all(|&count| count == 0) {
        return;
    }

    collapse_selection(content);
    for (line, &count) in (first_line..=last_line).zip(&removed) {
        if count == 0 {
            continue;
        }
        content.move_to(Cursor {
            position: Position { line, column: 0 },
            selection: None,
        });
        for _ in 0..count {
            content.perform(Action::Edit(Edit::Delete));
        }
    }

    let shift = |pos: Position| Position {
        line: pos.line,
        column: pos.column.saturating_sub(removed[pos.line - first_line]),
    };
    let position = shift(cursor.position);
    let selection = cursor
        .selection
        .map(shift)
        .filter(|anchor| *anchor != position);
    content.move_to(Cursor {
        position,
        selection,
    });
}

/// Build the visible task list and update UI caches.
///
/// Strategy:
/// 1) Clear any previously stored focus bounds (these can be stale after major updates).
/// 2) Build an effective set of hidden calendars (user-hidden + disabled).
/// 3) Run `store.filter(...)` which operates on references and returns the final cloned list.
/// 4) Notify the alarm actor with the full task set (for alarm scheduling).
pub fn refresh_filtered_tasks(app: &mut GuiApp) {
    // Clear focus bounds before rebuilding the list.
    clear_focus_bounds();

    app.sort_calendars();

    let config = &app.core_config;

    // Sync specific Iced state to SessionState
    app.session.active_calendar_href = app.active_cal_href.clone();
    app.session.search_term = app.search_value.text();

    // Delegate entirely to session state
    let filter_res = app
        .session
        .get_filtered_view(&app.store, config, &app.calendars);

    app.tasks = filter_res.items;
    app.cached_categories = filter_res.categories;
    app.cached_locations = filter_res.locations;
    app.cached_journal_pages = filter_res.journal_pages;

    for item in &mut app.tasks {
        if let crate::store::TaskListItem::Task(task) = item {
            app.task_ids
                .entry(task.uid.clone())
                .or_insert_with(iced::widget::Id::unique);
        }
    }

    let mut goals_progress = std::collections::HashMap::new();
    for (key, goal) in &app.core_config.goals {
        let (prog, history) = app.store.calculate_goal_progress_and_history(key, goal, 7);
        goals_progress.insert(key.clone(), (prog, history));
    }
    app.cached_goals_progress = goals_progress;

    let mut task_goals = Vec::new();
    if config.show_task_goals_in_sidebar {
        for (href, map) in app.store.calendars.iter() {
            if app.hidden_calendars.contains(href)
                || app.disabled_calendars.contains(href)
                || crate::storage::is_system_calendar(href)
            {
                continue;
            }
            for t in map.values() {
                if !t.goal_in_goals_tab() {
                    continue;
                }
                if let Some(goal) = &t.goal {
                    let (progress, history) = app.store.calculate_goal_progress_and_history(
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
    app.cached_task_goals = task_goals;

    if let Some(tx) = &app.alarm_tx {
        // Exclude settings-disabled calendars so the alarm actor
        // never fires for them (issue #121). Calendars merely
        // hidden/untoggled in the collections tab keep their alarms.
        let all_tasks: Vec<crate::model::Task> = app
            .store
            .calendars
            .iter()
            .filter(|(href, _)| !app.disabled_calendars.contains(*href))
            .flat_map(|(_, m)| m.values())
            .cloned()
            .collect();
        let _ = tx.try_send(SystemEvent::UpdateTasks(all_tasks));
    }

    // Update search highlight regex
    let search_text_str = app.search_value.text();
    app.search_highlight_regex = if !search_text_str.trim().is_empty() {
        let terms = crate::model::matcher::extract_highlight_terms(&search_text_str);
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

/// Persist GUI-level config values back to the central Config object and save to disk.
///
/// This function collects the various UI-bound fields, converts them into the
/// Config structure and saves. It's intentionally permissive because the GUI may
/// leave some fields empty while the user types; callers should ensure validation
/// where necessary.
pub fn save_config(app: &mut GuiApp) -> Config {
    // Startup race guard: the initial ConfigLoaded is async and can block on
    // the keyring unlock prompt, while window resize/maximize events can
    // trigger saves before it lands. Persisting now would overwrite
    // url/username/password in config.toml with the empty pre-load defaults
    // (and could clear the keyring credential), so skip the write until the
    // initial load has completed.
    if !app.config_loaded {
        return app.core_config.clone();
    }

    let mut cfg = app.core_config.clone();

    cfg.url = app.ob_url.clone();
    cfg.local_url = app.ob_local_url.clone();
    cfg.username = app.ob_user.clone();
    cfg.password = app.ob_pass.clone();
    cfg.auth_mode = app.ob_auth_mode;
    cfg.oidc_issuer = app.ob_oidc_issuer.trim().to_string();
    cfg.oidc_client_id = app.ob_oidc_client_id.trim().to_string();
    cfg.tls_client_cert_path = if app.ob_tls_client_cert_path.trim().is_empty() {
        None
    } else {
        Some(app.ob_tls_client_cert_path.trim().to_string())
    };
    cfg.tls_client_key_path = if app.ob_tls_client_key_path.trim().is_empty() {
        None
    } else {
        Some(app.ob_tls_client_key_path.trim().to_string())
    };
    cfg.default_calendar = app.ob_default_cal.clone();
    cfg.allow_insecure_certs = app.ob_insecure;
    cfg.hidden_calendars = app.hidden_calendars.iter().cloned().collect();
    cfg.disabled_calendars = app.disabled_calendars.iter().cloned().collect();
    cfg.hide_completed = app.hide_completed;
    cfg.hide_fully_completed_tags = app.hide_fully_completed_tags;
    cfg.hide_aliases_in_sidebar = app.hide_aliases_in_sidebar;
    cfg.show_inline_descriptions = app.show_inline_descriptions;
    cfg.sort_standard_by_priority = app.sort_standard_by_priority;
    cfg.paused_sort_behavior = app.paused_sort_behavior;
    cfg.sort_tiebreak_recent = app.sort_tiebreak_recent;
    cfg.sort_preset = app.sort_preset;
    cfg.date_format = app.date_format;
    cfg.calendar_system = app.calendar_system;
    cfg.ui_scale = app.ui_scale;
    cfg.show_priority_numbers = app.show_priority_numbers;
    cfg.tag_aliases = app.tag_aliases.clone();
    cfg.sort_cutoff_days = app.sort_cutoff_days;
    cfg.theme = app.current_theme;
    cfg.urgent_days_horizon = app.urgent_days;
    cfg.urgent_priority_threshold = app.urgent_prio;
    cfg.default_priority = app.default_priority;
    cfg.start_grace_period_days = app.start_grace_period_days;
    cfg.auto_reminders = app.auto_reminders;
    cfg.default_reminder_time = app.default_reminder_time.clone();
    cfg.snooze_short_mins = app.snooze_short_mins;
    cfg.snooze_long_mins = app.snooze_long_mins;
    cfg.create_events_for_tasks = app.create_events_for_tasks;
    cfg.delete_events_on_completion = app.delete_events_on_completion;
    cfg.strikethrough_completed = app.strikethrough_completed;
    cfg.dim_future_tasks = app.dim_future_tasks;
    cfg.auto_refresh_interval_mins = app.auto_refresh_interval_mins;
    cfg.trash_retention_days = app.trash_retention_days;
    cfg.pinned_actions = app.pinned_actions.clone();

    cfg.max_done_roots = app.ob_max_done_roots_input.parse().unwrap_or(20);
    cfg.max_done_subtasks = app.ob_max_done_subtasks_input.parse().unwrap_or(5);

    cfg.quick_filter_term = app.quick_filter_term.clone();
    cfg.quick_filter_icon = app.quick_filter_icon.clone();
    cfg.show_quick_filter = app.show_quick_filter;
    cfg.show_calendars_tab = app.show_calendars_tab;
    cfg.show_tags_tab = app.show_tags_tab;
    cfg.show_locations_tab = app.show_locations_tab;
    cfg.show_goals_tab = app.show_goals_tab;
    cfg.sidebar_is_hidden = app.sidebar_is_hidden;
    cfg.blur_when_unfocused = app.blur_when_unfocused;
    cfg.sort_collections_by_size = app.sort_collections_by_size;
    cfg.log_level = app.log_level;
    cfg.sync_settings = app.sync_settings;
    cfg.first_day_of_week = app.first_day_of_week;

    cfg.expanded_tags = app.session.expanded_tags.clone();
    cfg.expanded_locations = app.session.expanded_locations.clone();

    // BUMP TIMESTAMP IF CHANGED
    let old_timestamp = cfg.settings_updated_at;
    cfg.update_sync_timestamp_if_changed(&app.core_config);
    let timestamp_changed = cfg.settings_updated_at != old_timestamp;

    // Server or credentials changed: the worker's client is now stale and its
    // next sync would fail auth, keeping the unsynced indicator lit until a
    // manual refresh. Rebuild it once the save has landed on disk.
    let connection_changed = cfg.url != app.core_config.url
        || cfg.username != app.core_config.username
        || cfg.password != app.core_config.password
        || cfg.auth_mode != app.core_config.auth_mode
        || cfg.oidc_issuer != app.core_config.oidc_issuer
        || cfg.oidc_client_id != app.core_config.oidc_client_id
        || cfg.tls_client_cert_path != app.core_config.tls_client_cert_path
        || cfg.tls_client_key_path != app.core_config.tls_client_key_path
        || cfg.allow_insecure_certs != app.core_config.allow_insecure_certs;

    // Cache the updated config in memory
    app.core_config = cfg.clone();

    // A connection change needs no SyncNow with the stale client: the
    // Reconnect sent after the save triggers the first sync with the new one.
    if timestamp_changed
        && !connection_changed
        && let Some(tx) = &app.bg_tx
    {
        let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::SyncNow);
    }

    // --- ASYNC SAVE FIX ---
    let ctx_clone = app.ctx.clone();
    let cfg_clone = cfg.clone();
    let reconnect_tx = app.bg_tx.clone();
    std::thread::spawn(move || {
        if cfg_clone.save_with_credentials(ctx_clone.as_ref()).is_ok()
            && connection_changed
            && let Some(tx) = reconnect_tx
        {
            let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::Reconnect);
        }
    });
    // ----------------------

    cfg
}

/// Apply a new alias mapping retroactively across tasks.
///
/// If there are modified tasks, refresh the filtered view and optionally issue
/// network update commands to persist changes to a remote server.
pub fn apply_alias_retroactively(
    app: &mut GuiApp,
    alias_key: &str,
    target_tags: &[String],
) -> Vec<crate::model::Task> {
    let modified_tasks = app.store.apply_alias_retroactively(alias_key, target_tags);

    if modified_tasks.is_empty() {
        return Vec::new();
    }

    app.edit_generation = app.edit_generation.wrapping_add(1);
    refresh_filtered_tasks(app);
    modified_tasks
}

/// Show a green info banner that auto-dismisses after four seconds, clearing
/// any pending error message.
pub fn flash_info_message(app: &mut GuiApp, msg: String) -> Task<Message> {
    app.info_msg = Some(msg);
    app.info_msg_version = app.info_msg_version.wrapping_add(1);
    app.error_msg = None;
    let version = app.info_msg_version;
    Task::perform(
        async move {
            tokio::time::sleep(std::time::Duration::from_secs(4)).await;
            version
        },
        Message::DismissInfo,
    )
}

/// Close every open edit session and draft whose buffers were rendered or
/// typed under the previous calendar system, so none of them can be saved
/// (and misparsed) under a new one. Mirrors `Message::CancelEdit` plus the
/// create-draft fields. The journal editor is handled separately by the
/// caller: it is flushed under the old system and re-rendered under the new
/// one. Returns true when anything was actually open.
pub fn cancel_edit_sessions_for_calendar_change(app: &mut GuiApp) -> bool {
    let had_sessions = app.editing_uid.is_some()
        || app.editing_tree_uid.is_some()
        || app.creating_with_desc
        || app.creating_child_of.is_some()
        || !app.new_task_title.is_empty()
        || !app.input_value.text().is_empty()
        || !app.description_value.text().is_empty();
    app.input_history.clear();
    app.desc_history.clear();
    app.input_value = iced::widget::text_editor::Content::new();
    app.description_value = iced::widget::text_editor::Content::new();
    if let Some(uid) = app.editing_uid.take() {
        crate::model::calendar::clear_inline_edit(&uid);
    }
    app.editing_tree_uid = None;
    app.creating_child_of = None;
    app.child_lock_active = false;
    app.creating_with_desc = false;
    app.new_task_title.clear();
    app.editor_maximized = false;
    had_sessions
}

/// Height of one line in the journal editor: the default text size (16)
/// times the default line-height factor (1.3).
const JOURNAL_EDITOR_LINE_HEIGHT: f32 = 16.0 * 1.3;
/// Vertical padding of the journal editor (`.padding(12)` in the view).
const JOURNAL_EDITOR_VERTICAL_PADDING: f32 = 24.0;

/// Number of lines currently visible in the journal editor viewport.
/// Falls back to a window-size estimate if the viewport bounds have not been
/// registered yet.
pub fn journal_editor_visible_lines(app: &GuiApp) -> i32 {
    let height = get_focus_bounds(&iced::widget::Id::new(
        crate::gui::view::focusable::JOURNAL_EDITOR_VIEWPORT_ID,
    ))
    .map(|rect| rect.height)
    .unwrap_or_else(|| (app.current_window_size.height - 220.0).max(100.0));
    // Subtract one line of margin so estimation error can't hide the caret.
    (((height - JOURNAL_EDITOR_VERTICAL_PADDING) / JOURNAL_EDITOR_LINE_HEIGHT).floor() as i32 - 1)
        .max(1)
}

/// Track a scroll action performed on the journal editor (e.g. mouse wheel).
/// All scroll changes flow through `Message::JournalContentChanged`, so the
/// tracked offset stays in sync; it is clamped to the valid range.
pub fn track_journal_editor_scroll(app: &mut GuiApp, lines: i32) {
    let max =
        (app.journal_editor_content.line_count() as i32 - journal_editor_visible_lines(app)).max(0);
    app.journal_editor_scroll = (app.journal_editor_scroll + lines).clamp(0, max);
}

/// Scroll the journal editor just enough to keep the caret visible, mirroring
/// the TUI's edit-scroll behavior. iced's `text_editor` only scrolls on mouse
/// wheel, so without this the text being typed can end up below the viewport.
pub fn ensure_journal_editor_caret_visible(app: &mut GuiApp) {
    let visible = journal_editor_visible_lines(app);
    let caret = app.journal_editor_content.cursor().position.line as i32;
    let scroll = app.journal_editor_scroll;
    let lines = if caret >= scroll + visible {
        caret - (scroll + visible) + 1
    } else if caret < scroll {
        caret - scroll
    } else {
        0
    };
    if lines != 0 {
        app.journal_editor_content
            .perform(iced::widget::text_editor::Action::Scroll { lines });
        app.journal_editor_scroll = (scroll + lines).max(0);
    }
}

/// Scroll the main list to the selected task.
///
/// This helper prefers a bounds-aware pixel-accurate scroll when we have a widget Id
/// and the view has registered layout bounds for it. When bounds are not available
/// (e.g. the widget hasn't rendered yet) it falls back to an index-based heuristic
/// using an average row height.
pub fn scroll_to_selected(app: &GuiApp, focus: bool) -> Task<Message> {
    if let Some(uid) = &app.selected_uid {
        let id_opt = app.task_ids.get(uid).cloned();
        let idx_opt = app.find_task_index_by_uid(uid);

        // If the task was completely filtered out (e.g. search didn't match), do NOT try to scroll to it.
        // Doing so would query a floating `Id` that is not attached to the layout tree!
        if idx_opt.is_none() {
            return Task::none();
        }

        if let (Some(id), Some(idx)) = (id_opt.clone(), idx_opt) {
            if let Some(rect) = get_focus_bounds(&id) {
                // When available, use the union of all registered bounds to compute
                // an absolute content height and derive a fractional scroll offset.
                let all = get_all_focus_bounds();
                let mut min_y: f32 = f32::INFINITY;
                let mut max_y: f32 = 0.0;
                for r in all.values() {
                    min_y = min_y.min(r.y);
                    max_y = max_y.max(r.y + r.height);
                }

                if min_y.is_finite() && max_y > min_y {
                    let content_h = max_y - min_y;
                    let viewport_h = (app.current_window_size.height - 180.0).max(100.0);

                    // If the item is fully visible in the viewport, do not snap the scrollable.
                    // This prevents the view from jumping when clicking or navigating to a visible task.
                    let viewport_top = 80.0;
                    let viewport_bottom = app.current_window_size.height - 100.0;
                    let top_visible = rect.y >= viewport_top && rect.y <= viewport_bottom;
                    let bottom_visible = (rect.y + rect.height) >= viewport_top
                        && (rect.y + rect.height) <= viewport_bottom;
                    let spans_viewport =
                        rect.y <= viewport_top && (rect.y + rect.height) >= viewport_bottom;
                    let is_visible = top_visible || bottom_visible || spans_viewport;

                    if is_visible {
                        if focus {
                            return operation::focus(id);
                        } else {
                            return Task::none();
                        }
                    }

                    // Item center relative to content top (min_y)
                    let item_center_rel = (rect.y - min_y) + rect.height / 2.0;

                    // Maximum scroll = content_h - viewport_h
                    let max_scroll = (content_h - viewport_h).max(0.0);
                    // Desired offset so the item center is positioned in the middle of the viewport.
                    let desired_offset_px =
                        (item_center_rel - viewport_h / 2.0).clamp(0.0, max_scroll);

                    // Convert desired pixel offset into a relative fraction for snap_to.
                    let max_scroll_px = (content_h - viewport_h).max(0.0);
                    let y = if max_scroll_px > 0.0 {
                        (desired_offset_px / max_scroll_px).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };

                    let snap =
                        operation::snap_to(app.scrollable_id.clone(), RelativeOffset { x: 0.0, y });

                    if focus {
                        return Task::batch(vec![snap, operation::focus(id)]);
                    } else {
                        return snap;
                    }
                }
            }

            // Fallback: index-centered heuristic (estimate pixels using avg row height).
            // Tuned default row height is used when bounds are not available.
            let avg_item_h: f32 = 34.0;
            let total_items = app.tasks.len() as f32;
            let content_h = (avg_item_h * total_items).max(1.0);
            let viewport_h = (app.current_window_size.height - 180.0).max(100.0);
            let item_center = (idx as f32 + 0.5) * avg_item_h;
            let max_scroll = (content_h - viewport_h).max(0.0);
            let desired_offset_px = (item_center - viewport_h / 2.0).clamp(0.0, max_scroll);

            let max_scroll_px = (content_h - viewport_h).max(0.0);
            let y = if max_scroll_px > 0.0 {
                (desired_offset_px / max_scroll_px).clamp(0.0, 1.0)
            } else {
                0.0
            };

            let snap = operation::snap_to(app.scrollable_id.clone(), RelativeOffset { x: 0.0, y });

            if focus {
                return Task::batch(vec![snap, operation::focus(id)]);
            } else {
                return snap;
            }
        }

        if let Some(idx) = idx_opt {
            // Index-only centering as a last resort, using dynamic height estimation.
            let mut content_h = 0.0;
            let mut item_center = 0.0;

            for (i, item) in app.tasks.iter().enumerate() {
                let mut h = 36.0; // Base row height

                if let crate::store::TaskListItem::Task(t) = item {
                    // Add height for wrapped summary (approx 60 chars per line)
                    h += (t.summary.len().saturating_sub(60) as f32 / 60.0).floor() * 20.0;

                    // Add height for expanded details
                    if app.expanded_tasks.contains(&t.uid) {
                        h += 15.0; // Margin
                        // The details pane renders the prose only; child
                        // shadow lines are stripped and add no height.
                        let desc_prose = crate::model::extractor::description_prose(&t.description);
                        if !desc_prose.is_empty() {
                            h += desc_prose.lines().count() as f32 * 18.0;
                        }
                        h += t.dependencies.len() as f32 * 24.0;
                        h += t.related_to.len() as f32 * 24.0;
                        h += app.store.get_tasks_blocking(&t.uid).len() as f32 * 24.0;
                        h += app.store.get_tasks_related_to(&t.uid).len() as f32 * 24.0;
                        if !t.sessions.is_empty() || app.adding_session_uid.as_ref() == Some(&t.uid)
                        {
                            h += 30.0 + (t.sessions.len().min(3) as f32 * 20.0);
                        }
                    }
                } else {
                    h = 28.0; // Expand/Collapse virtual row height
                }

                if i < idx {
                    item_center += h;
                } else if i == idx {
                    item_center += h / 2.0;
                }
                content_h += h;
            }

            content_h = content_h.max(1.0);
            let viewport_h = (app.current_window_size.height - 180.0).max(100.0);
            let max_scroll = (content_h - viewport_h).max(0.0);
            let desired_offset_px = (item_center - viewport_h / 2.0).clamp(0.0, max_scroll);

            let max_scroll_px = (content_h - viewport_h).max(0.0);
            let y = if max_scroll_px > 0.0 {
                (desired_offset_px / max_scroll_px).clamp(0.0, 1.0)
            } else {
                0.0
            };

            return operation::snap_to(app.scrollable_id.clone(), RelativeOffset { x: 0.0, y });
        }

        if let Some(id) = id_opt
            && focus
        {
            // If we only have a widget Id, focus it as a last step.
            return operation::focus(id);
        }
    }

    Task::none()
}

/// Try to focus the selected row after a short delay. This function emits a small
/// batch of delayed attempts to increase the chance the focusable row has been
/// registered by the view traversal on slower platforms or complex layouts.
pub fn scroll_to_selected_delayed(_app: &GuiApp, focus: bool) -> Task<Message> {
    if let Some(uid) = &_app.selected_uid
        && let Some(id) = _app.task_ids.get(uid).cloned()
    {
        return Task::perform(
            async move {
                let mut attempts = 0u8;
                loop {
                    if crate::gui::view::focusable::get_focus_bounds(&id).is_some() {
                        break;
                    }
                    attempts = attempts.saturating_add(1);
                    if attempts >= 20 {
                        break;
                    }
                    tokio::time::sleep(StdDuration::from_millis(50)).await;
                }
            },
            move |_| Message::SnapToSelected { focus },
        );
    }

    // Batch a few increasing delays to give the UI multiple chances to register the row.
    Task::batch(vec![
        Task::perform(
            async {
                tokio::time::sleep(StdDuration::from_millis(120)).await;
            },
            move |_| Message::SnapToSelected { focus },
        ),
        Task::perform(
            async {
                tokio::time::sleep(StdDuration::from_millis(360)).await;
            },
            move |_| Message::SnapToSelected { focus },
        ),
        Task::perform(
            async {
                tokio::time::sleep(StdDuration::from_millis(720)).await;
            },
            move |_| Message::SnapToSelected { focus },
        ),
    ])
}

/// Load the calendar list from disk: cached remote calendars merged with
/// the local calendar registry (cached entries win on duplicate hrefs).
pub fn load_disk_calendars(ctx: &dyn AppContext) -> Vec<CalendarListEntry> {
    let mut calendars = Cache::load_calendars(ctx).unwrap_or_default();
    if let Ok(locals) = LocalCalendarRegistry::load(ctx) {
        for loc in locals {
            if !calendars.iter().any(|c| c.href == loc.href) {
                calendars.push(loc);
            }
        }
    }
    calendars
}

/// Load tasks for the given calendars from disk — local storage for
/// `local://` hrefs, the HTTP cache otherwise — with journal entries applied.
pub fn load_disk_store_data(
    ctx: &dyn AppContext,
    calendars: &[CalendarListEntry],
) -> Vec<(String, Vec<crate::model::Task>)> {
    let mut store_data = Vec::with_capacity(calendars.len());
    for cal in calendars {
        if cal.href.starts_with("local://") {
            if let Ok(mut tasks) = LocalStorage::load_for_href(ctx, &cal.href) {
                crate::journal::Journal::apply_to_tasks(ctx, &mut tasks, &cal.href);
                store_data.push((cal.href.clone(), tasks));
            }
        } else if let Ok((mut tasks, _)) = Cache::load(ctx, &cal.href) {
            crate::journal::Journal::apply_to_tasks(ctx, &mut tasks, &cal.href);
            store_data.push((cal.href.clone(), tasks));
        }
    }
    store_data
}

/// Merge the local calendar registry (and the built-in local calendar) into a
/// calendar list, skipping duplicate hrefs.
pub fn merge_local_calendars(
    mut cals: Vec<CalendarListEntry>,
    ctx: &dyn AppContext,
) -> Vec<CalendarListEntry> {
    if let Ok(local_cals) = LocalCalendarRegistry::load(ctx) {
        for local_cal in local_cals {
            if !cals.iter().any(|c| c.href == local_cal.href) {
                cals.push(local_cal);
            }
        }
    }
    if !cals.iter().any(|c| c.href == LOCAL_CALENDAR_HREF) {
        cals.push(CalendarListEntry {
            name: LOCAL_CALENDAR_NAME.to_string(),
            href: LOCAL_CALENDAR_HREF.to_string(),
            color: None,
            supports_vjournal: Some(true),
            supports_vevent: Some(true),
        });
    }
    cals
}

use crate::model::AppIntent;

pub fn dispatch_intent(app: &mut GuiApp, intent: AppIntent) {
    let config = &app.core_config;

    // 1. Update UI filters synchronously
    app.session.apply_session_intent(&intent);

    // 2. Mutate in-memory store synchronously & extract persistence actions
    let (actions, reverse, desc, primary_uid) = app.store.apply_task_intent(&intent, config);
    if !actions.is_empty() {
        app.edit_generation = app.edit_generation.wrapping_add(1);
        app.undo_history.push(crate::journal::UndoRecord {
            description: desc,
            primary_uid,
            forward: actions.clone(),
            reverse,
        });
        app.info_msg = None; // clear generic info msg on a new action
    }

    // 3. Update the UI rendering
    refresh_filtered_tasks(app);

    // 4. Send actions to background thread for disk/network persistence
    if !actions.is_empty()
        && let Some(tx) = &app.bg_tx
    {
        let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::Batch(actions));
    }
}

/// Reloads the journal from disk and updates the unsynced UI state & tooltip.
pub fn update_journal_state(app: &mut GuiApp) {
    let journal = crate::journal::Journal::load(app.ctx.as_ref());
    app.unsynced_changes = !journal.is_empty();

    if app.unsynced_changes {
        let mut lines = vec![rust_i18n::t!("unsynced").to_string()];
        if let Some(err) = &journal.last_error {
            lines.push(
                rust_i18n::t!(
                    "unsynced_last_error",
                    error = err.message.clone(),
                    attempts = err.attempts
                )
                .to_string(),
            );
        }
        for (i, action) in journal.queue.iter().enumerate() {
            if i >= 10 {
                lines.push(
                    rust_i18n::t!("unsynced_and_more", count = journal.queue.len() - 10)
                        .to_string(),
                );
                break;
            }
            let (verb, summary) = match action {
                crate::journal::Action::Create(t) => (
                    rust_i18n::t!("unsynced_action_create").to_string(),
                    &t.summary,
                ),
                crate::journal::Action::Update(t) => (
                    rust_i18n::t!("unsynced_action_update").to_string(),
                    &t.summary,
                ),
                crate::journal::Action::Delete(t) => (
                    rust_i18n::t!("calendar_action_deleted").to_string(),
                    &t.summary,
                ),
                crate::journal::Action::Move(t, _) => (
                    rust_i18n::t!("unsynced_action_move").to_string(),
                    &t.summary,
                ),
            };
            let trunc_summary = if summary.chars().count() > 40 {
                format!("{}...", summary.chars().take(37).collect::<String>())
            } else {
                summary.clone()
            };
            lines.push(format!("• {}: {}", verb, trunc_summary));
        }
        app.unsynced_tooltip = lines.join("\n");
    } else {
        // Empty, not "force_sync": the sync button only falls back to its
        // default tooltips when this is empty, and a red failed icon must not
        // advertise "Force sync" — it should say the sync failed.
        app.unsynced_tooltip = String::new();
    }
}
