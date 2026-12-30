// SPDX-License-Identifier: GPL-3.0-or-later
/*
File: src/tui/handlers.rs
Handles keyboard input and system events for the TUI.
This file is a near-complete copy of the application's TUI input handler,
with additions for quick session logging (t) and session management (T).
It also avoids deprecated/removed chrono helpers by using NaiveDateTime::from_timestamp_opt
and DateTime::<Utc>::from_utc(...) to construct timezone-aware values.
*/

use crate::config::Config;
use crate::model::display::random_session_example;
use crate::model::parser::{extract_inline_aliases, validate_alias_integrity};
use crate::model::{AppIntent, PENDING_REFRESH_ETAG, Task, TaskStatus};
use crate::storage::LOCAL_CALENDAR_HREF;
use crate::system::SystemEvent;
use crate::tui::action::{Action, AppEvent, SidebarMode};
use crate::tui::state::{AppState, Focus, InputMode};
use chrono::NaiveTime;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::HashMap;
use tokio::sync::mpsc::Sender;

// Weighted-random helper from the shared store
use crate::store::{TaskListItem, select_weighted_random_index};
use rust_i18n::t;

/// Send a `PersistBatch` to the network actor without blocking the UI loop.
///
/// The inline `try_send` is load-bearing: an edit's persistence must be
/// enqueued before any later `OfflineRefresh` (also sent inline from the event
/// loop), so the actor writes the change to disk before it reloads state from
/// disk. The spawn fallback only kicks in when the action channel is full.
fn send_persist_batch(action_tx: &Sender<Action>, actions: Vec<crate::journal::Action>) {
    match action_tx.try_send(Action::PersistBatch(actions)) {
        Ok(()) => {}
        Err(tokio::sync::mpsc::error::TrySendError::Full(action)) => {
            let tx = action_tx.clone();
            tokio::spawn(async move {
                let _ = tx.send(action).await;
            });
        }
        Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {}
    }
}

fn is_undo(key: &KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char('z') | KeyCode::Char('Z'))
        && key.modifiers.contains(KeyModifiers::CONTROL)
        && !key.modifiers.contains(KeyModifiers::SHIFT)
}

/// Ring the terminal bell when the user completes a task, if the per-device
/// `celebrate_completions` setting is enabled. Reads the task's *current*
/// status, so call before applying the completion intent.
fn celebrate_completion_bell(state: &AppState, uid: &str) {
    if !Config::load(state.ctx.as_ref())
        .map(|c| c.celebrate_completions)
        .unwrap_or(false)
    {
        return;
    }
    if !state
        .store
        .get_task_ref(uid)
        .is_some_and(|t| !t.status.is_done())
    {
        return;
    }
    use std::io::Write;
    let mut stdout = std::io::stdout();
    // Terminal bell: rings or flashes the window depending on the terminal.
    let _ = stdout.write_all(b"\x07");
    let _ = stdout.flush();
}

fn dispatch_intent_tui(state: &mut AppState, intent: AppIntent, action_tx: &Sender<Action>) {
    let config = Config::load(state.ctx.as_ref()).unwrap_or_default();
    let actions = state.apply_task_intent(&intent, &config);
    state.refresh_filtered_view();
    if !actions.is_empty() {
        send_persist_batch(action_tx, actions);
    }
}

/// Delete the goal at the given sidebar index and persist the change.
fn delete_goal_at(state: &mut AppState, idx: usize) {
    let mut keys: Vec<_> = state.goals.keys().cloned().collect();
    keys.sort();
    if let Some(key) = keys.get(idx) {
        state.goals.remove(key);
        if let Ok(mut cfg) = Config::load(state.ctx.as_ref()) {
            let old = cfg.clone();
            cfg.goals = state.goals.clone();
            cfg.update_sync_timestamp_if_changed(&old);
            let _ = cfg.save(state.ctx.as_ref());
        }
        state.refresh_filtered_view();
    }
}

/// Applies the coordinates prompt input for the location `name`: parses
/// "lat, lon" (empty input clears the coordinates), writes the geo: value
/// into the location's alias through the core helper, and persists the
/// config. On bad input the prompt stays open so the entry can be fixed.
fn submit_location_coords(state: &mut AppState, name: &str, input: &str) {
    let input = input.trim();
    if crate::model::parser::is_here_keyword(input) {
        // The TUI has no GPS to resolve the keyword with (Android resolves
        // it to the current position); recognize it and say so honestly.
        state.prompt_error = true;
        state.message = rust_i18n::t!("could_not_determine_location").to_string();
        return;
    }
    let coords = if input.is_empty() {
        None
    } else {
        match crate::model::parser::parse_geo_coords(input) {
            Some(c) => Some(c),
            None => {
                // Keep the prompt open and flag the error so the footer
                // input title shows it in red until the user types again.
                state.prompt_error = true;
                state.message = rust_i18n::t!("location_coords_invalid").to_string();
                return;
            }
        }
    };
    if let Err(e) = crate::model::set_location_coords(&mut state.tag_aliases, name, coords) {
        state.prompt_error = true;
        state.message = e;
        return;
    }
    state.prompt_error = false;
    {
        let mut cfg = Config::load(state.ctx.as_ref()).unwrap_or_default();
        let old = cfg.clone();
        cfg.tag_aliases = state.tag_aliases.clone();
        cfg.update_sync_timestamp_if_changed(&old);
        let _ = cfg.save(state.ctx.as_ref());
    }
    state.mode = InputMode::Normal;
    state.reset_input();
    state.message = if coords.is_some() {
        rust_i18n::t!("location_coords_saved", name = name).to_string()
    } else {
        rust_i18n::t!("location_coords_cleared", name = name).to_string()
    };
    state.refresh_filtered_view();
}

/// Resolves `geo:here` in the input buffer against this device's current
/// location before parsing, mirroring Android's UI-level substitution
/// (GPS there, the current-location pointer here). When the position is
/// unknown the literal text is kept and a warning is shown, like Android.
fn resolve_here_in_buffer(state: &mut AppState) {
    let position = crate::model::resolve_current_position(
        state.current_location.as_deref(),
        &state.tag_aliases,
    );
    match crate::model::parser::substitute_here_keyword(&state.input_buffer, position) {
        crate::model::parser::HereSubstitution::Resolved(t) => state.input_buffer = t,
        crate::model::parser::HereSubstitution::Unresolved => {
            state.message = rust_i18n::t!("could_not_determine_location").to_string();
        }
        crate::model::parser::HereSubstitution::Absent => {}
    }
}

/// Applies the current-location prompt input via the shared core validator:
/// empty clears the pointer, raw coordinates are stored canonically as
/// `geo:lat,lon`, a place name must be known AND have coordinates (so the
/// pointer always resolves), and the `here` keyword is recognized but
/// unresolvable without GPS. Persists the per-device config field, which is
/// excluded from the settings sync payload.
fn submit_current_location(state: &mut AppState, input: &str) {
    let known: Vec<String> = state
        .cached_locations
        .iter()
        .map(|l| l.full_key.clone())
        .collect();
    let coords = crate::model::parser::location_coords_from_aliases(&state.tag_aliases);
    let value = match crate::model::parse_current_location_input(input, &known, &coords) {
        Ok(v) => v,
        Err(e) => {
            state.prompt_error = true;
            state.message = match e {
                crate::model::CurrentLocationError::HereKeyword => {
                    rust_i18n::t!("could_not_determine_location").to_string()
                }
                crate::model::CurrentLocationError::UnknownPlace => {
                    rust_i18n::t!("current_location_invalid").to_string()
                }
                crate::model::CurrentLocationError::PlaceWithoutCoords => {
                    rust_i18n::t!("current_location_no_coords").to_string()
                }
            };
            return;
        }
    };
    {
        let mut cfg = Config::load(state.ctx.as_ref()).unwrap_or_default();
        let old = cfg.clone();
        cfg.current_location = value.clone();
        cfg.update_sync_timestamp_if_changed(&old);
        let _ = cfg.save(state.ctx.as_ref());
    }
    state.current_location = value.clone();
    state.mode = InputMode::Normal;
    state.reset_input();
    state.prompt_error = false;
    state.message = match &value {
        Some(v) => rust_i18n::t!("current_location_saved", name = v.as_str()).to_string(),
        None => rust_i18n::t!("current_location_cleared").to_string(),
    };
}

/// Delete a journal page (task) and clear the editing pointer if it targeted it.
fn delete_journal_page(state: &mut AppState, uid: String, action_tx: &Sender<Action>) {
    dispatch_intent_tui(
        state,
        AppIntent::DeleteTaskTree { uid: uid.clone() },
        action_tx,
    );
    if state.journal_editing_uid.as_deref() == Some(uid.as_str()) {
        state.journal_editing_uid = None;
    }
}

/// Common alarm action handler: applies the alarm mutation, clears the alarm UI,
/// refreshes the view, and spawns a persist task. `extra` runs between clearing
/// the alarm and refreshing (e.g. mode reset for custom snooze).
fn handle_alarm_action(
    state: &mut AppState,
    task_uid: &str,
    alarm_uid: &str,
    action_tx: &Sender<Action>,
    f: impl FnOnce(&mut Task, &str) -> bool,
    extra: impl FnOnce(&mut AppState),
) -> bool {
    if let Some((t, _)) = state.store.get_task_mut(task_uid)
        && f(t, alarm_uid)
    {
        state.edit_generation = state.edit_generation.wrapping_add(1);
        t.sequence += 1;
        let cloned = t.clone();
        state.active_alarm = None;
        extra(state);
        state.refresh_filtered_view();
        update_alarms(state);
        send_persist_batch(action_tx, vec![crate::journal::Action::Update(cloned)]);
        true
    } else {
        false
    }
}

fn is_redo(key: &KeyEvent) -> bool {
    (matches!(key.code, KeyCode::Char('y') | KeyCode::Char('Y'))
        && key.modifiers.contains(KeyModifiers::CONTROL))
        || (matches!(key.code, KeyCode::Char('z') | KeyCode::Char('Z'))
            && key.modifiers.contains(KeyModifiers::CONTROL)
            && key.modifiers.contains(KeyModifiers::SHIFT))
}

fn handle_text_undo(state: &mut AppState) {
    if let Some(prev) = state.text_history.pop_undo(state.input_buffer.clone()) {
        state.input_buffer = prev;
        state.cursor_position = state.input_buffer.chars().count();
    }
}

fn handle_text_redo(state: &mut AppState) {
    if let Some(next) = state.text_history.pop_redo(state.input_buffer.clone()) {
        state.input_buffer = next;
        state.cursor_position = state.input_buffer.chars().count();
    }
}

fn get_available_actions(state: &AppState, task: &Task) -> Vec<crate::config::TaskAction> {
    use crate::config::TaskAction;
    let mut actions = Vec::new();
    let is_done_or_cancelled =
        task.status.is_done() || task.status == crate::model::TaskStatus::Cancelled;
    let is_paused = task.is_paused();

    let has_info = !task.description.is_empty()
        || !task.dependencies.is_empty()
        || !task.related_to.is_empty()
        || task.has_blocking_tasks
        || task.has_related_tasks
        || task.parent_uid.is_some()
        || !task.sessions.is_empty()
        || task.time_spent_seconds > 0
        || task.created_date().is_some()
        || task.last_modified_date().is_some()
        || task.goal.is_some()
        || task.rrule.is_some();

    for &action in TaskAction::ALL {
        if task.is_note
            && matches!(
                action,
                crate::config::TaskAction::ToggleTimer
                    | crate::config::TaskAction::StopTimer
                    | crate::config::TaskAction::AddSession
                    | crate::config::TaskAction::CompleteAndShift
            )
        {
            continue;
        }

        let available = match action {
            TaskAction::Move => {
                let count = state
                    .calendars
                    .iter()
                    .filter(|c| !state.disabled_calendars.contains(&c.href))
                    .count();
                count > 1
            }
            TaskAction::OpenUrl => task.url.is_some(),
            TaskAction::CopyUrl => task.first_url().is_some(),
            TaskAction::DeleteTree => task.has_subtasks,
            TaskAction::Restore => task.calendar_href == crate::storage::LOCAL_TRASH_HREF,
            TaskAction::OpenCoordinates => task.geo.is_some(),
            TaskAction::OpenLocations => task.tree_location_count > 1,
            TaskAction::ToggleDetails => has_info,
            TaskAction::CompleteAndShift => {
                task.rrule.is_some() && !is_done_or_cancelled && !task.is_relative_recurrence()
            }
            TaskAction::EditTree => true,
            TaskAction::TogglePin => true,
            TaskAction::Promote => task.parent_uid.is_some(),
            TaskAction::Yank => state.yanked_uid.is_none(),
            TaskAction::StopTimer => {
                task.status == crate::model::TaskStatus::InProcess || is_paused
            }
            TaskAction::ToggleTimer | TaskAction::AddSession | TaskAction::Cancel => {
                !is_done_or_cancelled
            }
            TaskAction::EndRecurrence => task.rrule.is_some() && !is_done_or_cancelled,
            _ => true,
        };
        if available {
            actions.push(action);
        }
    }
    actions
}

fn update_action_menu_filter(state: &mut AppState) {
    let filter = state.action_filter.to_lowercase();
    state.action_menu_items = state
        .available_actions
        .iter()
        .copied()
        .filter(|a| {
            if filter.is_empty() {
                return true;
            }
            let label = a.label().to_lowercase();
            let matches_alias = a.search_aliases().contains(&filter.as_str());
            label.contains(&filter) || matches_alias
        })
        .collect();
    state.action_selection_state.select(Some(0));
}

fn open_action_menu(state: &mut AppState) {
    if let Some(task) = state.get_selected_task() {
        let actions = get_available_actions(state, task);
        if !actions.is_empty() {
            state.available_actions = actions.clone();
            state.action_menu_items = actions;
            state.action_selection_state.select(Some(0));
            state.action_filter.clear();
            state.mode = InputMode::ActionMenu;
            state.message = format!(" {} ", rust_i18n::t!("actions"));
        }
    }
}

/// Collect all relationship/wiki-link/URL items for the selected task.
/// Returns true if the relationship browser was opened, false if there was
/// nothing to browse (or no task selected).
fn open_relationship_browser(state: &mut AppState) -> bool {
    let task = match state.get_selected_task() {
        Some(t) => t.clone(),
        None => return false,
    };

    let mut items = Vec::new();

    if let Some(p_uid) = &task.parent_uid {
        let name = state
            .store
            .get_summary(p_uid)
            .unwrap_or_else(|| "Unknown task".to_string());
        items.push((
            p_uid.clone(),
            format!("[Parent] {}", name),
            "parent".to_string(),
        ));
    }

    for dep_uid in &task.dependencies {
        let name = state
            .store
            .get_summary(dep_uid)
            .unwrap_or_else(|| "Unknown task".to_string());
        let is_done = state.store.is_task_done(dep_uid).unwrap_or(false);
        let check = if is_done { "[x]" } else { "[ ]" };
        items.push((
            dep_uid.clone(),
            format!("[Blocked by] {} {}", check, name),
            "dependency".to_string(),
        ));
    }

    for related_uid in &task.related_to {
        let name = state
            .store
            .get_summary(related_uid)
            .unwrap_or_else(|| "Unknown task".to_string());
        items.push((
            related_uid.clone(),
            format!("[Related to] {}", name),
            "related_to".to_string(),
        ));
    }

    let incoming_related = state.store.get_tasks_related_to(&task.uid);
    for (related_uid, related_name) in incoming_related {
        items.push((
            related_uid.clone(),
            format!("[Related from] {}", related_name),
            "related_from".to_string(),
        ));
    }

    let blocking_tasks = state.store.get_tasks_blocking(&task.uid);
    for (blocking_uid, blocking_name) in blocking_tasks {
        items.push((
            blocking_uid.clone(),
            format!("[Blocking] {}", blocking_name),
            "blocking".to_string(),
        ));
    }

    let mut text = task.summary.clone();
    text.push(' ');
    text.push_str(&task.description);

    let mut seen = std::collections::HashSet::new();
    let mut start = 0;
    while let Some(idx) = text[start..].find("[[") {
        let abs_start = start + idx;
        if let Some(end_idx) = text[abs_start..].find("]]") {
            let link = &text[abs_start + 2..abs_start + end_idx];
            if seen.insert(link.to_string()) {
                items.push((
                    format!("[[{link}]]"),
                    format!("[Link] {}", link),
                    "wiki_link".to_string(),
                ));
            }
            start = abs_start + end_idx + 2;
        } else {
            break;
        }
    }

    let mut start = 0;
    while let Some(idx) = text[start..].find("http") {
        let abs_start = start + idx;
        let mut end_idx = abs_start;
        for c in text[abs_start..].chars() {
            if c.is_whitespace() || c == ']' || c == ')' {
                break;
            }
            end_idx += c.len_utf8();
        }
        if end_idx > abs_start {
            let link = &text[abs_start..end_idx];
            if seen.insert(link.to_string()) {
                items.push((
                    link.to_string(),
                    format!("[URL] {}", link),
                    "url".to_string(),
                ));
            }
            start = end_idx;
        } else {
            break;
        }
    }

    if items.is_empty() {
        state.message = rust_i18n::t!("error_no_related_tasks").to_string();
        false
    } else {
        state.relationship_items = items;
        state.relationship_selection_state.select(Some(0));
        state.mode = InputMode::RelationshipBrowsing;
        state.message = format!("{} (Del/x: Remove)", rust_i18n::t!("tui_select_task_jump"));
        true
    }
}

/// Writes the tree's waypoints as a GPX file in the cache dir and opens it,
/// setting the status message accordingly.
fn open_tree_locations_gpx(state: &mut AppState, uid: &str) {
    let waypoints = state.store.get_tree_waypoints(uid);
    let mut gpx_string = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<gpx version=\"1.1\" creator=\"Cfait\" xmlns=\"http://www.topografix.com/GPX/1/1\">\n",
    );
    for (name, geo) in waypoints {
        let parts: Vec<&str> = geo.split(',').collect();
        if parts.len() >= 2 {
            let escaped_name = name
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            gpx_string.push_str(&format!(
                "  <wpt lat=\"{}\" lon=\"{}\"><name>{}</name></wpt>\n",
                parts[0].trim(),
                parts[1].trim(),
                escaped_name
            ));
        }
    }
    gpx_string.push_str("</gpx>");

    if let Ok(cache_dir) = state.ctx.get_cache_dir() {
        let path = cache_dir.join(format!("locations_{}.gpx", uuid::Uuid::new_v4()));
        if std::fs::write(&path, gpx_string).is_ok() {
            crate::system::open_url(&path.to_string_lossy());
            state.message = rust_i18n::t!("action_open_locations").to_string();
        } else {
            state.message = rust_i18n::t!("error_write_gpx").to_string();
        }
    }
}

async fn execute_task_action(
    state: &mut AppState,
    action: crate::config::TaskAction,
    task: &Task,
    action_tx: &Sender<Action>,
) {
    use crate::config::TaskAction::*;
    let uid = task.uid.clone();
    let config = Config::load(state.ctx.as_ref()).unwrap_or_default();
    let mut intent = None;

    match action {
        OpenUrl => {
            if let Some(url) = &task.url {
                crate::system::open_url(url);
                state.message = rust_i18n::t!("open_url").to_string();
            }
        }
        CopyUrl => {
            if let Some(url) = task.first_url() {
                use base64::Engine;
                let b64 = base64::engine::general_purpose::STANDARD.encode(&url);
                print!("\x1b]52;c;{}\x07", b64);
                use std::io::Write;
                let _ = std::io::stdout().flush();
                state.message = rust_i18n::t!("copied_to_clipboard").to_string();
            }
        }
        OpenCoordinates => {
            if let Some(geo) = &task.geo {
                crate::system::open_url(&format!("geo:{}", geo));
                state.message = rust_i18n::t!("open_coordinates").to_string();
            }
        }
        OpenLocations => {
            open_tree_locations_gpx(state, &uid);
        }
        ToggleDetails => {
            state.mode = InputMode::ViewingDetails;
            state.details_scroll = 0;
            state.message = rust_i18n::t!("tui_view_details_help").to_string();
        }
        CompleteAndShift => {
            celebrate_completion_bell(state, &uid);
            intent = Some(AppIntent::ToggleTaskShift { uid });
        }
        ToggleTimer => {
            if task.status == crate::model::TaskStatus::InProcess {
                intent = Some(AppIntent::PauseTask { uid });
            } else {
                intent = Some(AppIntent::StartTask { uid });
            }
        }
        StopTimer => {
            intent = Some(AppIntent::StopTask { uid });
        }
        AddSession => {
            state.mode = InputMode::AddingSession;
            state.reset_input();
            state.message = format!(
                "{} ({} {}):",
                rust_i18n::t!("tui_log_time_prompt", name = task.summary.clone()),
                rust_i18n::t!("eg"),
                random_session_example()
            );
        }
        IncreasePriority => {
            intent = Some(AppIntent::ChangePriority { uid, delta: 1 });
        }
        DecreasePriority => {
            intent = Some(AppIntent::ChangePriority { uid, delta: -1 });
        }
        Edit => {
            let smart_string = task.to_smart_string();
            state.input_buffer = smart_string;
            state.cursor_position = state.input_buffer.chars().count();
            state.editing_uid = Some(uid);
            state.mode = InputMode::Editing;
        }
        EditTree => {
            let desc = crate::model::extractor::serialize_task_tree(
                &state.store,
                &uid,
                &state.calendars,
                task.is_journal,
            );
            match run_external_editor(&desc, state.ctx.as_ref()) {
                Ok(Some(new_desc)) => {
                    if new_desc != desc {
                        let config = Config::load(state.ctx.as_ref()).unwrap_or_default();
                        let def_time = chrono::NaiveTime::parse_from_str(
                            &config.default_reminder_time,
                            "%H:%M",
                        )
                        .ok();
                        let is_journal = task.is_journal;
                        let sync_options = crate::store::SyncTreeOptions {
                            aliases: &state.tag_aliases,
                            default_reminder_time: def_time,
                            trash_retention_days: config.trash_retention_days,
                            calendars: &state.calendars,
                        };
                        match state.store.sync_tree_from_markdown(
                            &uid,
                            &new_desc,
                            &sync_options,
                            is_journal,
                            true, // tree_view: the buffer is the whole tree
                        ) {
                            Ok((actions, warnings, _mints)) => {
                                if !warnings.is_empty() {
                                    for w in warnings {
                                        log::warn!("Dependency resolution: {}", w);
                                    }
                                }
                                state.refresh_filtered_view();
                                send_persist_batch(action_tx, actions);
                            }
                            Err(e) => {
                                state.message = e;
                            }
                        }
                    }
                    state.needs_redraw = true;
                }
                Ok(None) => {
                    // Fallback to built-in editor
                    state.input_buffer = desc;
                    state.cursor_position = state.input_buffer.chars().count();
                    state.edit_scroll_offset = 0;
                    state.edit_scroll_x = 0;
                    state.editing_tree_uid = Some(uid.clone());
                    state.mode = InputMode::EditingTree(uid);
                }
                Err(e) => {
                    state.message = e;
                    // Fallback to built-in editor
                    state.input_buffer = desc;
                    state.cursor_position = state.input_buffer.chars().count();
                    state.edit_scroll_offset = 0;
                    state.edit_scroll_x = 0;
                    state.editing_tree_uid = Some(uid.clone());
                    state.mode = InputMode::EditingTree(uid);
                    state.needs_redraw = true;
                }
            }
        }
        Yank => {
            // Yanking the already-yanked task clears the yank state.
            if state.yanked_uid.as_deref() == Some(uid.as_str()) {
                state.yanked_uid = None;
                state.yank_lock_active = false;
                state.message = rust_i18n::t!("yank_cleared").to_string();
                state.needs_redraw = true;
            } else {
                let summary = task.summary.clone();
                let text = if task.description.is_empty() {
                    task.to_smart_string()
                } else {
                    format!("{}\n\n{}", task.to_smart_string(), task.description)
                };
                state.yanked_uid = Some(uid);
                use base64::Engine;
                let b64 = base64::engine::general_purpose::STANDARD.encode(text);
                print!("\x1b]52;c;{}\x07", b64);
                use std::io::Write;
                let _ = std::io::stdout().flush();
                state.message = rust_i18n::t!("yanked_and_copied", summary = summary).to_string();
            }
        }
        TogglePin => {
            intent = Some(AppIntent::TogglePin { uid });
        }
        CreateSubtask => {
            state.input_buffer = task.initial_child_input();
            state.cursor_position = state.input_buffer.chars().count();
            state.mode = InputMode::Creating;
            state.creating_with_desc = false;
            state.new_task_title.clear();
            state.creating_child_of = Some(uid);
            state.message = rust_i18n::t!("new_child_of", name = task.summary.clone()).to_string();
        }
        DuplicateTree => {
            intent = Some(AppIntent::DuplicateTaskTree { uid });
        }
        Promote => {
            intent = Some(AppIntent::RemoveParent { uid });
        }
        Move => {
            let current_href = task.calendar_href.clone();
            let has_subtasks = task.has_subtasks;
            state.move_targets = state.move_targets_for(&current_href, has_subtasks);
            if !state.move_targets.is_empty() {
                state.move_selection_state.select(Some(0));
                state.mode = InputMode::Moving;
                state.moving_tree = has_subtasks;
                state.moving_task_uid = Some(uid);
                state.message = if has_subtasks {
                    format!(
                        "{} ({})",
                        rust_i18n::t!("tui_select_calendar_prompt"),
                        rust_i18n::t!("tui_move_toggle")
                    )
                } else {
                    rust_i18n::t!("tui_select_calendar_prompt").to_string()
                };
            }
        }
        Cancel => {
            intent = Some(AppIntent::CancelTask { uid });
        }
        EndRecurrence => {
            intent = Some(AppIntent::EndRecurrence { uid });
        }
        Delete => {
            intent = Some(AppIntent::DeleteTask { uid });
        }
        DeleteTree => {
            intent = Some(AppIntent::DeleteTaskTree { uid });
        }
        Restore => {
            intent = Some(AppIntent::RestoreTaskTree { uid });
        }
        Focus => {
            intent = Some(AppIntent::FocusTaskTree { uid: Some(uid) });
        }
        CompleteTree => {
            celebrate_completion_bell(state, &uid);
            intent = Some(AppIntent::CompleteTree { uid });
        }
        BrowseRelations => {
            open_relationship_browser(state);
        }
    }

    if let Some(i) = intent {
        let actions = state.apply_task_intent(&i, &config);
        state.refresh_filtered_view();
        if !actions.is_empty() {
            send_persist_batch(action_tx, actions);
        }
    }
}

fn open_config_in_editor(ctx: &dyn crate::context::AppContext) -> Result<(), String> {
    let config_path = Config::get_path_string(ctx).map_err(|e| e.to_string())?;

    let path = std::path::Path::new(&config_path);
    if !path.exists() {
        let default_cfg = Config::default();
        let _ = default_cfg.save(ctx);
    }

    let config = Config::load(ctx).unwrap_or_default();
    let mut editor_cmd = None;
    if config.description_editor == "builtin" {
        // Fallback to system editor for TOML
    } else if !config.description_editor.is_empty() {
        editor_cmd = Some(config.description_editor.clone());
    }

    if editor_cmd.is_none() {
        if let Ok(v) = std::env::var("VISUAL")
            && !v.is_empty()
        {
            editor_cmd = Some(v);
        }
        if editor_cmd.is_none()
            && let Ok(e) = std::env::var("EDITOR")
            && !e.is_empty()
        {
            editor_cmd = Some(e);
        }
    }
    let cmd = editor_cmd.unwrap_or_else(|| "nano".to_string());

    let _ = crossterm::execute!(std::io::stdout(), crossterm::terminal::LeaveAlternateScreen);
    let _ = crossterm::terminal::disable_raw_mode();

    #[cfg(target_os = "windows")]
    let status = std::process::Command::new("cmd")
        .arg("/C")
        .arg(format!("{} \"{}\"", cmd, config_path))
        .status();

    #[cfg(not(target_os = "windows"))]
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("{} \"{}\"", cmd, config_path))
        .status();

    let _ = crossterm::terminal::enable_raw_mode();
    let _ = crossterm::execute!(
        std::io::stdout(),
        crossterm::terminal::EnterAlternateScreen,
        crossterm::event::EnableMouseCapture,
        crossterm::terminal::Clear(crossterm::terminal::ClearType::All)
    );

    let success = status.map(|s| s.success()).unwrap_or(false);
    if !success {
        return Err(format!("Failed to open editor '{}'", cmd));
    }

    Ok(())
}

fn run_external_editor(
    initial_content: &str,
    ctx: &dyn crate::context::AppContext,
) -> Result<Option<String>, String> {
    let config = Config::load(ctx).unwrap_or_default();
    let mut editor_cmd = None;
    if config.description_editor == "builtin" {
        return Ok(None); // Fallback to builtin
    } else if !config.description_editor.is_empty() {
        editor_cmd = Some(config.description_editor.clone());
    } else {
        if let Ok(v) = std::env::var("VISUAL")
            && !v.is_empty()
        {
            editor_cmd = Some(v);
        }
        if editor_cmd.is_none()
            && let Ok(e) = std::env::var("EDITOR")
            && !e.is_empty()
        {
            editor_cmd = Some(e);
        }
    }

    if let Some(cmd) = editor_cmd {
        let uuid = uuid::Uuid::new_v4();
        let path = std::env::temp_dir().join(format!("cfait_desc_{}.md", uuid));
        if std::fs::write(&path, initial_content.as_bytes()).is_ok() {
            let _ =
                crossterm::execute!(std::io::stdout(), crossterm::terminal::LeaveAlternateScreen);
            let _ = crossterm::terminal::disable_raw_mode();

            #[cfg(target_os = "windows")]
            let status = std::process::Command::new("cmd")
                .arg("/C")
                .arg(format!("{} \"{}\"", cmd, path.display()))
                .status();

            #[cfg(not(target_os = "windows"))]
            let status = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("{} \"{}\"", cmd, path.display()))
                .status();

            let _ = crossterm::terminal::enable_raw_mode();
            let _ = crossterm::execute!(
                std::io::stdout(),
                crossterm::terminal::EnterAlternateScreen,
                crossterm::event::EnableMouseCapture,
                crossterm::terminal::Clear(crossterm::terminal::ClearType::All)
            );

            let success = status.map(|s| s.success()).unwrap_or(false);

            if success {
                if let Ok(new_desc) = std::fs::read_to_string(&path) {
                    let _ = std::fs::remove_file(&path);
                    return Ok(Some(new_desc.trim_end().to_string()));
                }
            } else {
                let _ = std::fs::remove_file(&path);
                return Err(format!(
                    "Failed to run editor '{}', falling back to builtin.",
                    cmd
                ));
            }
        } else {
            return Err("Failed to create temp file for external editor.".to_string());
        }
    }

    Ok(None)
}

/// Syncs a journal entry's full tree from markdown, the same way the GUI's
/// `flush_journal_save` does: checkboxes become subtasks, re-pasted content
/// is matched by summary, and removed children are soft-deleted.
fn sync_journal_tree(
    state: &mut AppState,
    uid: &str,
    markdown: &str,
) -> Result<Vec<crate::journal::Action>, String> {
    let config = Config::load(state.ctx.as_ref()).unwrap_or_default();
    let def_time = NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M").ok();
    let sync_options = crate::store::SyncTreeOptions {
        aliases: &state.tag_aliases,
        default_reminder_time: def_time,
        trash_retention_days: config.trash_retention_days,
        calendars: &state.calendars,
    };
    state.edit_generation = state.edit_generation.wrapping_add(1);
    match state
        .store
        .sync_tree_from_markdown(uid, markdown, &sync_options, true, false)
    {
        Ok((actions, warnings, _mints)) => {
            if !warnings.is_empty() {
                for w in &warnings {
                    log::warn!("Dependency resolution: {}", w);
                }
            }
            Ok(actions)
        }
        Err(e) => Err(e),
    }
}

fn save_description(state: &mut AppState, action_tx: &Sender<Action>) {
    if state.sidebar_mode == SidebarMode::Journal
        && !state.creating_with_desc
        && state.editing_tree_uid.is_none()
        && state.journal_editing_uid.is_none()
        && state.editing_uid.is_none()
    {
        let new_text = state.input_buffer.clone();
        let target_href = state
            .active_cal_href
            .clone()
            .filter(|href| state.local_mode_enabled || !href.starts_with("local://"))
            .or_else(|| {
                state
                    .get_filtered_calendars()
                    .first()
                    .map(|c| c.href.clone())
            })
            .unwrap_or_else(|| crate::storage::LOCAL_CALENDAR_HREF.to_string());

        let existing_opt = state
            .store
            .get_journal_entry(&target_href, state.journal_date)
            .cloned();
        let mut actions = Vec::new();

        if let Some(existing) = existing_opt {
            if new_text.trim().is_empty() {
                state.edit_generation = state.edit_generation.wrapping_add(1);
                let _ = state.store.delete_task(&existing.uid);
                actions.push(crate::journal::Action::Delete(existing));
            } else {
                match sync_journal_tree(state, &existing.uid, &new_text) {
                    Ok(sync_actions) => actions = sync_actions,
                    Err(e) => {
                        // Keep the buffer and stay in the editor so the text
                        // is not lost.
                        state.message = e;
                        return;
                    }
                }
            }
        } else if !new_text.trim().is_empty() {
            let mut new_journal = crate::model::Task::new("", &state.tag_aliases, None);
            new_journal.is_journal = true;
            new_journal.calendar_href = target_href;
            new_journal.dtstart = Some(crate::model::DateType::AllDay(state.journal_date));
            // Storage stays Gregorian: the summary is the daily note's synced
            // identity; the displayed title is derived from the date at render
            // time, so it follows the active system on every device.
            new_journal.summary = crate::model::calendar::format_ymd(
                state.journal_date,
                crate::config::CalendarSystem::Gregorian,
            );
            state.edit_generation = state.edit_generation.wrapping_add(1);
            let new_uid = new_journal.uid.clone();
            state.store.add_task(new_journal.clone());
            actions.push(crate::journal::Action::Create(new_journal));
            match sync_journal_tree(state, &new_uid, &new_text) {
                Ok(sync_actions) => actions.extend(sync_actions),
                Err(e) => {
                    // Roll back the just-created entry and keep the buffer.
                    let _ = state.store.delete_task(&new_uid);
                    state.message = e;
                    return;
                }
            }
        }

        if !actions.is_empty() {
            send_persist_batch(action_tx, actions);
        }
        state.mode = InputMode::Normal;
        state.reset_input();
        state.refresh_filtered_view();
        return;
    }

    if let InputMode::EditingTree(ref uid) = state.mode {
        let uid = uid.clone();
        let config = Config::load(state.ctx.as_ref()).unwrap_or_default();
        let def_time = NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M").ok();

        let is_journal = state
            .store
            .get_task_ref(&uid)
            .map(|t| t.is_journal)
            .unwrap_or(false);
        let sync_options = crate::store::SyncTreeOptions {
            aliases: &state.tag_aliases,
            default_reminder_time: def_time,
            trash_retention_days: config.trash_retention_days,
            calendars: &state.calendars,
        };
        state.edit_generation = state.edit_generation.wrapping_add(1);
        match state.store.sync_tree_from_markdown(
            &uid,
            &state.input_buffer,
            &sync_options,
            is_journal,
            true, // tree_view: the buffer is the whole tree
        ) {
            Ok((actions, warnings, _mints)) => {
                if !warnings.is_empty() {
                    for w in warnings {
                        log::warn!("Dependency resolution: {}", w);
                    }
                }
                state.refresh_filtered_view();
                state.mode = InputMode::Normal;
                state.reset_input();
                state.editing_tree_uid = None;
                send_persist_batch(action_tx, actions);
            }
            Err(e) => {
                state.message = e;
            }
        }
        return;
    }

    if state.creating_with_desc {
        let desc_text = state.input_buffer.clone();
        let mut parent_media = std::collections::HashMap::new();

        let (clean_input_1, new_goals) =
            crate::model::parser::extract_inline_goals(&state.new_task_title);
        let (clean_input, new_aliases) =
            crate::model::parser::extract_inline_aliases(&clean_input_1);

        let mut config_changed = false;

        if !new_goals.is_empty() {
            for (k, v) in new_goals {
                state.goals.insert(k, v);
            }
            config_changed = true;
        }

        if !new_aliases.is_empty() {
            for (k, v) in &new_aliases {
                state.tag_aliases.insert(k.clone(), v.clone());
            }
            config_changed = true;
        }

        if config_changed && let Ok(mut cfg) = Config::load(state.ctx.as_ref()) {
            let old = cfg.clone();
            cfg.tag_aliases = state.tag_aliases.clone();
            cfg.goals = state.goals.clone();
            cfg.update_sync_timestamp_if_changed(&old);
            let _ = cfg.save(state.ctx.as_ref());
        }

        let config = Config::load(state.ctx.as_ref()).unwrap_or_default();
        let def_time =
            chrono::NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M").ok();

        let mut parent = Task::new(&clean_input, &state.tag_aliases, def_time);

        // Extract the description with the parent's semantics: a flat
        // document (a journal page or an is:flat/is:doc task) only turns
        // explicit items into subtasks, while a plain task also turns list
        // items and headings into subtasks.
        let (clean_desc, extracted) = crate::model::extractor::extract_markdown_tasks(
            &desc_text,
            parent.is_flat_doc(),
            &mut parent_media,
        );

        let warnings = state.store.resolve_dependencies(&mut parent);
        if !warnings.is_empty() {
            for w in warnings {
                log::warn!("Dependency resolution: {}", w);
            }
        }

        // Metadata-only input (e.g. a bare date) falls back to the raw input as
        // the summary, but a bare type token is not a title: leave the summary
        // empty so a page shows as untitled instead of "is:page".
        if parent.summary.trim().is_empty() && !clean_input.trim().is_empty() && !parent.is_journal
        {
            parent.summary = clean_input.clone();
        }
        if !clean_desc.is_empty() {
            if parent.description.is_empty() {
                parent.description = clean_desc;
            } else {
                parent.description.push_str(&format!("\n\n{}", clean_desc));
            }
        }
        // Pasted lines may carry the uid tags of unrelated existing tasks:
        // re-mint them so the new tree is a copy, never a hijack.
        let extracted = crate::model::extractor::remint_existing_uids(
            &state.store,
            &mut parent.description,
            extracted,
        );
        // A plain task stores prose only: the extracted lines live on as
        // child tasks, not as shadow text in the description. Flat documents
        // (journal pages, is:flat/is:doc tasks) keep their shadows.
        parent.description =
            crate::model::extractor::stored_description(&parent.description, parent.is_flat_doc());
        parent.inline_media = parent_media;
        parent.parent_uid = state.creating_child_of.clone();

        let Some(target_href) = state
            .active_cal_href
            .clone()
            .filter(|href| state.local_mode_enabled || !href.starts_with("local://"))
            .or_else(|| {
                state
                    .get_filtered_calendars()
                    .first()
                    .map(|c| c.href.clone())
            })
        else {
            state.message = if state.local_mode_enabled {
                rust_i18n::t!("error_no_calendar_available").to_string()
            } else {
                rust_i18n::t!("error_no_remote_calendar").to_string()
            };
            state.creating_with_desc = false;
            state.new_task_title.clear();
            state.mode = InputMode::Normal;
            state.reset_input();
            state.creating_child_of = None;
            return;
        };
        parent.calendar_href = target_href.clone();
        if let Some(target) = parent.target_collection.take() {
            parent.calendar_href =
                crate::model::resolve_collection(&target, &state.calendars, &parent.calendar_href);
        }
        let parent_href = parent.calendar_href.clone();

        let parent_uid = parent.uid.clone();

        let mut resolved_props = std::collections::HashMap::new();
        resolved_props.insert(
            parent_uid.clone(),
            (
                parent.categories.clone(),
                parent.locations.clone(),
                parent.priority,
            ),
        );

        state.edit_generation = state.edit_generation.wrapping_add(1);
        state.store.add_task(parent.clone());

        send_persist_batch(action_tx, vec![crate::journal::Action::Create(parent)]);

        for ext in extracted {
            let mut sub = Task::new(&ext.raw_text, &state.tag_aliases, def_time);
            sub.uid = ext.uid;

            let p_uid_str = ext.parent_uid.clone().unwrap_or_else(|| parent_uid.clone());
            if let Some((p_cats, p_loc, p_prio)) = resolved_props.get(&p_uid_str) {
                sub.inherit_properties(p_cats, p_loc, *p_prio);
            }
            resolved_props.insert(
                sub.uid.clone(),
                (sub.categories.clone(), sub.locations.clone(), sub.priority),
            );

            let warnings = state.store.resolve_dependencies(&mut sub);
            if !warnings.is_empty() {
                for w in warnings {
                    log::warn!("Dependency resolution: {}", w);
                }
            }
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
            sub.calendar_href = if let Some(target) = sub.target_collection.take() {
                crate::model::resolve_collection(&target, &state.calendars, &parent_href)
            } else {
                parent_href.clone()
            };
            if let Some(pc) = ext.percent_complete {
                sub.percent_complete = Some(pc);
            }
            // Journal components are never serialized with a checkbox and are
            // never notes, so `ext.is_note` is noise for them.
            if !sub.is_journal {
                sub.is_note = ext.is_note;
            }

            state.store.add_task(sub.clone());
            send_persist_batch(action_tx, vec![crate::journal::Action::Create(sub)]);
        }

        state.refresh_filtered_view();
        update_alarms(state);
        if let Some(idx) = state.find_task_index_by_uid(&parent_uid) {
            state.list_state.select(Some(idx));
        }

        state.creating_with_desc = false;
        state.new_task_title.clear();
        state.mode = InputMode::Normal;
        state.reset_input();
        state.creating_child_of = None;
    } else {
        // Standard Edit (Description only)
        let target_uid: Option<String> = state.editing_uid.clone();

        if let Some(uid) = target_uid {
            let desc_text = state.input_buffer.clone();
            let is_journal = state
                .store
                .get_task_ref(&uid)
                .map(|t| t.is_journal)
                .unwrap_or(false);

            let config = Config::load(state.ctx.as_ref()).unwrap_or_default();
            let def_time =
                chrono::NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M").ok();
            let sync_options = crate::store::SyncTreeOptions {
                aliases: &state.tag_aliases,
                default_reminder_time: def_time,
                trash_retention_days: config.trash_retention_days,
                calendars: &state.calendars,
            };

            state.edit_generation = state.edit_generation.wrapping_add(1);
            // The buffer holds the serialized subtree minus the root line
            // (child shadows render inline): reconcile it as a tree so
            // shadow-bound children update in place instead of duplicating,
            // and deleted lines soft-delete.
            match state.store.sync_tree_from_markdown(
                &uid,
                &desc_text,
                &sync_options,
                is_journal,
                false, // tree_view: the description editor is a document view
            ) {
                Ok((actions, warnings, _mints)) => {
                    for w in warnings {
                        log::warn!("Dependency resolution: {}", w);
                    }
                    send_persist_batch(action_tx, actions);
                }
                Err(e) => {
                    state.message = e;
                }
            }

            state.refresh_filtered_view();
        }
        state.mode = InputMode::Normal;
        state.reset_input();
        state.editing_uid = None;
    }
}

/// Opens the journal entry (or the page attached to it) in the external
/// editor, using the open-page pointer as the target.
fn edit_journal_in_external_editor(state: &mut AppState, action_tx: &Sender<Action>) {
    edit_journal_description(state, action_tx, state.journal_editing_uid.clone());
}

/// Opens the page `page_uid` (or the daily entry when `None`) in the
/// external editor. The buffer holds the serialized document, so saving
/// round-trips through a document sync. If the text changed, it is saved
/// immediately; otherwise it is loaded into the buffer for in-TUI editing.
fn edit_journal_description(
    state: &mut AppState,
    action_tx: &Sender<Action>,
    page_uid: Option<String>,
) {
    let target_href = state
        .active_cal_href
        .clone()
        .filter(|href| state.local_mode_enabled || !href.starts_with("local://"))
        .or_else(|| {
            state
                .get_filtered_calendars()
                .first()
                .map(|c| c.href.clone())
        })
        .unwrap_or_else(|| crate::storage::LOCAL_CALENDAR_HREF.to_string());

    // A stale page pointer (the task disappeared, e.g. after a reload or
    // undo) falls back to the daily entry; when the state owns the pointer,
    // clear it so the sidebar highlight follows the fallback.
    let page_uid: Option<String> = match &page_uid {
        Some(uid) if state.store.get_task_ref(uid).is_some() => Some(uid.clone()),
        Some(uid) if Some(uid.as_str()) == state.journal_editing_uid.as_deref() => {
            state.journal_editing_uid = None;
            None
        }
        _ => None,
    };

    let desc = match &page_uid {
        Some(uid) => {
            crate::model::extractor::serialize_journal_document(&state.store, uid, &state.calendars)
        }
        None => {
            let entry = state
                .store
                .get_journal_entry(&target_href, state.journal_date);
            entry
                .map(|e| {
                    crate::model::extractor::serialize_journal_document(
                        &state.store,
                        &e.uid,
                        &state.calendars,
                    )
                })
                .unwrap_or_default()
        }
    };

    // Load the text into the buffer and enter the description mode: a page
    // saves through the standard description sync of its document, the
    // daily entry through the daily-note sync (empty deletes it).
    let enter_in_tui_edit = |state: &mut AppState, page_uid: Option<String>, text: &str| {
        state.input_buffer = text.to_string();
        state.cursor_position = state.input_buffer.chars().count();
        state.edit_scroll_offset = 0;
        state.edit_scroll_x = 0;
        state.editing_uid = page_uid;
        state.mode = InputMode::EditingDescription;
        state.needs_redraw = true;
    };

    match run_external_editor(&desc, state.ctx.as_ref()) {
        Ok(Some(new_desc)) => {
            if new_desc != desc {
                // Load what the external editor returned, not the original
                // buffer — saving the old text would discard the user's edit.
                enter_in_tui_edit(state, page_uid, &new_desc);
                save_description(state, action_tx);
            }
            state.needs_redraw = true;
        }
        Ok(None) => enter_in_tui_edit(state, page_uid, &desc),
        Err(e) => {
            state.message = e;
            enter_in_tui_edit(state, page_uid, &desc);
        }
    }
}

pub fn handle_app_event(state: &mut AppState, event: AppEvent, default_cal: &Option<String>) {
    // Ensure the [UNSYNCED] badge reflects the current journal state on every event
    state.unsynced_changes = !crate::journal::Journal::load(state.ctx.as_ref()).is_empty();
    match event {
        // The external-change reload itself is driven by the OfflineRefresh
        // action dispatched in mod.rs; here we just keep the badge fresh.
        AppEvent::ExternalChangeDetected => {}
        AppEvent::FullStateReloaded(results) => {
            if state.edit_generation == state.pending_refresh_generation {
                // Full replace: picks up external edits, deletions, and removed
                // calendars. Skipped if the user edited during the async load.
                state.store.clear();
                let filtered = results
                    .into_iter()
                    .filter(|(href, _)| state.local_mode_enabled || !href.starts_with("local://"))
                    .collect::<Vec<_>>();
                state.store.insert_many(filtered);
            }
            state.refresh_filtered_view();
            state.loading = false;
        }
        AppEvent::Status { key: _, human } => state.message = human,
        AppEvent::Error(s) => {
            state.message = format!("Error: {}", s);
            state.loading = false;
        }
        AppEvent::CalendarsLoaded(mut cals) => {
            if !state.local_mode_enabled {
                cals.retain(|c| !c.href.starts_with("local://"));
            }
            state.calendars = cals;
            state.sort_calendars(); // Explicitly sort before fallback selection

            if let Some(def) = default_cal
                && let Some(found) = state
                    .calendars
                    .iter()
                    .find(|c| c.name == *def || c.href == *def)
            {
                if state.hidden_calendars.contains(&found.href) {
                    state.hidden_calendars.remove(&found.href);
                }
                state.active_cal_href = Some(found.href.clone());
            }

            if state.active_cal_href.is_none() {
                state.active_cal_href = state
                    .calendars
                    .iter()
                    .find(|c| {
                        !state.hidden_calendars.contains(&c.href)
                            && !state.disabled_calendars.contains(&c.href)
                            && !crate::storage::is_system_calendar(&c.href)
                    })
                    .map(|c| c.href.clone())
                    .or_else(|| {
                        if state.local_mode_enabled {
                            Some(LOCAL_CALENDAR_HREF.to_string())
                        } else {
                            None
                        }
                    });
            }
            state.refresh_filtered_view();
        }
        AppEvent::TasksLoaded(results) => {
            if state.edit_generation == state.pending_refresh_generation {
                let filtered = results
                    .into_iter()
                    .filter(|(href, _)| state.local_mode_enabled || !href.starts_with("local://"))
                    .collect::<Vec<_>>();
                state.store.insert_many(filtered);
            }
            state.refresh_filtered_view();
            state.loading = false;
        }
        AppEvent::TaskSynced(sync_task) => {
            if let Some((existing, _)) = state.store.get_task_mut(&sync_task.uid) {
                existing.href = sync_task.href.clone();
                existing.etag = sync_task.etag.clone();
                if sync_task.sequence > existing.sequence {
                    existing.sequence = sync_task.sequence;
                }
            } else if sync_task.summary.ends_with("(Conflict Copy)") {
                state.store.add_task(*sync_task);
                state.refresh_filtered_view();
            }
        }
        AppEvent::ConfigUpdated(cfg) => {
            state.tag_aliases = cfg.tag_aliases.clone();
            state.goals = cfg.goals.clone();
            // Keep the UI's view of local mode in sync with the config the
            // network actor just used for its reload.
            state.local_mode_enabled = cfg.enable_local_mode;
            state.show_calendars_tab = cfg.show_calendars_tab;
            state.show_tags_tab = cfg.show_tags_tab;
            state.show_locations_tab = cfg.show_locations_tab;
            state.show_goals_tab = cfg.show_goals_tab;
            state.show_journal_tab = cfg.show_journal_tab;

            state.verify_sidebar_mode();
            state.hide_completed = cfg.hide_completed;
            state.hide_fully_completed_tags = cfg.hide_fully_completed_tags;
            state.hide_aliases_in_sidebar = cfg.hide_aliases_in_sidebar;
            state.current_location = cfg.current_location.clone();
            state.show_inline_descriptions = cfg.show_inline_descriptions;
            state.dim_future_tasks = cfg.dim_future_tasks;
            state.sort_cutoff_days = cfg.sort_cutoff_days;
            state.sort_standard_by_priority = cfg.sort_standard_by_priority;
            state.paused_sort_behavior = cfg.paused_sort_behavior;
            state.sort_tiebreak_recent = cfg.sort_tiebreak_recent;
            state.urgent_days = cfg.urgent_days_horizon;
            state.urgent_prio = cfg.urgent_priority_threshold;
            state.default_priority = cfg.default_priority;
            state.start_grace_period_days = cfg.start_grace_period_days;
            state.snooze_short_mins = cfg.snooze_short_mins;
            state.snooze_long_mins = cfg.snooze_long_mins;
            state.show_priority_numbers = cfg.show_priority_numbers;
            state.quick_filter_term = cfg.quick_filter_term.clone();
            state.quick_filter_icon = cfg.quick_filter_icon.clone();
            state.show_quick_filter = cfg.show_quick_filter;
            state.theme = cfg.theme;
            state.refresh_filtered_view();
        }
    }

    // Load priority rendering toggle directly from config when events arrive
    if let Ok(cfg) = Config::load(state.ctx.as_ref()) {
        state.show_priority_numbers = cfg.show_priority_numbers;
        state.quick_filter_term = cfg.quick_filter_term.clone();
        state.quick_filter_icon = cfg.quick_filter_icon.clone();
        state.show_quick_filter = cfg.show_quick_filter;

        state.show_calendars_tab = cfg.show_calendars_tab;
        state.show_tags_tab = cfg.show_tags_tab;
        state.show_locations_tab = cfg.show_locations_tab;
        state.show_goals_tab = cfg.show_goals_tab;
        state.show_journal_tab = cfg.show_journal_tab;

        let old_mode = state.sidebar_mode;
        let valid = match state.sidebar_mode {
            SidebarMode::Calendars => state.show_calendars_tab,
            SidebarMode::Categories => state.show_tags_tab,
            SidebarMode::Locations => state.show_locations_tab,
            SidebarMode::Goals => state.show_goals_tab,
            SidebarMode::Journal => state.show_journal_tab,
        };
        if !valid {
            state.sidebar_mode = if state.show_calendars_tab {
                SidebarMode::Calendars
            } else if state.show_tags_tab {
                SidebarMode::Categories
            } else if state.show_locations_tab {
                SidebarMode::Locations
            } else if state.show_goals_tab {
                SidebarMode::Goals
            } else {
                SidebarMode::Journal
            };
        }
        state.normalize_focus();
        if state.sidebar_mode != old_mode {
            state.needs_redraw = true;
        }
    }
}

// Helper to notify the alarm system of local changes immediately
fn update_alarms(state: &AppState) {
    if let Some(tx) = &state.alarm_actor_tx {
        // Exclude settings-disabled calendars so the alarm actor
        // never fires for them (issue #121). Calendars merely
        // hidden/untoggled in the collections tab keep their alarms.
        let all = state
            .store
            .calendars
            .iter()
            .filter(|(href, _)| !state.disabled_calendars.contains(*href))
            .flat_map(|(_, m)| m.values())
            .cloned()
            .collect();
        let _ = tx.try_send(SystemEvent::UpdateTasks(all));
    }
}

/// Interpret a submitted buffer as a `:command` (`:undo`, `:redo`,
/// `:empty-trash`, `:delete-all`, `:login`, `:settings`). Returns `true` when
/// a command was dispatched and the caller must stop processing. Both the
/// create and edit flows dispatch commands, mirroring the GUI's shared input.
fn try_dispatch_command(
    state: &mut AppState,
    action_tx: &Sender<Action>,
    clean_input: &str,
) -> bool {
    let trimmed = clean_input.trim();
    if !(trimmed.starts_with(':') && !trimmed.contains(' ')) {
        return false;
    }
    match trimmed.to_lowercase().as_str() {
        ":undo" => {
            if let Some(record) = state.undo_history.pop_undo() {
                state.edit_generation = state.edit_generation.wrapping_add(1);
                state.store.apply_actions(&record.reverse);
                state.undo_history.push_redo(record.clone());
                state.refresh_filtered_view();

                if let Some(uid) = &record.primary_uid
                    && let Some(idx) = state.find_task_index_by_uid(uid)
                {
                    state.list_state.select(Some(idx));
                }

                send_persist_batch(action_tx, record.reverse);
                state.message =
                    rust_i18n::t!("task_action_undone", desc = record.description).to_string();
            }
        }
        ":redo" => {
            if let Some(record) = state.undo_history.pop_redo() {
                state.edit_generation = state.edit_generation.wrapping_add(1);
                state.store.apply_actions(&record.forward);
                state.undo_history.push_undo(record.clone());
                state.refresh_filtered_view();

                if let Some(uid) = &record.primary_uid
                    && let Some(idx) = state.find_task_index_by_uid(uid)
                {
                    state.list_state.select(Some(idx));
                }

                send_persist_batch(action_tx, record.forward);
                state.message =
                    rust_i18n::t!("task_action_redone", desc = record.description).to_string();
            }
        }
        ":empty-trash" => {
            // Mark the generation now so a full-store reload arriving later is
            // dropped if the user edits in the meantime (and applied otherwise).
            state.pending_refresh_generation = state.edit_generation;
            let tx = action_tx.clone();
            let ctx = state.ctx.clone();
            // The controller's in-memory store stays empty on purpose:
            // `empty_trash` enumerates and purges from disk, and the UI store
            // is updated by the disk reload the network actor performs next.
            let ctrl = crate::controller::TaskController::new(
                std::sync::Arc::new(tokio::sync::Mutex::new(crate::store::TaskStore::new(
                    ctx.clone(),
                ))),
                std::sync::Arc::new(tokio::sync::Mutex::new(None)),
                ctx,
            );
            tokio::spawn(async move {
                match ctrl.empty_trash().await {
                    Ok(count) => {
                        let _ = tx
                            .send(crate::tui::action::Action::EmptyTrashResult(count, None))
                            .await;
                    }
                    Err(e) => {
                        let _ = tx
                            .send(crate::tui::action::Action::EmptyTrashResult(0, Some(e)))
                            .await;
                    }
                }
            });
        }
        ":delete-all" => {
            state.mode = InputMode::ConfirmDeleteAll;
            state.reset_input();
            state.message = rust_i18n::t!("delete_all_title").to_string();
            return true;
        }
        ":login" => {
            state.message =
                "Run `cfait login <url> <username>` in your terminal to update credentials."
                    .to_string();
        }
        ":settings" | ":config" => {
            if let Err(e) = open_config_in_editor(state.ctx.as_ref()) {
                state.message = e;
            } else {
                let tx = action_tx.clone();
                tokio::spawn(async move {
                    let _ = tx.send(crate::tui::action::Action::ReloadConfig).await;
                    let _ = tx.send(crate::tui::action::Action::Refresh).await;
                });
                state.message = "Configuration reloaded.".to_string();
            }
            state.mode = InputMode::Normal;
            state.reset_input();
            state.needs_redraw = true;
            return true;
        }
        _ => {}
    }
    state.mode = InputMode::Normal;
    state.reset_input();
    true
}

pub async fn handle_key_event(
    key: KeyEvent,
    state: &mut AppState,
    action_tx: &Sender<Action>,
) -> Option<Action> {
    // --- ALARM INTERCEPTION ---
    if let Some((task, alarm_uid)) = state.active_alarm.clone() {
        // If in Snoozing mode, let the input handler deal with it
        if state.mode == InputMode::Snoozing {
            // Fall through to normal input handling below
        } else {
            match key.code {
                // Dismiss: close the popup without touching the task. Esc and
                // Enter are the natural "just close it" keys.
                KeyCode::Delete
                | KeyCode::Char('D')
                | KeyCode::Char('d')
                | KeyCode::Esc
                | KeyCode::Enter => {
                    handle_alarm_action(
                        state,
                        &task.uid,
                        &alarm_uid,
                        action_tx,
                        |t, a| t.handle_dismiss(a),
                        |_| {},
                    );
                    return None;
                }
                KeyCode::Char('1') => {
                    // Snooze short preset
                    let mins = state.snooze_short_mins;
                    handle_alarm_action(
                        state,
                        &task.uid,
                        &alarm_uid,
                        action_tx,
                        |t, a| t.handle_snooze(a, mins),
                        |_| {},
                    );
                    return None;
                }
                KeyCode::Char('2') => {
                    // Snooze long preset
                    let mins = state.snooze_long_mins;
                    handle_alarm_action(
                        state,
                        &task.uid,
                        &alarm_uid,
                        action_tx,
                        |t, a| t.handle_snooze(a, mins),
                        |_| {},
                    );
                    return None;
                }
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    // Ctrl+C quits (as it does conventionally) instead of
                    // completing the task.
                    return Some(Action::Quit);
                }
                KeyCode::Char('c') => {
                    /* Complete */
                    if let Some((t, _)) = state.store.get_task_mut(&task.uid) {
                        t.dismiss_alarm(&alarm_uid);
                        let uid = t.uid.clone();
                        state.active_alarm = None;
                        celebrate_completion_bell(state, &uid);
                        dispatch_intent_tui(state, AppIntent::ToggleTask { uid }, action_tx);
                        update_alarms(state);
                    }
                    return None;
                }
                KeyCode::Char('x') => {
                    /* Cancel */
                    if let Some((t, _)) = state.store.get_task_mut(&task.uid) {
                        t.dismiss_alarm(&alarm_uid);
                        let uid = t.uid.clone();
                        state.active_alarm = None;
                        dispatch_intent_tui(state, AppIntent::CancelTask { uid }, action_tx);
                        update_alarms(state);
                    }
                    return None;
                }
                KeyCode::Char('S') | KeyCode::Char('s') => {
                    // Enter custom snooze mode
                    state.mode = InputMode::Snoozing;
                    state.reset_input();
                    return None;
                }
                KeyCode::Char('q') => return Some(Action::Quit),
                _ => return None, // Block other input while alarm is ringing
            }
        }
    }
    // --------------------------
    // --- SANITY CHECK ---
    // Prevent out-of-bounds panics if cursor drift happened
    let char_count = state.input_buffer.chars().count();
    if state.cursor_position > char_count {
        state.cursor_position = char_count;
    }

    let is_text_undo_mode = matches!(
        state.mode,
        InputMode::Creating
            | InputMode::Editing
            | InputMode::EditingDescription
            | InputMode::EditingTree(_)
            | InputMode::AddingSession
            | InputMode::EditingSession(_, _)
            | InputMode::JumpingToDate
    );

    if is_text_undo_mode {
        if is_undo(&key) {
            handle_text_undo(state);
            state.refresh_suggestions();
            return None;
        }
        if is_redo(&key) {
            handle_text_redo(state);
            state.refresh_suggestions();
            return None;
        }
        if matches!(key.code, KeyCode::Char('o') | KeyCode::Char('O'))
            && key.modifiers.contains(KeyModifiers::CONTROL)
        {
            let target_text = &state.input_buffer;
            // cursor_position is a char count; convert to a byte offset before
            // slicing so multibyte text before the cursor can't panic.
            let cursor_pos = target_text
                .char_indices()
                .map(|(i, _)| i)
                .nth(state.cursor_position)
                .unwrap_or(target_text.len());
            let line_start = target_text[..cursor_pos]
                .rfind('\n')
                .map(|i| i + 1)
                .unwrap_or(0);
            let line_end = target_text[cursor_pos..]
                .find('\n')
                .map(|i| cursor_pos + i)
                .unwrap_or(target_text.len());
            let current_line = &target_text[line_start..line_end];
            let local_cursor = cursor_pos.saturating_sub(line_start);

            let tokens = crate::model::parser::tokenize_smart_input(current_line, false);
            let mut active_context = None;
            for t in tokens {
                if local_cursor >= t.start && local_cursor <= t.end {
                    if matches!(
                        t.kind,
                        crate::model::parser::SyntaxType::Dependency
                            | crate::model::parser::SyntaxType::Relation
                            | crate::model::parser::SyntaxType::WikiLink
                            | crate::model::parser::SyntaxType::Url
                    ) {
                        active_context = Some((t.kind, current_line[t.start..t.end].to_string()));
                    }
                    break;
                }
            }

            if let Some((kind, raw_word)) = active_context {
                let clean_uid = if kind == crate::model::parser::SyntaxType::WikiLink {
                    crate::model::parser::strip_quotes(
                        raw_word.trim_start_matches("[[").trim_end_matches("]]"),
                    )
                } else if kind == crate::model::parser::SyntaxType::Url {
                    crate::model::parser::strip_quotes(raw_word.trim_start_matches("url:"))
                } else {
                    let lex_guard = crate::model::parser::LEXICON.read().unwrap();
                    let lower = raw_word.to_lowercase();
                    match lex_guard.extract_prefix(&raw_word, &lower) {
                        Some((_, _, rem_original)) => {
                            crate::model::parser::strip_quotes(rem_original)
                        }
                        None => crate::model::parser::strip_quotes(&raw_word),
                    }
                };

                if !clean_uid.is_empty() {
                    let context_uid = state
                        .editing_tree_uid
                        .as_ref()
                        .or(state.editing_uid.as_ref())
                        .or(state.creating_child_of.as_ref())
                        .or(state.journal_editing_uid.as_ref())
                        .map(|s| s.as_str());
                    let is_url = clean_uid.contains("://") || clean_uid.starts_with("mailto:");

                    if is_url {
                        crate::system::open_url(&clean_uid);
                        state.message = rust_i18n::t!("open_url").to_string();
                    } else {
                        let target_uid = match state
                            .store
                            .resolve_dependency_ref(&clean_uid, context_uid)
                        {
                            Ok(resolved_uid) => resolved_uid,
                            Err(e)
                                if kind == crate::model::parser::SyntaxType::WikiLink
                                    && matches!(
                                        e,
                                        crate::store::DependencyRefError::Ambiguous { .. }
                                    ) =>
                            {
                                // Never guess: creating a page here would
                                // shadow the existing matching tasks.
                                state.mode = InputMode::Normal;
                                state.message = e.to_string();
                                return None;
                            }
                            Err(_) => {
                                if kind == crate::model::parser::SyntaxType::WikiLink {
                                    let config = crate::config::Config::load(state.ctx.as_ref())
                                        .unwrap_or_default();
                                    let def_time = chrono::NaiveTime::parse_from_str(
                                        &config.default_reminder_time,
                                        "%H:%M",
                                    )
                                    .ok();
                                    let ctx_is_journal = context_uid
                                        .and_then(|u| state.store.get_task_ref(u))
                                        .map(|t| t.is_journal)
                                        .unwrap_or(state.sidebar_mode == SidebarMode::Journal);

                                    let (final_uid, actions) =
                                        state.store.walk_or_create_wiki_path(
                                            &clean_uid,
                                            context_uid,
                                            ctx_is_journal,
                                            &state.tag_aliases,
                                            def_time,
                                            state.active_cal_href.clone(),
                                        );

                                    if !actions.is_empty() {
                                        state.edit_generation =
                                            state.edit_generation.wrapping_add(1);
                                        send_persist_batch(action_tx, actions);
                                    }
                                    final_uid
                                } else {
                                    state.message =
                                        rust_i18n::t!("searching_for", term = clean_uid.clone())
                                            .to_string();
                                    state.input_buffer = clean_uid;
                                    state.active_search_query = state.input_buffer.clone();
                                    state.search_collapsed_tasks.clear();
                                    state.selected_categories.clear();
                                    state.selected_locations.clear();
                                    state.refresh_filtered_view();
                                    state.mode = InputMode::Normal;
                                    return None;
                                }
                            }
                        };

                        if let Some(href) = state.store.index.get(&target_uid).cloned() {
                            state.active_search_query.clear();
                            state.selected_categories.clear();
                            state.selected_locations.clear();

                            if state.active_cal_href.as_ref() != Some(&href) {
                                state.active_cal_href = Some(href.clone());
                                state.hidden_calendars.remove(&href);
                            }

                            if let Some(task) = state.store.get_task_ref(&target_uid).cloned() {
                                if task.status.is_done() && state.hide_completed {
                                    state.hide_completed = false;
                                }
                                if task.status.is_done() {
                                    let group_key = task.parent_uid.clone().unwrap_or_default();
                                    state.expanded_done_groups.insert(group_key);
                                }
                                let mut to_uncollapse = Vec::new();
                                for p_uid in state.store.collect_ancestor_uids(&task.uid) {
                                    if let Some(p_task) = state.store.get_task_ref(&p_uid)
                                        && p_task.collapsed
                                    {
                                        to_uncollapse.push(p_uid);
                                    }
                                }
                                if !to_uncollapse.is_empty() {
                                    let config = crate::config::Config::load(state.ctx.as_ref())
                                        .unwrap_or_default();
                                    let mut actions = Vec::new();
                                    for p_uid in to_uncollapse {
                                        let intent = crate::model::AppIntent::SetTreeCollapse {
                                            uid: p_uid,
                                            collapsed: false,
                                        };
                                        actions.extend(state.apply_task_intent(&intent, &config));
                                    }
                                    if !actions.is_empty() {
                                        send_persist_batch(action_tx, actions);
                                    }
                                }

                                if task.is_journal {
                                    state.sidebar_mode = SidebarMode::Journal;
                                    state.journal_editing_uid = Some(target_uid.clone());
                                }
                            }

                            state.refresh_filtered_view();

                            if let Some(task_idx) = state.find_task_index_by_uid(&target_uid) {
                                state.list_state.select(Some(task_idx));
                            }

                            state.mode = InputMode::Normal;
                            state.message = rust_i18n::t!("jumped_to_task").to_string();
                        }
                    }
                }
            }
            return None;
        }
    }

    match state.mode {
        InputMode::Creating => match key.code {
            // NEW: Enter description mode during creation (Ctrl+E)
            KeyCode::Char('e') | KeyCode::Char('E')
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                resolve_here_in_buffer(state);
                state.creating_with_desc = true;
                state.new_task_title = state.input_buffer.clone();
                state.input_buffer.clear();
                state.cursor_position = 0;

                match run_external_editor("", state.ctx.as_ref()) {
                    Ok(Some(new_desc)) => {
                        state.input_buffer = new_desc;
                        save_description(state, action_tx);
                        state.needs_redraw = true;
                        return None;
                    }
                    Ok(None) => {
                        state.mode = InputMode::EditingDescription;
                        state.message = rust_i18n::t!("edit_description_instructions").to_string();
                        return None;
                    }
                    Err(e) => {
                        state.message = e;
                        state.mode = InputMode::EditingDescription;
                        state.needs_redraw = true;
                        return None;
                    }
                }
            }
            KeyCode::Enter if !state.input_buffer.is_empty() => {
                resolve_here_in_buffer(state);
                if state.creating_with_desc {
                    state.new_task_title = state.input_buffer.clone();
                    state.input_buffer.clear();
                    state.cursor_position = 0;

                    match run_external_editor("", state.ctx.as_ref()) {
                        Ok(Some(new_desc)) => {
                            state.input_buffer = new_desc;
                            save_description(state, action_tx);
                            state.needs_redraw = true;
                            return None;
                        }
                        Ok(None) => {
                            state.mode = InputMode::EditingDescription;
                            state.message =
                                rust_i18n::t!("edit_description_instructions").to_string();
                            return None;
                        }
                        Err(e) => {
                            state.message = e;
                            state.mode = InputMode::EditingDescription;
                            state.needs_redraw = true;
                            return None;
                        }
                    }
                }

                let (clean_input_1, new_goals) =
                    crate::model::parser::extract_inline_goals(&state.input_buffer);
                let (clean_input, new_aliases): (String, HashMap<String, Vec<String>>) =
                    extract_inline_aliases(&clean_input_1);

                let mut config_changed = false;

                if !new_goals.is_empty() {
                    for (k, v) in new_goals {
                        state.goals.insert(k, v);
                    }
                    config_changed = true;
                }

                if !new_aliases.is_empty() {
                    for (key, tags) in &new_aliases {
                        if let Err(e) = validate_alias_integrity(key, tags, &state.tag_aliases) {
                            state.message =
                                rust_i18n::t!("error_general", error = e.to_string()).to_string();
                            return None;
                        }

                        state.tag_aliases.insert(key.clone(), tags.clone());
                        let modified = state.store.apply_alias_retroactively(key, tags);

                        for t in modified {
                            send_persist_batch(action_tx, vec![crate::journal::Action::Update(t)]);
                        }
                        config_changed = true;
                    }
                }

                if config_changed && let Ok(mut cfg) = Config::load(state.ctx.as_ref()) {
                    let old = cfg.clone();
                    cfg.tag_aliases = state.tag_aliases.clone();
                    cfg.goals = state.goals.clone();
                    cfg.update_sync_timestamp_if_changed(&old);
                    let _ = cfg.save(state.ctx.as_ref());
                }

                // A pure alias/goal definition leaves only the key token behind
                // (e.g. `#garden := #balcony, #green` -> `#garden`); skip task
                // creation for it. Mirrors the mobile ALIAS_UPDATED early return.
                let is_alias_only =
                    crate::model::is_pure_alias_remainder(&clean_input, config_changed);

                if try_dispatch_command(state, action_tx, &clean_input) {
                    return None;
                }

                if is_alias_only {
                    state.mode = InputMode::Normal;
                    state.reset_input();
                    state.message = rust_i18n::t!("alias_updated").to_string();
                    return None;
                }

                let target_href = state
                    .active_cal_href
                    .clone()
                    .filter(|href| state.local_mode_enabled || !href.starts_with("local://"))
                    .or_else(|| {
                        state
                            .get_filtered_calendars()
                            .first()
                            .map(|c| c.href.clone())
                    });

                if let Some(href) = target_href {
                    // Load config to get time
                    let config = Config::load(state.ctx.as_ref()).unwrap_or_default();
                    let def_time =
                        NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M").ok();

                    let mut task = Task::new(&clean_input, &state.tag_aliases, def_time);

                    let warnings = state.store.resolve_dependencies(&mut task);
                    if !warnings.is_empty() {
                        for w in warnings {
                            log::warn!("Dependency resolution: {}", w);
                        }
                    }

                    if task.summary.trim().is_empty() && task.description.trim().is_empty() {
                        // A bare type token (e.g. `is:page`) is not a title:
                        // leave the summary empty so a page shows as untitled.
                        if !clean_input.trim().is_empty() && !task.is_journal {
                            task.summary = clean_input.clone();
                        } else if clean_input.trim().is_empty() {
                            state.mode = InputMode::Normal;
                            state.reset_input();
                            state.creating_child_of = None;
                            return None;
                        }
                    }

                    task.calendar_href = href.clone();
                    task.parent_uid = state.creating_child_of.clone();

                    if let Some(target) = task.target_collection.take() {
                        task.calendar_href = crate::model::resolve_collection(
                            &target,
                            &state.calendars,
                            &task.calendar_href,
                        );
                    }

                    let new_uid = task.uid.clone();
                    state.edit_generation = state.edit_generation.wrapping_add(1);
                    state.store.add_task(task.clone());
                    state.refresh_filtered_view();
                    update_alarms(state);

                    if let Some(idx) = state.find_task_index_by_uid(&new_uid) {
                        state.list_state.select(Some(idx));
                    }

                    state.mode = InputMode::Normal;
                    state.reset_input();
                    state.creating_child_of = None;
                    return Some(Action::PersistBatch(vec![crate::journal::Action::Create(
                        task,
                    )]));
                }
                state.message = if state.local_mode_enabled {
                    rust_i18n::t!("error_no_calendar_available").to_string()
                } else {
                    rust_i18n::t!("error_no_remote_calendar").to_string()
                };
                state.mode = InputMode::Normal;
                state.reset_input();
            }
            KeyCode::Tab if state.suggestions.is_some() => {
                state.apply_suggestion();
            }
            KeyCode::Up if state.suggestions.is_some() => state.move_suggestion_cursor(true),
            KeyCode::Down if state.suggestions.is_some() => state.move_suggestion_cursor(false),
            KeyCode::Esc => {
                if state.suggestions.is_some() {
                    state.dismiss_suggestions();
                } else {
                    state.mode = InputMode::Normal;
                    state.reset_input();
                    state.creating_with_desc = false;
                    state.new_task_title.clear();
                    state.creating_child_of = None;
                    state.message = rust_i18n::t!("editing_cancelled").to_string();
                }
            }
            KeyCode::Char(c) => state.enter_char(c),
            KeyCode::Backspace => state.delete_char(),
            KeyCode::Left => state.move_cursor_left(),
            KeyCode::Right => state.move_cursor_right(),
            _ => {}
        },
        InputMode::Editing => match key.code {
            KeyCode::Enter if !state.input_buffer.is_empty() => {
                resolve_here_in_buffer(state);
                let (clean_input_1, new_goals) =
                    crate::model::parser::extract_inline_goals(&state.input_buffer);
                let (clean_input, new_aliases): (String, HashMap<String, Vec<String>>) =
                    extract_inline_aliases(&clean_input_1);

                let mut config_changed = false;

                if !new_goals.is_empty() {
                    for (k, v) in new_goals {
                        state.goals.insert(k, v);
                    }
                    config_changed = true;
                }

                if !new_aliases.is_empty() {
                    for (k, v) in new_aliases {
                        if let Err(e) = validate_alias_integrity(&k, &v, &state.tag_aliases) {
                            state.message =
                                rust_i18n::t!("error_general", error = e.to_string()).to_string();
                            return None;
                        }

                        state.tag_aliases.insert(k.clone(), v.clone());
                        let modified = state.store.apply_alias_retroactively(&k, &v);
                        for mod_t in modified {
                            send_persist_batch(
                                action_tx,
                                vec![crate::journal::Action::Update(mod_t)],
                            );
                        }
                        config_changed = true;
                    }
                }

                if config_changed && let Ok(mut cfg) = Config::load(state.ctx.as_ref()) {
                    let old = cfg.clone();
                    cfg.tag_aliases = state.tag_aliases.clone();
                    cfg.goals = state.goals.clone();
                    cfg.update_sync_timestamp_if_changed(&old);
                    let _ = cfg.save(state.ctx.as_ref());
                }

                if try_dispatch_command(state, action_tx, &clean_input) {
                    return None;
                }

                let target_uid: Option<String> = state.editing_uid.clone();

                if let Some(uid) = target_uid
                    && let Some(t_ref) = state.store.get_task_ref(&uid)
                {
                    let mut t = t_ref.clone();
                    let config = Config::load(state.ctx.as_ref()).unwrap_or_default();
                    let def_time =
                        NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M").ok();
                    t.apply_smart_input(&clean_input, &state.tag_aliases, def_time);

                    let warnings = state.store.resolve_dependencies(&mut t);
                    if !warnings.is_empty() {
                        for w in warnings {
                            log::warn!("Dependency resolution: {}", w);
                        }
                    }

                    if let Some(target) = t.target_collection.take() {
                        t.calendar_href = crate::model::resolve_collection(
                            &target,
                            &state.calendars,
                            &t.calendar_href,
                        );
                    }
                    t.sequence += 1;
                    let clone = t.clone();
                    state.edit_generation = state.edit_generation.wrapping_add(1);
                    state.store.update_or_add_task(t);
                    state.refresh_filtered_view();
                    update_alarms(state);
                    state.mode = InputMode::Normal;
                    state.reset_input();
                    send_persist_batch(action_tx, vec![crate::journal::Action::Update(clone)]);
                }
                state.mode = InputMode::Normal;
            }
            KeyCode::Tab if state.suggestions.is_some() => {
                state.apply_suggestion();
            }
            KeyCode::Up if state.suggestions.is_some() => state.move_suggestion_cursor(true),
            KeyCode::Down if state.suggestions.is_some() => state.move_suggestion_cursor(false),
            KeyCode::Esc => {
                if state.suggestions.is_some() {
                    state.dismiss_suggestions();
                } else {
                    state.mode = InputMode::Normal;
                    state.reset_input();
                    state.editing_uid = None;
                }
            }
            // Word-level editing (UAX#29 boundaries, same as the GUI)
            KeyCode::Backspace if key.modifiers.contains(KeyModifiers::CONTROL) => {
                state.delete_word_backward();
            }
            KeyCode::Delete if key.modifiers.contains(KeyModifiers::CONTROL) => {
                state.delete_word_forward();
            }
            KeyCode::Left if key.modifiers.contains(KeyModifiers::CONTROL) => {
                state.move_cursor_word_left();
            }
            KeyCode::Right if key.modifiers.contains(KeyModifiers::CONTROL) => {
                state.move_cursor_word_right();
            }
            KeyCode::Char(c) => state.enter_char(c),
            KeyCode::Backspace => state.delete_char(),
            KeyCode::Left => state.move_cursor_left(),
            KeyCode::Right => state.move_cursor_right(),
            _ => {}
        },
        InputMode::EditingDescription | InputMode::EditingTree(_) => match key.code {
            // Enter inserts a newline
            KeyCode::Enter => {
                state.enter_char('\n');
                // cursor_position is a char count; convert to a byte offset
                // before slicing so multibyte text can't panic.
                let byte_idx = state
                    .input_buffer
                    .char_indices()
                    .map(|(i, _)| i)
                    .nth(state.cursor_position)
                    .unwrap_or(state.input_buffer.len());
                let text_up_to_cursor = &state.input_buffer[..byte_idx];
                let lines: Vec<&str> = text_up_to_cursor.split('\n').collect();
                if lines.len() >= 2 {
                    let prev_line = lines[lines.len() - 2];
                    let prefix = crate::model::extractor::extract_list_prefix(prev_line);
                    if !prefix.is_empty() {
                        if prev_line.trim() == prefix.trim() {
                            state.delete_char(); // remove \n
                            for _ in 0..prefix.chars().count() {
                                state.delete_char();
                            }
                        } else {
                            for c in prefix.chars() {
                                state.enter_char(c);
                            }
                        }
                    }
                }
            }
            // Save: Ctrl+S, Ctrl+D, F2
            KeyCode::Char('s') | KeyCode::Char('d')
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                save_description(state, action_tx);
                return None;
            }
            // Toggle Editor Mode: Ctrl+E
            KeyCode::Char('e') | KeyCode::Char('E')
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                if state.creating_with_desc {
                    return None; // Cannot edit tree of a task that doesn't exist yet
                }

                let was_tree = matches!(state.mode, InputMode::EditingTree(_));
                let uid = if let InputMode::EditingTree(ref u) = state.mode {
                    u.clone()
                } else if let Some(u) = &state.editing_uid {
                    u.clone()
                } else {
                    return None;
                };

                // Save current state
                save_description(state, action_tx);

                // Switch to the other mode
                if was_tree {
                    if state.store.get_task_ref(&uid).is_some() {
                        // The subtree minus the root line: child shadows
                        // render inline, and a save re-binds what the user
                        // saw.
                        state.input_buffer = crate::model::extractor::serialize_merged_description(
                            &state.store,
                            &uid,
                            &state.calendars,
                        );
                        state.cursor_position = state.input_buffer.chars().count();
                        state.edit_scroll_offset = 0;
                        state.edit_scroll_x = 0;
                        state.editing_uid = Some(uid);
                        state.mode = InputMode::EditingDescription;
                    }
                } else {
                    let is_journal = state
                        .store
                        .get_task_ref(&uid)
                        .map(|t| t.is_journal)
                        .unwrap_or(false);
                    let desc = crate::model::extractor::serialize_task_tree(
                        &state.store,
                        &uid,
                        &state.calendars,
                        is_journal,
                    );
                    state.input_buffer = desc;
                    state.cursor_position = state.input_buffer.chars().count();
                    state.edit_scroll_offset = 0;
                    state.edit_scroll_x = 0;
                    state.editing_tree_uid = Some(uid.clone());
                    state.mode = InputMode::EditingTree(uid);
                }
                state.needs_redraw = true;
                return None;
            }
            KeyCode::F(2) => {
                save_description(state, action_tx);
                return None;
            }
            // Cancel: Esc
            KeyCode::Esc => {
                state.mode = InputMode::Normal;
                state.reset_input();

                state.creating_with_desc = false;
                state.new_task_title.clear();

                state.editing_uid = None;
                state.editing_tree_uid = None;
                state.message = rust_i18n::t!("editing_cancelled").to_string();
            }
            // Editing & Navigation
            // Tab indents the current line, Shift+Tab outdents it (journal
            // notes and task descriptions alike).
            KeyCode::Tab => state.indent_line(2),
            KeyCode::BackTab => state.outdent_line(2),
            KeyCode::Char(c) => {
                if !c.is_control() || c == '\n' {
                    state.enter_char(c);
                }
            }
            // Word-level editing (UAX#29 boundaries, same as the GUI)
            KeyCode::Backspace if key.modifiers.contains(KeyModifiers::CONTROL) => {
                state.delete_word_backward();
            }
            KeyCode::Delete if key.modifiers.contains(KeyModifiers::CONTROL) => {
                state.delete_word_forward();
            }
            KeyCode::Left if key.modifiers.contains(KeyModifiers::CONTROL) => {
                state.move_cursor_word_left();
            }
            KeyCode::Right if key.modifiers.contains(KeyModifiers::CONTROL) => {
                state.move_cursor_word_right();
            }
            KeyCode::Backspace => state.delete_char(),
            KeyCode::Left => state.move_cursor_left(),
            KeyCode::Right => state.move_cursor_right(),
            KeyCode::Up => {
                // Move cursor to same column on previous line (or start)
                let current_idx = state.cursor_position;
                let chars: Vec<char> = state.input_buffer.chars().collect();

                // 1. Find start of current line
                let mut line_start = current_idx;
                while line_start > 0 && chars[line_start - 1] != '\n' {
                    line_start -= 1;
                }

                // 2. Calculate column offset
                let col = current_idx - line_start;

                if line_start > 0 {
                    // 3. Find start of previous line
                    let mut prev_line_start = line_start - 1;
                    while prev_line_start > 0 && chars[prev_line_start - 1] != '\n' {
                        prev_line_start -= 1;
                    }

                    // 4. Determine length of previous line
                    // (line_start - 1) is the newline char itself
                    let prev_line_len = (line_start - 1) - prev_line_start;

                    // 5. Move to min(col, prev_len)
                    let new_col = col.min(prev_line_len);
                    state.cursor_position = prev_line_start + new_col;
                } else {
                    state.cursor_position = 0;
                }
            }
            KeyCode::Down => {
                let current_idx = state.cursor_position;
                let chars: Vec<char> = state.input_buffer.chars().collect();
                let total = chars.len();

                // 1. Find start of current line and column
                let mut line_start = current_idx;
                while line_start > 0 && chars[line_start - 1] != '\n' {
                    line_start -= 1;
                }
                let col = current_idx - line_start;

                // 2. Find end of current line (start of next)
                let mut next_line_start = current_idx;
                while next_line_start < total && chars[next_line_start] != '\n' {
                    next_line_start += 1;
                }

                if next_line_start < total {
                    next_line_start += 1; // Skip the newline

                    // 3. Find length of next line
                    let mut next_line_end = next_line_start;
                    while next_line_end < total && chars[next_line_end] != '\n' {
                        next_line_end += 1;
                    }
                    let next_line_len = next_line_end - next_line_start;

                    // 4. Move
                    let new_col = col.min(next_line_len);
                    state.cursor_position = next_line_start + new_col;
                } else {
                    state.cursor_position = total;
                }
            }
            _ => {}
        },
        InputMode::Snoozing => match key.code {
            KeyCode::Enter if !state.input_buffer.is_empty() => {
                // Parse custom snooze target (duration, clock time, or date)
                let default_time = Config::load(state.ctx.as_ref())
                    .map(|c| c.parsed_default_reminder_time())
                    .unwrap_or_else(|_| NaiveTime::from_hms_opt(8, 0, 0).unwrap());
                if let Some(mins) =
                    crate::model::parser::parse_snooze_target(&state.input_buffer, default_time)
                {
                    if let Some((task, alarm_uid)) = state.active_alarm.clone() {
                        handle_alarm_action(
                            state,
                            &task.uid,
                            &alarm_uid,
                            action_tx,
                            |t, a| t.snooze_alarm(a, mins),
                            |s| {
                                s.mode = InputMode::Normal;
                                s.reset_input();
                            },
                        );
                    }
                } else {
                    state.message =
                        rust_i18n::t!("error_invalid_duration", val = state.input_buffer.clone())
                            .to_string();
                }
                return None;
            }
            KeyCode::Esc => {
                state.mode = InputMode::Normal;
                state.reset_input();
                // Return to alarm display
                return None;
            }
            KeyCode::Char(c) => {
                state.enter_char(c);
            }
            KeyCode::Backspace => {
                state.delete_char();
            }
            KeyCode::Left => {
                state.move_cursor_left();
            }
            KeyCode::Right => {
                state.move_cursor_right();
            }
            _ => {}
        },
        InputMode::Searching => match key.code {
            KeyCode::Tab if state.suggestions.is_some() => {
                state.apply_suggestion();
            }
            KeyCode::Up if state.suggestions.is_some() => state.move_suggestion_cursor(true),
            KeyCode::Down if state.suggestions.is_some() => state.move_suggestion_cursor(false),
            KeyCode::Enter => {
                if state.input_buffer.starts_with('#') && !state.input_buffer.contains(' ') {
                    let tag = state.input_buffer.trim_start_matches('#').to_string();
                    let tags = crate::model::parser::resolve_selection_aliases(
                        &tag,
                        false,
                        &state.tag_aliases,
                    );
                    state.sidebar_mode = SidebarMode::Categories;
                    state.normalize_focus();
                    state.selected_categories.clear();
                    for t in tags {
                        state.selected_categories.insert(t);
                    }
                    state.active_search_query.clear();
                    state.search_collapsed_tasks.clear();
                } else if (state.input_buffer.starts_with("@@")
                    || state.input_buffer.starts_with("loc:"))
                    && !state.input_buffer.contains(' ')
                {
                    let raw = if state.input_buffer.starts_with("@@") {
                        state.input_buffer.trim_start_matches("@@")
                    } else {
                        state.input_buffer.trim_start_matches("loc:")
                    };
                    let loc = crate::model::parser::strip_quotes(raw);
                    let locs = crate::model::parser::resolve_selection_aliases(
                        &loc,
                        true,
                        &state.tag_aliases,
                    );

                    state.sidebar_mode = SidebarMode::Locations;
                    state.normalize_focus();
                    state.selected_locations.clear();
                    for l in locs {
                        state.selected_locations.insert(l);
                    }
                    state.active_search_query.clear();
                    state.search_collapsed_tasks.clear();
                } else {
                    state.active_search_query = state.input_buffer.clone();
                    if state.sidebar_mode == SidebarMode::Journal {
                        state.sidebar_mode = SidebarMode::Calendars;
                        state.active_focus = Focus::Main;
                    }
                }

                state.mode = InputMode::Normal;
                state.reset_input();
                state.refresh_filtered_view();
            }
            KeyCode::Esc => {
                if state.suggestions.is_some() {
                    state.dismiss_suggestions();
                } else {
                    state.active_search_query.clear();
                    state.search_collapsed_tasks.clear();
                    state.mode = InputMode::Normal;
                    state.reset_input();
                    state.refresh_filtered_view();
                }
            }
            KeyCode::Char(c) => {
                state.enter_char(c);
                if state.input_buffer.is_empty() {
                    state.search_collapsed_tasks.clear();
                }
                state.refresh_filtered_view();
            }
            KeyCode::Backspace => {
                state.delete_char();
                if state.input_buffer.is_empty() {
                    state.search_collapsed_tasks.clear();
                }
                state.refresh_filtered_view();
            }
            KeyCode::Left => state.move_cursor_left(),
            KeyCode::Right => state.move_cursor_right(),
            KeyCode::Down => state.next(),
            KeyCode::Up => state.previous(),
            KeyCode::PageDown => state.jump_forward(10),
            KeyCode::PageUp => state.jump_backward(10),
            KeyCode::Home => state.jump_to_start(),
            KeyCode::End => state.jump_to_end(),
            _ => {}
        },
        InputMode::ViewingDetails => match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => {
                state.mode = InputMode::Normal;
                state.message = String::new();
            }
            KeyCode::Down | KeyCode::Char('j') => {
                state.details_scroll = state.details_scroll.saturating_add(1);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                state.details_scroll = state.details_scroll.saturating_sub(1);
            }
            KeyCode::PageDown => {
                state.details_scroll = state.details_scroll.saturating_add(10);
            }
            KeyCode::PageUp => {
                state.details_scroll = state.details_scroll.saturating_sub(10);
            }
            _ => {}
        },
        InputMode::ConfirmDeleteAll => match key.code {
            KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => {
                let uids: Vec<String> = state
                    .tasks
                    .iter()
                    .filter_map(|t| {
                        if let TaskListItem::Task(task) = t {
                            Some(task.uid.clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                if !uids.is_empty() {
                    dispatch_intent_tui(state, AppIntent::DeleteTasks { uids }, action_tx);
                }
                state.mode = InputMode::Normal;
                state.message = String::new();
            }
            KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {
                state.mode = InputMode::Normal;
                state.message = rust_i18n::t!("editing_cancelled").to_string();
            }
            _ => {}
        },
        InputMode::ActionMenu => match key.code {
            KeyCode::Esc => {
                state.mode = InputMode::Normal;
                state.action_filter.clear();
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let len = state.action_menu_items.len();
                if len > 0 {
                    let current = state.action_selection_state.selected().unwrap_or(0);
                    state
                        .action_selection_state
                        .select(Some((current + 1) % len));
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                let len = state.action_menu_items.len();
                if len > 0 {
                    let current = state.action_selection_state.selected().unwrap_or(0);
                    state
                        .action_selection_state
                        .select(Some((current + len - 1) % len));
                }
            }
            KeyCode::Backspace => {
                if !state.action_filter.is_empty() {
                    state.action_filter.pop();
                    update_action_menu_filter(state);
                } else {
                    state.mode = InputMode::Normal;
                }
            }
            KeyCode::Char(c) => {
                state.action_filter.push(c);
                update_action_menu_filter(state);
            }
            KeyCode::Enter => {
                if let Some(idx) = state.action_selection_state.selected()
                    && let Some(action) = state.action_menu_items.get(idx).copied()
                    && let Some(task) = state.get_selected_task().cloned()
                {
                    state.mode = InputMode::Normal;
                    state.action_filter.clear();
                    execute_task_action(state, action, &task, action_tx).await;
                }
            }
            _ => {}
        },
        InputMode::Help(current_tab) => match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') => {
                state.mode = InputMode::Normal;
            }
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => {
                let next_tab = match current_tab {
                    crate::help::HelpTab::Syntax => crate::help::HelpTab::Shortcuts,
                    crate::help::HelpTab::Shortcuts => crate::help::HelpTab::About,
                    crate::help::HelpTab::About => crate::help::HelpTab::Syntax,
                };
                state.mode = InputMode::Help(next_tab);
                state.help_scroll_offset = 0;
            }
            KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => {
                let prev_tab = match current_tab {
                    crate::help::HelpTab::Syntax => crate::help::HelpTab::About,
                    crate::help::HelpTab::Shortcuts => crate::help::HelpTab::Syntax,
                    crate::help::HelpTab::About => crate::help::HelpTab::Shortcuts,
                };
                state.mode = InputMode::Help(prev_tab);
                state.help_scroll_offset = 0;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                state.help_scroll_offset = state.help_scroll_offset.saturating_add(1);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                state.help_scroll_offset = state.help_scroll_offset.saturating_sub(1);
            }
            KeyCode::PageDown => {
                state.help_scroll_offset = state.help_scroll_offset.saturating_add(10);
            }
            KeyCode::PageUp => {
                state.help_scroll_offset = state.help_scroll_offset.saturating_sub(10);
            }
            _ => {}
        },
        InputMode::JumpingToDate => match key.code {
            KeyCode::Enter => {
                let input = state.input_buffer.trim();
                if let Some(d) = crate::model::parser::parse_single_date_input(input) {
                    state.journal_date = d;
                    state.journal_editing_uid = None;
                    state.active_focus = Focus::Calendar;
                    state.update_journal_editing_uid();
                    state.mode = InputMode::Normal;
                    state.input_buffer.clear();
                    state.message = String::new();
                    state.refresh_filtered_view();
                } else {
                    state.message = rust_i18n::t!("error_format", msg = "YYYY-MM-DD").to_string();
                }
            }
            KeyCode::Esc => {
                state.mode = InputMode::Normal;
                state.input_buffer.clear();
                state.message = String::new();
            }
            KeyCode::Char(c) => state.enter_char(c),
            KeyCode::Backspace => state.delete_char(),
            KeyCode::Left => state.move_cursor_left(),
            KeyCode::Right => state.move_cursor_right(),
            _ => {}
        },
        InputMode::EditingLocationCoords(ref name) => match key.code {
            KeyCode::Enter => {
                let name = name.clone();
                let input = state.input_buffer.clone();
                submit_location_coords(state, &name, &input);
            }
            KeyCode::Esc => {
                state.mode = InputMode::Normal;
                state.reset_input();
                state.prompt_error = false;
                state.message = String::new();
            }
            KeyCode::Char(c) => {
                state.prompt_error = false;
                state.enter_char(c);
            }
            KeyCode::Backspace => {
                state.prompt_error = false;
                state.delete_char();
            }
            KeyCode::Left => state.move_cursor_left(),
            KeyCode::Right => state.move_cursor_right(),
            _ => {}
        },
        InputMode::EditingCurrentLocation => match key.code {
            KeyCode::Enter => {
                let input = state.input_buffer.clone();
                submit_current_location(state, &input);
            }
            KeyCode::Esc => {
                state.mode = InputMode::Normal;
                state.reset_input();
                state.prompt_error = false;
                state.message = String::new();
            }
            KeyCode::Char(c) => {
                state.prompt_error = false;
                state.enter_char(c);
            }
            KeyCode::Backspace => {
                state.prompt_error = false;
                state.delete_char();
            }
            KeyCode::Left => state.move_cursor_left(),
            KeyCode::Right => state.move_cursor_right(),
            _ => {}
        },
        InputMode::Normal => match key.code {
            KeyCode::Char('n') | KeyCode::Char('N')
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                state.mode = InputMode::Creating;
                state.creating_with_desc = true;
                state.reset_input();
                state.new_task_title.clear();

                if state.sidebar_mode == SidebarMode::Journal {
                    state.input_buffer = "is:page ".to_string();
                    state.cursor_position = state.input_buffer.chars().count();
                }

                state.message = rust_i18n::t!("task_title_prompt").to_string();
            }
            KeyCode::Char('e') | KeyCode::Char('E')
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                let mut target_uid = None;
                if state.active_focus == Focus::Sidebar
                    && state.sidebar_mode == SidebarMode::Journal
                {
                    if let Some(idx) = state.cal_state.selected()
                        && let Some(page) = state.cached_journal_pages.get(idx)
                        && page.is_task
                    {
                        target_uid = Some(page.key.clone());
                    }
                } else if state.sidebar_mode == SidebarMode::Journal {
                    target_uid = state.journal_target_uid();
                } else if let Some(t) = state.get_selected_task() {
                    target_uid = Some(t.uid.clone());
                }

                if let Some(uid) = target_uid {
                    let is_journal = state
                        .store
                        .get_task_ref(&uid)
                        .map(|t| t.is_journal)
                        .unwrap_or(false);
                    let desc = crate::model::extractor::serialize_task_tree(
                        &state.store,
                        &uid,
                        &state.calendars,
                        is_journal,
                    );
                    match run_external_editor(&desc, state.ctx.as_ref()) {
                        Ok(Some(new_desc)) => {
                            if new_desc != desc {
                                let config = Config::load(state.ctx.as_ref()).unwrap_or_default();
                                let def_time = chrono::NaiveTime::parse_from_str(
                                    &config.default_reminder_time,
                                    "%H:%M",
                                )
                                .ok();
                                let sync_options = crate::store::SyncTreeOptions {
                                    aliases: &state.tag_aliases,
                                    default_reminder_time: def_time,
                                    trash_retention_days: config.trash_retention_days,
                                    calendars: &state.calendars,
                                };
                                state.edit_generation = state.edit_generation.wrapping_add(1);
                                match state.store.sync_tree_from_markdown(
                                    &uid,
                                    &new_desc,
                                    &sync_options,
                                    is_journal,
                                    true, // tree_view: the buffer is the whole tree
                                ) {
                                    Ok((actions, warnings, _mints)) => {
                                        if !warnings.is_empty() {
                                            for w in warnings {
                                                log::warn!("Dependency resolution: {}", w);
                                            }
                                        }
                                        state.refresh_filtered_view();
                                        send_persist_batch(action_tx, actions);
                                    }
                                    Err(e) => {
                                        state.message = e;
                                    }
                                }
                            }
                            state.needs_redraw = true;
                        }
                        Ok(None) => {
                            state.input_buffer = desc;
                            state.cursor_position = state.input_buffer.chars().count();
                            state.edit_scroll_offset = 0;
                            state.edit_scroll_x = 0;
                            state.editing_tree_uid = Some(uid.clone());
                            state.mode = InputMode::EditingTree(uid);
                        }
                        Err(e) => {
                            state.message = e;
                            state.input_buffer = desc;
                            state.cursor_position = state.input_buffer.chars().count();
                            state.edit_scroll_offset = 0;
                            state.edit_scroll_x = 0;
                            state.editing_tree_uid = Some(uid.clone());
                            state.mode = InputMode::EditingTree(uid);
                            state.needs_redraw = true;
                        }
                    }
                }
            }
            KeyCode::Esc => {
                let mut needs_refresh = false;
                if state.yanked_uid.is_some() {
                    state.yanked_uid = None;
                    state.yank_lock_active = false;
                    state.message = rust_i18n::t!("yank_cleared").to_string();
                } else if state.sidebar_mode == SidebarMode::Journal
                    && state.journal_editing_uid.is_some()
                {
                    state.journal_editing_uid = None;
                    needs_refresh = true;
                } else if state.focused_task_uid.is_some() {
                    let intent = AppIntent::FocusTaskTree { uid: None };
                    let config = Config::load(state.ctx.as_ref()).unwrap_or_default();
                    let _ = state.apply_task_intent(&intent, &config);
                    needs_refresh = true;
                } else if !state.active_search_query.is_empty() {
                    state.active_search_query.clear();
                    state.search_collapsed_tasks.clear();
                    needs_refresh = true;
                } else if !state.selected_categories.is_empty() {
                    state.selected_categories.clear();
                    needs_refresh = true;
                } else if !state.selected_locations.is_empty() {
                    state.selected_locations.clear();
                    needs_refresh = true;
                }
                if needs_refresh {
                    state.refresh_filtered_view();
                }
            }
            KeyCode::Down if key.modifiers.contains(KeyModifiers::SHIFT) => {
                state.details_scroll = state.details_scroll.saturating_add(1);
            }
            KeyCode::Up if key.modifiers.contains(KeyModifiers::SHIFT) => {
                state.details_scroll = state.details_scroll.saturating_sub(1);
            }
            KeyCode::Char('?') => {
                state.mode = InputMode::Help(crate::help::HelpTab::Shortcuts);
                state.edit_scroll_offset = 0;
            }
            KeyCode::Char('w') => {
                if state.active_search_query.contains(&state.quick_filter_term) {
                    state.active_search_query = state
                        .active_search_query
                        .replace(&state.quick_filter_term, "")
                        .trim()
                        .to_string();
                } else {
                    if state.active_search_query.is_empty() {
                        state.active_search_query = state.quick_filter_term.clone();
                    } else {
                        state.active_search_query =
                            format!("{} {}", state.quick_filter_term, state.active_search_query);
                    }
                }
                state.refresh_filtered_view();
            }
            KeyCode::Char('q') => return Some(Action::Quit),
            KeyCode::Char('r') => {
                state.pending_refresh_generation = state.edit_generation;
                return Some(Action::Refresh);
            }
            KeyCode::Char('f') => {
                let intent = AppIntent::FocusTaskTree {
                    uid: state.get_selected_task().map(|t| t.uid.clone()),
                };
                let config = Config::load(state.ctx.as_ref()).unwrap_or_default();
                let _ = state.apply_task_intent(&intent, &config);
                state.refresh_filtered_view();
            }
            KeyCode::Char('R') => {
                // Weighted-random jump to a task (uppercase R)
                let real_tasks: Vec<Task> = state
                    .tasks
                    .iter()
                    .filter_map(|item| {
                        if let TaskListItem::Task(task) = item {
                            Some((**task).clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                if let Some(idx) = select_weighted_random_index(&real_tasks, state.default_priority)
                {
                    // real_tasks drops the group control rows interleaved in
                    // state.tasks, so map the chosen uid back to its full-list position.
                    let target_uid = &real_tasks[idx].uid;
                    if let Some(pos) = state.tasks.iter().position(
                        |item| matches!(item, TaskListItem::Task(t) if &t.uid == target_uid),
                    ) {
                        state.list_state.select(Some(pos));
                        state.message = rust_i18n::t!("jumped_to_task").to_string();
                    }
                }
            }

            // Quick log: start a session input for the selected task
            // OR jump to today in Journal view
            KeyCode::Char('t') => {
                if state.sidebar_mode == SidebarMode::Journal {
                    state.journal_date = chrono::Local::now().date_naive();
                    state.journal_editing_uid = None;
                    state.active_focus = Focus::Calendar;
                    state.update_journal_editing_uid();
                    state.refresh_filtered_view();
                } else if let Some(summary) = state.get_selected_task().map(|t| t.summary.clone()) {
                    state.mode = InputMode::AddingSession;
                    state.reset_input();
                    state.message = format!(
                        "{} ({} {}):",
                        t!("tui_log_time_prompt", name = summary),
                        t!("eg"),
                        random_session_example()
                    );
                }
            }

            // Manage sessions: open session list popup for selected task
            KeyCode::Char('T') => {
                if let Some(sessions) = state.get_selected_task().map(|t| t.sessions.clone()) {
                    let mut items = Vec::new();
                    for (i, session) in sessions.iter().enumerate() {
                        let s_dt = chrono::DateTime::from_timestamp(session.start, 0)
                            .unwrap_or(chrono::DateTime::UNIX_EPOCH)
                            .with_timezone(&chrono::Local);
                        let e_dt = chrono::DateTime::from_timestamp(session.end, 0)
                            .unwrap_or(chrono::DateTime::UNIX_EPOCH)
                            .with_timezone(&chrono::Local);
                        let dur = (session.end - session.start) / 60;
                        let display = format!(
                            "{} {}-{} ({})",
                            s_dt.format("%Y-%m-%d"),
                            s_dt.format("%H:%M"),
                            e_dt.format("%H:%M"),
                            crate::model::parser::format_duration_human(dur as u32)
                        );
                        items.push((i, display));
                    }
                    if !items.is_empty() {
                        state.session_items = items;
                        state.session_selection_state.select(Some(0));
                        state.mode = InputMode::ManagingSessions;
                        state.message = t!("tui_manage_sessions_prompt").to_string();
                    } else {
                        state.message = t!("no_sessions_recorded").to_string();
                    }
                }
            }

            KeyCode::Char(' ') => {
                let is_shift = key.modifiers.contains(KeyModifiers::SHIFT);
                if state.active_focus == Focus::Main {
                    if let Some(view_task) = state.get_selected_task() {
                        if view_task.etag == PENDING_REFRESH_ETAG || view_task.is_note {
                            return None;
                        }
                        let uid = view_task.uid.clone();

                        let intent = if is_shift {
                            if view_task.rrule.is_some() {
                                AppIntent::ToggleTaskShift { uid: uid.clone() }
                            } else if view_task.has_subtasks {
                                AppIntent::CompleteTree { uid: uid.clone() }
                            } else {
                                AppIntent::ToggleTask { uid: uid.clone() }
                            }
                        } else {
                            AppIntent::ToggleTask { uid: uid.clone() }
                        };
                        celebrate_completion_bell(state, &uid);
                        dispatch_intent_tui(state, intent, action_tx);
                        update_alarms(state);
                    }
                } else if state.active_focus == Focus::Sidebar
                    && state.sidebar_mode == SidebarMode::Calendars
                {
                    let target_href = if let Some(idx) = state.cal_state.selected() {
                        let filtered = state.get_filtered_calendars();
                        filtered.get(idx).map(|c| c.href.clone())
                    } else {
                        None
                    };

                    if let Some(href) = target_href
                        && state.active_cal_href.as_ref() != Some(&href)
                    {
                        if state.hidden_calendars.contains(&href) {
                            state.hidden_calendars.remove(&href);
                            let _ = action_tx.send(Action::ToggleCalendarVisibility(href)).await;
                        } else {
                            state.hidden_calendars.insert(href);
                        }
                        state.refresh_filtered_view();
                    }
                }
            }
            KeyCode::Char('s') => {
                if let Some(task) = state.get_selected_task() {
                    let uid = task.uid.clone();
                    let intent = if task.status == TaskStatus::InProcess {
                        AppIntent::PauseTask { uid }
                    } else {
                        AppIntent::StartTask { uid }
                    };
                    dispatch_intent_tui(state, intent, action_tx);
                    return None;
                }
            }
            KeyCode::Char('S') => {
                if let Some(uid) = state.get_selected_task().map(|t| t.uid.clone()) {
                    dispatch_intent_tui(state, AppIntent::StopTask { uid }, action_tx);
                    return None;
                }
            }
            KeyCode::Char('x') => {
                if state.active_focus == Focus::Main {
                    if state.sidebar_mode == SidebarMode::Journal {
                        // Safe ignore
                    } else if let Some(uid) = state.get_selected_task().map(|t| t.uid.clone()) {
                        dispatch_intent_tui(state, AppIntent::CancelTask { uid }, action_tx);
                        update_alarms(state);
                    }
                } else if state.active_focus == Focus::Sidebar
                    && state.sidebar_mode == SidebarMode::Goals
                    && let Some(idx) = state.cal_state.selected()
                {
                    delete_goal_at(state, idx);
                } else if state.sidebar_mode == SidebarMode::Journal
                    && state.active_focus == Focus::Sidebar
                    && let Some(idx) = state.cal_state.selected()
                    && let Some(page) = state.cached_journal_pages.get(idx)
                    && page.is_task
                {
                    delete_journal_page(state, page.key.clone(), action_tx);
                }
            }
            KeyCode::Char('+') => {
                if let Some(uid) = state.get_selected_task().map(|t| t.uid.clone()) {
                    dispatch_intent_tui(
                        state,
                        AppIntent::ChangePriority { uid, delta: 1 },
                        action_tx,
                    );
                }
            }
            KeyCode::Char('-') => {
                if let Some(uid) = state.get_selected_task().map(|t| t.uid.clone()) {
                    dispatch_intent_tui(
                        state,
                        AppIntent::ChangePriority { uid, delta: -1 },
                        action_tx,
                    );
                }
            }
            KeyCode::Delete => {
                if state.active_focus == Focus::Main {
                    if state.sidebar_mode == SidebarMode::Journal {
                        let uid_opt = state.journal_target_uid();

                        if let Some(uid) = uid_opt {
                            delete_journal_page(state, uid, action_tx);
                        }
                    } else if let Some(uid) = state.get_selected_task().map(|t| t.uid.clone()) {
                        let intent = if key.modifiers.contains(KeyModifiers::CONTROL) {
                            AppIntent::DeleteTaskTree { uid }
                        } else {
                            AppIntent::DeleteTask { uid }
                        };
                        dispatch_intent_tui(state, intent, action_tx);
                        update_alarms(state);
                    }
                } else if state.active_focus == Focus::Sidebar
                    && state.sidebar_mode == SidebarMode::Goals
                    && let Some(idx) = state.cal_state.selected()
                {
                    delete_goal_at(state, idx);
                } else if state.active_focus == Focus::Sidebar
                    && state.sidebar_mode == SidebarMode::Journal
                    && let Some(idx) = state.cal_state.selected()
                    && let Some(page) = state.cached_journal_pages.get(idx)
                    && page.is_task
                {
                    delete_journal_page(state, page.key.clone(), action_tx);
                }
            }
            KeyCode::Char('c') => {
                if let Some((child_uid, parent_uid)) = state.yank_pair() {
                    dispatch_intent_tui(
                        state,
                        AppIntent::MakeChild {
                            uid: child_uid,
                            parent_uid,
                        },
                        action_tx,
                    );
                    if !state.yank_lock_active {
                        state.yanked_uid = None;
                    }
                }
            }
            KeyCode::Char('C') => {
                let mut target_uid = None;
                if state.active_focus == Focus::Main {
                    if state.sidebar_mode == SidebarMode::Journal {
                        target_uid = state.journal_target_uid();
                    } else if let Some(task) = state.get_selected_task() {
                        target_uid = Some(task.uid.clone());
                    }
                } else if state.active_focus == Focus::Sidebar
                    && state.sidebar_mode == SidebarMode::Journal
                    && let Some(idx) = state.cal_state.selected()
                    && let Some(page) = state.cached_journal_pages.get(idx)
                    && page.is_task
                {
                    target_uid = Some(page.key.clone());
                }

                if let Some(uid) = target_uid {
                    if state.sidebar_mode == SidebarMode::Journal {
                        let summary = state.store.get_summary(&uid).unwrap_or_default();
                        // A real page inherits its context; a bare day context
                        // gets a plain sub-page marker.
                        state.input_buffer = state
                            .store
                            .get_task_ref(&uid)
                            .map(|t| t.initial_child_input())
                            .unwrap_or_else(|| "is:page ".to_string());
                        state.cursor_position = state.input_buffer.chars().count();

                        state.mode = InputMode::Creating;
                        state.creating_with_desc = false;
                        state.new_task_title.clear();
                        state.creating_child_of = Some(uid);
                        state.message = rust_i18n::t!("new_child_of", name = summary).to_string();
                    } else if let Some(task) = state.store.get_task_ref(&uid) {
                        let summary = task.summary.clone();
                        state.input_buffer = task.initial_child_input();
                        state.cursor_position = state.input_buffer.chars().count();

                        state.mode = InputMode::Creating;
                        state.creating_with_desc = false;
                        state.new_task_title.clear();
                        state.creating_child_of = Some(uid.clone());
                        state.message = rust_i18n::t!("new_child_of", name = summary).to_string();
                    }
                }
            }
            KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some(uid) = state.get_selected_task().map(|t| t.uid.clone()) {
                    dispatch_intent_tui(state, AppIntent::DuplicateTaskTree { uid }, action_tx);
                }
            }
            KeyCode::Char('[') => {
                if state.sidebar_mode == SidebarMode::Journal && state.active_focus == Focus::Main {
                    state.cycle_journal_calendar(false);
                }
            }
            KeyCode::Char(']') => {
                if state.sidebar_mode == SidebarMode::Journal && state.active_focus == Focus::Main {
                    state.cycle_journal_calendar(true);
                }
            }
            KeyCode::Char('Y') => {
                state.yank_lock_active = !state.yank_lock_active;
                state.needs_redraw = true;
            }
            KeyCode::Char('y') => {
                if let Some(t) = state.get_selected_task() {
                    let uid = t.uid.clone();
                    let summary = t.summary.clone();

                    // Yanking the already-yanked task clears the yank state.
                    if state.yanked_uid.as_deref() == Some(uid.as_str()) {
                        state.yanked_uid = None;
                        state.yank_lock_active = false;
                        state.message = rust_i18n::t!("yank_cleared").to_string();
                        state.needs_redraw = true;
                    } else {
                        // Compute the text to copy while only holding the immutable borrow,
                        // then mutate state (to avoid borrow-checker error).
                        let text = if t.description.is_empty() {
                            t.to_smart_string()
                        } else {
                            format!("{}\n\n{}", t.to_smart_string(), t.description)
                        };

                        // Now it's safe to update yank state
                        state.yanked_uid = Some(uid);

                        // Copy to clipboard using OSC 52 (base64 payload)
                        use base64::Engine;
                        let b64 = base64::engine::general_purpose::STANDARD.encode(text);
                        print!("\x1b]52;c;{}\x07", b64);
                        use std::io::Write;
                        let _ = std::io::stdout().flush();

                        state.message =
                            rust_i18n::t!("yanked_and_copied", summary = summary).to_string();
                    }
                }
            }
            KeyCode::Char('g') => {
                if state.sidebar_mode == SidebarMode::Journal
                    && state.active_focus == Focus::Calendar
                {
                    state.mode = InputMode::JumpingToDate;
                    state.input_buffer.clear();
                    state.cursor_position = 0;
                    state.message = rust_i18n::t!("journal_date_placeholder").to_string();
                } else if let Some(task) = state.get_selected_task() {
                    let uid = task.uid.clone();
                    let count = task.tree_location_count;

                    if count > 1 {
                        open_tree_locations_gpx(state, &uid);
                    } else if let Some(_geo) = &task.geo {
                        crate::system::open_url(&format!("geo:{}", _geo));
                        state.message = rust_i18n::t!("open_coordinates").to_string();
                    } else {
                        state.message = rust_i18n::t!("error_no_location").to_string();
                    }
                }
            }
            // Set the GPS coordinates of the selected location (locations
            // tab, sidebar focus). 'g' opens a task's geo: link; 'G' edits
            // the location's own coordinates.
            KeyCode::Char('G') => {
                if state.active_focus == Focus::Sidebar
                    && state.sidebar_mode == SidebarMode::Locations
                    && let Some(idx) = state.cal_state.selected()
                    && let Some(item) = state.cached_locations.get(idx)
                {
                    let name = item.full_key.clone();
                    // Pre-fill with the current coordinates, if any, so the
                    // prompt doubles as an editor; submitting empty input
                    // clears them.
                    state.input_buffer =
                        crate::model::parser::location_coords_from_aliases(&state.tag_aliases)
                            .get(&name)
                            .map(|(lat, lon)| format!("{}, {}", lat, lon))
                            .unwrap_or_default();
                    state.cursor_position = state.input_buffer.chars().count();
                    state.prompt_error = false;
                    state.mode = InputMode::EditingLocationCoords(name);
                    state.message = rust_i18n::t!("location_coords_prompt").to_string();
                }
            }
            // Set this device's current location (locations tab, sidebar
            // focus). 'P' for position: the prompt is pre-filled with the
            // selected place's name, so Enter marks it current; the input
            // also accepts raw coordinates, and empty input clears.
            KeyCode::Char('P') => {
                if state.active_focus == Focus::Sidebar
                    && state.sidebar_mode == SidebarMode::Locations
                    && let Some(idx) = state.cal_state.selected()
                    && let Some(item) = state.cached_locations.get(idx)
                {
                    state.input_buffer = item.full_key.clone();
                    state.cursor_position = state.input_buffer.chars().count();
                    state.prompt_error = false;
                    state.mode = InputMode::EditingCurrentLocation;
                    state.message = rust_i18n::t!("current_location_title").to_string();
                }
            }
            KeyCode::Char('o') => {
                if let Some(task) = state.get_selected_task() {
                    if let Some(_url) = &task.url {
                        crate::system::open_url(_url);
                        state.message = rust_i18n::t!("open_url").to_string();
                    } else {
                        state.message = rust_i18n::t!("error_no_url").to_string();
                    }
                }
            }
            KeyCode::Char('b') => {
                if let Some((curr_uid, yanked_uid)) = state.yank_pair() {
                    if curr_uid == yanked_uid {
                        state.message = rust_i18n::t!("error_cannot_depend_on_self").to_string();
                    } else {
                        dispatch_intent_tui(
                            state,
                            AppIntent::AddDependency {
                                uid: curr_uid,
                                blocker_uid: yanked_uid,
                            },
                            action_tx,
                        );
                        if !state.yank_lock_active {
                            state.yanked_uid = None;
                        }
                    }
                }
            }
            KeyCode::Char('l') => {
                if state.sidebar_mode == SidebarMode::Journal
                    && state.active_focus == Focus::Calendar
                {
                    state.journal_date += chrono::Duration::days(1);
                    state.journal_editing_uid = None;
                    state.refresh_filtered_view();
                } else if let Some((curr_uid, yanked_uid)) = state.yank_pair() {
                    if curr_uid == yanked_uid {
                        state.message = rust_i18n::t!("error_cannot_relate_to_self").to_string();
                    } else {
                        dispatch_intent_tui(
                            state,
                            AppIntent::AddRelatedTo {
                                uid: curr_uid,
                                related_uid: yanked_uid,
                            },
                            action_tx,
                        );
                        if !state.yank_lock_active {
                            state.yanked_uid = None;
                        }
                    }
                }
            }
            KeyCode::Char('.') | KeyCode::Char('>') => {
                if state.active_focus == Focus::Main
                    && let Some(idx) = state.list_state.selected()
                    && idx > 0
                    && idx < state.tasks.len()
                    && let (Some(parent_task), Some(current_task)) = (
                        state.get_task_at_index(idx - 1),
                        state.get_task_at_index(idx),
                    )
                {
                    let parent_uid = parent_task.uid.clone();
                    let current_uid = current_task.uid.clone();
                    let config = Config::load(state.ctx.as_ref()).unwrap_or_default();
                    let intent = AppIntent::MakeChild {
                        uid: current_uid.clone(),
                        parent_uid: parent_uid.clone(),
                    };

                    let actions = state.apply_task_intent(&intent, &config);
                    state.refresh_filtered_view();
                    if !actions.is_empty() {
                        send_persist_batch(action_tx, actions);
                    }
                }
            }
            KeyCode::Char(',') | KeyCode::Char('<') => {
                if state.active_focus == Focus::Main
                    && let Some(view_task) = state.get_selected_task()
                    && view_task.parent_uid.is_some()
                {
                    let uid = view_task.uid.clone();
                    dispatch_intent_tui(state, AppIntent::RemoveParent { uid }, action_tx);
                } else if state.sidebar_mode == SidebarMode::Journal {
                    // Promote a page: the one open in the day pane, or the one
                    // selected in the Pages list.
                    let uid = if state.active_focus == Focus::Sidebar {
                        state
                            .cal_state
                            .selected()
                            .and_then(|idx| state.cached_journal_pages.get(idx))
                            .filter(|page| page.is_task)
                            .map(|page| page.key.clone())
                    } else {
                        state.journal_editing_uid.clone()
                    };
                    if let Some(uid) = uid
                        && let Some(task) = state.store.get_task_ref(&uid)
                        && task.parent_uid.is_some()
                    {
                        dispatch_intent_tui(state, AppIntent::RemoveParent { uid }, action_tx);
                    }
                }
            }
            KeyCode::Char('X') => {
                // Step 1: Select source local calendar
                state.export_source_calendars = state
                    .calendars
                    .iter()
                    .filter(|c| {
                        c.href.starts_with("local://")
                            && !state.disabled_calendars.contains(&c.href)
                            && c.href != crate::storage::LOCAL_TRASH_HREF
                    })
                    .cloned()
                    .collect();
                if !state.export_source_calendars.is_empty() {
                    state.export_source_selection_state.select(Some(0));
                    state.mode = InputMode::SelectingExportSource;
                    state.message = rust_i18n::t!("tui_export_select_source").to_string();
                }
            }
            KeyCode::Char('M') => {
                let task_opt = if state.sidebar_mode == SidebarMode::Journal
                    && state.active_focus == Focus::Main
                {
                    state
                        .journal_target_uid()
                        .and_then(|uid| state.store.get_task_ref(&uid).cloned())
                } else {
                    state.get_selected_task().cloned()
                };

                if let Some(task) = task_opt {
                    let current_href = task.calendar_href.clone();
                    let has_subtasks = task.has_subtasks;
                    let move_targets = state.move_targets_for(&current_href, has_subtasks);
                    if !move_targets.is_empty() {
                        state.move_targets = move_targets;
                        state.move_selection_state.select(Some(0));
                        state.mode = InputMode::Moving;
                        state.moving_tree = has_subtasks;
                        state.moving_task_uid = Some(task.uid.clone());

                        state.message = if has_subtasks {
                            format!(
                                "{} ({})",
                                rust_i18n::t!("tui_select_calendar_prompt"),
                                rust_i18n::t!("tui_move_toggle")
                            )
                        } else {
                            rust_i18n::t!("tui_select_calendar_prompt").to_string()
                        };
                    }
                }
            }
            KeyCode::Down
                if key.modifiers.contains(KeyModifiers::ALT)
                    && state.active_focus == Focus::Main =>
            {
                if let Some(task) = state.get_selected_task().cloned() {
                    let uid = task.uid.clone();
                    dispatch_intent_tui(
                        state,
                        AppIntent::MoveNodeDown { uid: uid.clone() },
                        action_tx,
                    );
                    if let Some(idx) = state.find_task_index_by_uid(&uid) {
                        state.list_state.select(Some(idx));
                    }
                }
            }
            KeyCode::Up
                if key.modifiers.contains(KeyModifiers::ALT)
                    && state.active_focus == Focus::Main =>
            {
                if let Some(task) = state.get_selected_task().cloned() {
                    let uid = task.uid.clone();
                    dispatch_intent_tui(
                        state,
                        AppIntent::MoveNodeUp { uid: uid.clone() },
                        action_tx,
                    );
                    if let Some(idx) = state.find_task_index_by_uid(&uid) {
                        state.list_state.select(Some(idx));
                    }
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if state.sidebar_mode == SidebarMode::Journal
                    && state.active_focus == Focus::Calendar
                {
                    state.journal_date += chrono::Duration::days(7);
                    state.journal_editing_uid = None;
                    state.refresh_filtered_view();
                } else {
                    state.next();
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if state.sidebar_mode == SidebarMode::Journal
                    && state.active_focus == Focus::Calendar
                {
                    state.journal_date -= chrono::Duration::days(7);
                    state.journal_editing_uid = None;
                    state.refresh_filtered_view();
                } else {
                    state.previous();
                }
            }
            KeyCode::PageDown => state.jump_forward(10),
            KeyCode::PageUp => state.jump_backward(10),
            KeyCode::Home => state.jump_to_start(),
            KeyCode::End => state.jump_to_end(),
            KeyCode::Tab => state.cycle_focus(true),
            KeyCode::Char('1') => {
                if state.show_calendars_tab {
                    state.sidebar_mode = SidebarMode::Calendars;
                    state.normalize_focus();
                    state.refresh_filtered_view();
                }
            }
            KeyCode::Char('2') => {
                if state.show_tags_tab {
                    state.sidebar_mode = SidebarMode::Categories;
                    state.normalize_focus();
                    state.refresh_filtered_view();
                }
            }
            KeyCode::Char('z') | KeyCode::Char('Z') if is_undo(&key) => {
                if let Some(record) = state.undo_history.pop_undo() {
                    state.edit_generation = state.edit_generation.wrapping_add(1);
                    state.store.apply_actions(&record.reverse);
                    state.undo_history.push_redo(record.clone());
                    state.refresh_filtered_view();

                    if let Some(uid) = &record.primary_uid
                        && let Some(idx) = state.find_task_index_by_uid(uid)
                    {
                        state.list_state.select(Some(idx));
                    }

                    send_persist_batch(action_tx, record.reverse);
                    state.message =
                        rust_i18n::t!("task_action_undone", desc = record.description).to_string();
                }
            }
            KeyCode::Char('z') => {
                if state.active_focus == Focus::Main {
                    if let Some(task) = state.get_selected_task() {
                        let uid = task.uid.clone();
                        let new_state = !task.collapsed;

                        // TUI custom state logic
                        let is_searching = state.mode == InputMode::Searching
                            || !state.active_search_query.is_empty();
                        if is_searching {
                            if new_state {
                                state.search_collapsed_tasks.insert(uid.clone());
                            } else {
                                state.search_collapsed_tasks.remove(&uid);
                            }
                        }

                        dispatch_intent_tui(
                            state,
                            AppIntent::SetTreeCollapse {
                                uid,
                                collapsed: new_state,
                            },
                            action_tx,
                        );
                    }
                } else if state.active_focus == Focus::Sidebar {
                    match state.sidebar_mode {
                        SidebarMode::Categories => {
                            if let Some(idx) = state.cal_state.selected()
                                && let Some(item) = state.cached_categories.get(idx)
                                && item.has_children
                            {
                                state.toggle_expanded_tag(item.full_key.clone());
                            }
                        }
                        SidebarMode::Locations => {
                            if let Some(idx) = state.cal_state.selected()
                                && let Some(item) = state.cached_locations.get(idx)
                                && item.has_children
                            {
                                let key = item.full_key.clone();
                                if !state.expanded_locations.remove(&key) {
                                    state.expanded_locations.insert(key);
                                }
                                state.refresh_filtered_view();
                                if let Ok(mut cfg) = Config::load(state.ctx.as_ref()) {
                                    cfg.expanded_locations =
                                        state.expanded_locations.iter().cloned().collect();
                                    let _ = cfg.save(state.ctx.as_ref());
                                }
                            }
                        }
                        SidebarMode::Journal => {
                            if let Some(idx) = state.cal_state.selected()
                                && let Some(page) = state.cached_journal_pages.get(idx)
                            {
                                if page.is_task {
                                    dispatch_intent_tui(
                                        state,
                                        AppIntent::ToggleTreeCollapse {
                                            uid: page.key.clone(),
                                        },
                                        action_tx,
                                    );
                                } else if !page.is_context {
                                    state.toggle_expanded_tag(page.key.clone());
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            KeyCode::Char('3') => {
                if state.show_locations_tab {
                    state.sidebar_mode = SidebarMode::Locations;
                    state.normalize_focus();
                    state.refresh_filtered_view();
                }
            }
            KeyCode::Char('4') => {
                if state.show_goals_tab {
                    state.sidebar_mode = SidebarMode::Goals;
                    state.normalize_focus();
                    state.refresh_filtered_view();
                }
            }
            KeyCode::Char('5') => {
                if state.show_journal_tab {
                    state.sidebar_mode = SidebarMode::Journal;
                    // Land on the page list; Tab reaches the calendar.
                    state.active_focus = Focus::Sidebar;
                    state.refresh_filtered_view();
                }
            }
            KeyCode::Char('m') => {
                state.match_all_categories = !state.match_all_categories;
                state.refresh_filtered_view();
            }
            KeyCode::Char('H') => {
                state.hide_completed = !state.hide_completed;
                state.refresh_filtered_view();
            }
            KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                state.sort_standard_by_priority = !state.sort_standard_by_priority;
                state.refresh_filtered_view();
                state.message = if state.sort_standard_by_priority {
                    rust_i18n::t!("sort_standard_by_priority").to_string()
                } else {
                    rust_i18n::t!("sort_standard_by_date").to_string()
                };
            }
            KeyCode::Char('L') => {
                open_relationship_browser(state);
            }
            KeyCode::Char('*') => {
                let mut needs_refresh = false;

                if !state.active_search_query.is_empty() {
                    state.active_search_query.clear();
                    state.search_collapsed_tasks.clear();
                    needs_refresh = true;
                }

                if state.focused_task_uid.is_some() {
                    let intent = AppIntent::FocusTaskTree { uid: None };
                    let config = Config::load(state.ctx.as_ref()).unwrap_or_default();
                    let _ = state.apply_task_intent(&intent, &config);
                    needs_refresh = true;
                }

                if !state.selected_categories.is_empty() {
                    state.selected_categories.clear();
                    needs_refresh = true;
                }

                if !state.selected_locations.is_empty() {
                    state.selected_locations.clear();
                    needs_refresh = true;
                }

                if needs_refresh {
                    state.refresh_filtered_view();
                } else {
                    if state.sidebar_mode == SidebarMode::Calendars {
                        let are_all_visible = state
                            .get_filtered_calendars()
                            .iter()
                            .filter(|c| !crate::storage::is_system_calendar(&c.href))
                            .all(|c| !state.hidden_calendars.contains(&c.href));

                        if are_all_visible {
                            for cal in &state.calendars {
                                if state.active_cal_href.as_ref() != Some(&cal.href) {
                                    state.hidden_calendars.insert(cal.href.clone());
                                }
                            }
                        } else {
                            state.hidden_calendars.clear();
                            // Re-hide system calendars if not active
                            if state.active_cal_href.as_deref()
                                != Some(crate::storage::LOCAL_TRASH_HREF)
                            {
                                state
                                    .hidden_calendars
                                    .insert(crate::storage::LOCAL_TRASH_HREF.to_string());
                            }
                            if state.active_cal_href.as_deref()
                                != Some(crate::storage::LOCAL_RECOVERY_HREF)
                            {
                                state
                                    .hidden_calendars
                                    .insert(crate::storage::LOCAL_RECOVERY_HREF.to_string());
                            }
                            state.pending_refresh_generation = state.edit_generation;
                            let _ = action_tx.send(Action::Refresh).await;
                        }
                        state.refresh_filtered_view();
                    } else if state.sidebar_mode == SidebarMode::Journal {
                        state.active_focus = Focus::Main;
                    }
                }
            }
            KeyCode::Left | KeyCode::Char('h') => {
                if state.sidebar_mode == SidebarMode::Journal
                    && state.active_focus == Focus::Calendar
                {
                    state.journal_date -= chrono::Duration::days(1);
                    state.journal_editing_uid = None;
                    state.refresh_filtered_view();
                }
            }
            KeyCode::Right => {
                if state.sidebar_mode == SidebarMode::Journal
                    && state.active_focus == Focus::Calendar
                {
                    state.journal_date += chrono::Duration::days(1);
                    state.journal_editing_uid = None;
                    state.refresh_filtered_view();
                } else if state.active_focus == Focus::Sidebar {
                    match state.sidebar_mode {
                        SidebarMode::Calendars => {
                            let target_href = if let Some(idx) = state.cal_state.selected() {
                                let filtered = state.get_filtered_calendars();
                                filtered.get(idx).map(|c| c.href.clone())
                            } else {
                                None
                            };

                            if let Some(href) = target_href {
                                state.active_cal_href = Some(href.clone());
                                state.hidden_calendars.clear();
                                for c in &state.calendars {
                                    if c.href != href {
                                        state.hidden_calendars.insert(c.href.clone());
                                    }
                                }
                                state.refresh_filtered_view();
                                if href != LOCAL_CALENDAR_HREF {
                                    state.pending_refresh_generation = state.edit_generation;
                                    return Some(Action::IsolateCalendar(href));
                                }
                            }
                        }
                        SidebarMode::Categories => {
                            // Use cached categories derived from the last `filter()` call
                            let cats = &state.cached_categories;
                            if let Some(idx) = state.cal_state.selected()
                                && let Some(c) = cats.get(idx)
                            {
                                let c_clone = c.full_key.clone();
                                state.selected_categories.clear();
                                state.selected_categories.insert(c_clone.clone());
                                state.refresh_filtered_view();
                            }
                        }
                        SidebarMode::Locations => {
                            // Use cached locations derived from the last `filter()` call
                            let locs = &state.cached_locations;
                            if let Some(idx) = state.cal_state.selected()
                                && let Some(l) = locs.get(idx)
                            {
                                let l_clone = l.full_key.clone();
                                state.selected_locations.clear();
                                state.selected_locations.insert(l_clone.clone());
                                state.refresh_filtered_view();
                            }
                        }
                        SidebarMode::Goals => {
                            let mut keys: Vec<_> = state.goals.keys().cloned().collect();
                            keys.sort();
                            if let Some(idx) = state.cal_state.selected() {
                                if idx < keys.len() {
                                    let key = &keys[idx];
                                    if key.starts_with('#') {
                                        state.sidebar_mode = SidebarMode::Categories;
                                        state.selected_categories.clear();
                                        let tag = key.trim_start_matches('#').to_string();
                                        let tags = crate::model::parser::resolve_selection_aliases(
                                            &tag,
                                            false,
                                            &state.tag_aliases,
                                        );
                                        for t in tags {
                                            state.selected_categories.insert(t);
                                        }
                                    } else if key.starts_with("@@") {
                                        state.sidebar_mode = SidebarMode::Locations;
                                        state.selected_locations.clear();
                                        let loc = key.trim_start_matches("@@").to_string();
                                        let locs = crate::model::parser::resolve_selection_aliases(
                                            &loc,
                                            true,
                                            &state.tag_aliases,
                                        );
                                        for l in locs {
                                            state.selected_locations.insert(l);
                                        }
                                    }
                                    state.refresh_filtered_view();
                                } else {
                                    let task_idx = idx - keys.len();
                                    if let Some(task_goal) = state.cached_task_goals.get(task_idx) {
                                        let target_uid = task_goal.0.clone();
                                        if let Some(href) =
                                            state.store.index.get(&target_uid).cloned()
                                        {
                                            state.active_search_query.clear();
                                            state.selected_categories.clear();
                                            state.selected_locations.clear();

                                            if state.active_cal_href.as_ref() != Some(&href) {
                                                state.active_cal_href = Some(href.clone());
                                                state.hidden_calendars.remove(&href);
                                            }

                                            state.refresh_filtered_view();

                                            if let Some(t_idx) =
                                                state.find_task_index_by_uid(&target_uid)
                                            {
                                                state.list_state.select(Some(t_idx));
                                            }

                                            state.mode = InputMode::Normal;
                                            state.message =
                                                rust_i18n::t!("jumped_to_task").to_string();
                                        }
                                    }
                                }
                            }
                        }
                        SidebarMode::Journal => {
                            if let Some(idx) = state.cal_state.selected()
                                && let Some(page) = state.cached_journal_pages.get(idx)
                            {
                                if page.is_task {
                                    dispatch_intent_tui(
                                        state,
                                        AppIntent::ToggleTreeCollapse {
                                            uid: page.key.clone(),
                                        },
                                        action_tx,
                                    );
                                } else if !page.is_context {
                                    state.toggle_expanded_tag(page.key.clone());
                                }
                            }
                        }
                    }
                }
            }
            KeyCode::Enter => {
                if state.sidebar_mode == SidebarMode::Journal
                    && matches!(state.active_focus, Focus::Main | Focus::Calendar)
                {
                    edit_journal_in_external_editor(state, action_tx);
                    return None;
                }

                // If the main list has focus, handle expand/collapse control items first.
                if state.active_focus == Focus::Main {
                    if let Some(idx) = state.list_state.selected()
                        && let Some(task_item) = state.tasks.get(idx)
                    {
                        match task_item {
                            TaskListItem::ExpandGroup(key, _) => {
                                state.expanded_done_groups.insert(key.clone());
                                state.refresh_filtered_view();
                                return None;
                            }
                            TaskListItem::CollapseGroup(key, _) => {
                                state.expanded_done_groups.remove(key);
                                state.refresh_filtered_view();
                                return None;
                            }
                            TaskListItem::Task(_) => {
                                open_action_menu(state);
                                return None;
                            }
                        }
                    }
                } else if state.active_focus == Focus::Sidebar {
                    match state.sidebar_mode {
                        SidebarMode::Calendars => {
                            let target_href = if let Some(idx) = state.cal_state.selected() {
                                let filtered = state.get_filtered_calendars();
                                filtered.get(idx).map(|c| c.href.clone())
                            } else {
                                None
                            };

                            if let Some(href) = target_href {
                                state.active_cal_href = Some(href.clone());
                                state.hidden_calendars.remove(&href);
                                state.refresh_filtered_view();
                                if href != LOCAL_CALENDAR_HREF {
                                    state.pending_refresh_generation = state.edit_generation;
                                    return Some(Action::SwitchCalendar(href));
                                }
                            }
                        }
                        SidebarMode::Categories => {
                            // Use cached categories derived from the last `filter()` call
                            let cats = &state.cached_categories;
                            if let Some(idx) = state.cal_state.selected()
                                && let Some(c) = cats.get(idx)
                            {
                                let c_clone = c.full_key.clone();
                                if state.selected_categories.contains(&c_clone) {
                                    state.selected_categories.remove(&c_clone);
                                } else {
                                    state.selected_categories.insert(c_clone.clone());
                                }
                                state.refresh_filtered_view();
                            }
                        }
                        SidebarMode::Locations => {
                            // Use cached locations derived from the last `filter()` call
                            let locs = &state.cached_locations;
                            if let Some(idx) = state.cal_state.selected()
                                && let Some(l) = locs.get(idx)
                            {
                                let l_clone = l.full_key.clone();
                                if state.selected_locations.contains(&l_clone) {
                                    state.selected_locations.remove(&l_clone);
                                } else {
                                    state.selected_locations.insert(l_clone.clone());
                                }
                                state.refresh_filtered_view();
                            }
                        }
                        SidebarMode::Goals => {
                            let mut keys: Vec<_> = state.goals.keys().cloned().collect();
                            keys.sort();
                            if let Some(idx) = state.cal_state.selected()
                                && let Some(key) = keys.get(idx)
                            {
                                if key.starts_with('#') {
                                    state.sidebar_mode = SidebarMode::Categories;
                                    state.selected_categories.clear();
                                    let tag = key.trim_start_matches('#').to_string();
                                    let tags = crate::model::parser::resolve_selection_aliases(
                                        &tag,
                                        false,
                                        &state.tag_aliases,
                                    );
                                    for t in tags {
                                        state.selected_categories.insert(t);
                                    }
                                } else if key.starts_with("@@") {
                                    state.sidebar_mode = SidebarMode::Locations;
                                    state.selected_locations.clear();
                                    let loc = key.trim_start_matches("@@").to_string();
                                    let locs = crate::model::parser::resolve_selection_aliases(
                                        &loc,
                                        true,
                                        &state.tag_aliases,
                                    );
                                    for l in locs {
                                        state.selected_locations.insert(l);
                                    }
                                }
                                state.refresh_filtered_view();
                            }
                        }
                        SidebarMode::Journal => {
                            if let Some(idx) = state.cal_state.selected()
                                && let Some(page) = state.cached_journal_pages.get(idx)
                            {
                                if page.is_task {
                                    state.journal_editing_uid = Some(page.key.clone());
                                    state.active_focus = Focus::Main;
                                    state.details_scroll = 0;
                                    state.refresh_filtered_view();
                                } else if !page.is_context {
                                    state.toggle_expanded_tag(page.key.clone());
                                }
                            }
                        }
                    }
                }
            }
            KeyCode::Char('/') => {
                state.mode = InputMode::Searching;
                state.reset_input();
            }
            KeyCode::Char('a') => {
                if state.sidebar_mode == SidebarMode::Journal {
                    edit_journal_in_external_editor(state, action_tx);
                    return None;
                }

                state.mode = InputMode::Creating;
                state.reset_input();
                state.new_task_title.clear();
                state.creating_with_desc = false;
                state.message = rust_i18n::t!("new_task_prompt").to_string();
            }
            // Toggle the Archive flag on the selected/opened journal page.
            // Dated entries stay anchored to their date and are excluded.
            KeyCode::Char('A') => {
                if state.sidebar_mode == SidebarMode::Journal {
                    let uid = if state.active_focus == Focus::Sidebar {
                        state
                            .cal_state
                            .selected()
                            .and_then(|idx| state.cached_journal_pages.get(idx))
                            .filter(|page| page.is_task)
                            .map(|page| page.key.clone())
                    } else {
                        state.journal_editing_uid.clone()
                    };
                    if let Some(uid) = uid
                        && let Some(t) = state.store.get_task_ref(&uid)
                        && t.is_journal
                        && t.dtstart.is_none()
                    {
                        dispatch_intent_tui(state, AppIntent::ToggleArchive { uid }, action_tx);
                    }
                }
            }
            KeyCode::Char('e') => {
                if state.sidebar_mode == SidebarMode::Journal {
                    // The journal tab edits the title the way the collections
                    // tab does: the smart string in the input line.
                    let target_uid = if state.active_focus == Focus::Sidebar {
                        state
                            .cal_state
                            .selected()
                            .and_then(|idx| state.cached_journal_pages.get(idx))
                            .filter(|page| page.is_task)
                            .map(|page| page.key.clone())
                            .or_else(|| state.journal_target_uid())
                    } else {
                        state.journal_target_uid()
                    };
                    if let Some(uid) = target_uid
                        && let Some(t) = state.store.get_task_ref(&uid)
                    {
                        state.input_buffer = t.to_smart_string();
                        state.cursor_position = state.input_buffer.chars().count();
                        state.editing_uid = Some(uid);
                        state.mode = InputMode::Editing;
                    }
                    return None;
                }
                if let Some(t) = state.get_selected_task() {
                    let smart_string = t.to_smart_string();
                    let uid = t.uid.clone();
                    state.input_buffer = smart_string;
                    state.cursor_position = state.input_buffer.chars().count();
                    state.editing_uid = Some(uid);
                    state.mode = InputMode::Editing;
                }
            }
            KeyCode::Char('E') => {
                if state.sidebar_mode == SidebarMode::Journal {
                    // The journal tab edits the body the way the collections
                    // tab does: the merged description in the editor.
                    let page_uid = if state.active_focus == Focus::Sidebar {
                        state
                            .cal_state
                            .selected()
                            .and_then(|idx| state.cached_journal_pages.get(idx))
                            .filter(|page| page.is_task)
                            .map(|page| page.key.clone())
                    } else {
                        state.journal_editing_uid.clone()
                    };
                    edit_journal_description(state, action_tx, page_uid);
                    return None;
                }
                if let Some(t) = state.get_selected_task() {
                    let uid = t.uid.clone();
                    if state.store.get_task_ref(&uid).is_some() {
                        // The subtree minus the root line: child shadows
                        // render inline, and a save re-binds what the user
                        // saw.
                        let desc = crate::model::extractor::serialize_merged_description(
                            &state.store,
                            &uid,
                            &state.calendars,
                        );
                        match run_external_editor(&desc, state.ctx.as_ref()) {
                            Ok(Some(new_desc)) => {
                                if new_desc != desc {
                                    state.input_buffer = new_desc;
                                    state.editing_uid = Some(uid);
                                    state.mode = InputMode::EditingDescription;
                                    save_description(state, action_tx);
                                }
                                state.needs_redraw = true;
                                return None;
                            }
                            Ok(None) => {
                                state.input_buffer = desc.clone();
                                state.cursor_position = state.input_buffer.chars().count();
                                state.edit_scroll_offset = 0;
                                state.edit_scroll_x = 0;
                                state.editing_uid = Some(uid.clone());
                                state.mode = InputMode::EditingDescription;
                            }
                            Err(e) => {
                                state.message = e;
                                state.input_buffer = desc.clone();
                                state.cursor_position = state.input_buffer.chars().count();
                                state.edit_scroll_offset = 0;
                                state.edit_scroll_x = 0;
                                state.editing_uid = Some(uid.clone());
                                state.mode = InputMode::EditingDescription;
                                state.needs_redraw = true;
                            }
                        }
                    }
                }
            }
            _ => {}
        },
        InputMode::AddingSession => match key.code {
            KeyCode::Enter => {
                let input = state.input_buffer.clone();
                if let Some(session) = crate::model::parser::parse_session_input(&input) {
                    if let Some(uid) = state.get_selected_task().map(|t| t.uid.clone())
                        && let Some((t_mut, _)) = state.store.get_task_mut(&uid)
                    {
                        state.edit_generation = state.edit_generation.wrapping_add(1);
                        t_mut.add_session(session);
                        t_mut.sequence += 1;
                        let cloned = t_mut.clone();
                        state.refresh_filtered_view();
                        state.mode = InputMode::Normal;
                        state.reset_input();
                        send_persist_batch(action_tx, vec![crate::journal::Action::Update(cloned)]);
                    }
                } else {
                    state.message = rust_i18n::t!("error_failed_to_parse_time").to_string();
                }
            }
            KeyCode::Esc => {
                state.mode = InputMode::Normal;
                state.reset_input();
            }
            KeyCode::Char(c) => state.enter_char(c),
            KeyCode::Backspace => state.delete_char(),
            KeyCode::Left => state.move_cursor_left(),
            KeyCode::Right => state.move_cursor_right(),
            _ => {}
        },

        InputMode::ManagingSessions => match key.code {
            KeyCode::Esc => {
                state.mode = InputMode::Normal;
                state.message = String::new();
            }
            KeyCode::Down | KeyCode::Char('j') => state.next_session(),
            KeyCode::Up | KeyCode::Char('k') => state.previous_session(),
            KeyCode::Delete | KeyCode::Char('x') => {
                if let Some(idx) = state.session_selection_state.selected()
                    && let Some(&(real_idx, _)) = state.session_items.get(idx)
                    && let Some(uid) = state.get_selected_task().map(|t| t.uid.clone())
                    && let Some((t_mut, _)) = state.store.get_task_mut(&uid)
                {
                    state.edit_generation = state.edit_generation.wrapping_add(1);
                    t_mut.remove_session(real_idx);
                    t_mut.sequence += 1;
                    let cloned = t_mut.clone();
                    state.mode = InputMode::Normal;
                    state.refresh_filtered_view();
                    send_persist_batch(action_tx, vec![crate::journal::Action::Update(cloned)]);
                }
            }
            KeyCode::Char('e') | KeyCode::Enter => {
                if let Some(idx) = state.session_selection_state.selected()
                    && let Some(&(real_idx, _)) = state.session_items.get(idx)
                    && let Some(task) = state.get_selected_task()
                    && let Some(session) = task.sessions.get(real_idx)
                {
                    let s_dt = chrono::DateTime::from_timestamp(session.start, 0)
                        .unwrap_or(chrono::DateTime::UNIX_EPOCH)
                        .with_timezone(&chrono::Local);
                    let e_dt = chrono::DateTime::from_timestamp(session.end, 0)
                        .unwrap_or(chrono::DateTime::UNIX_EPOCH)
                        .with_timezone(&chrono::Local);
                    let prefill = format!(
                        "{} {}-{}",
                        s_dt.format("%Y-%m-%d"),
                        s_dt.format("%H:%M"),
                        e_dt.format("%H:%M")
                    );

                    let uid = task.uid.clone();
                    state.input_buffer = prefill;
                    state.cursor_position = state.input_buffer.chars().count();
                    state.mode = InputMode::EditingSession(uid, real_idx);
                    state.message = rust_i18n::t!("edit").to_string();
                }
            }
            _ => {}
        },

        InputMode::EditingSession(ref uid, idx) => match key.code {
            KeyCode::Enter => {
                let input = state.input_buffer.clone();
                if let Some(session) = crate::model::parser::parse_session_input(&input) {
                    let uid_clone = uid.clone();
                    if let Some((t_mut, _)) = state.store.get_task_mut(&uid_clone) {
                        state.edit_generation = state.edit_generation.wrapping_add(1);
                        t_mut.remove_session(idx);
                        t_mut.add_session(session);
                        t_mut.sequence += 1;
                        let cloned = t_mut.clone();
                        state.refresh_filtered_view();
                        state.mode = InputMode::Normal;
                        state.reset_input();
                        send_persist_batch(action_tx, vec![crate::journal::Action::Update(cloned)]);
                    }
                } else {
                    state.message = rust_i18n::t!("error_failed_to_parse_time").to_string();
                }
            }
            KeyCode::Esc => {
                state.mode = InputMode::Normal;
                state.reset_input();
            }
            KeyCode::Char(c) => state.enter_char(c),
            KeyCode::Backspace => state.delete_char(),
            KeyCode::Left => state.move_cursor_left(),
            KeyCode::Right => state.move_cursor_right(),
            _ => {}
        },

        InputMode::Moving => match key.code {
            KeyCode::Esc => {
                state.mode = InputMode::Normal;
                state.message = String::new();
                state.moving_task_uid = None;
            }
            KeyCode::Char('t') | KeyCode::Char('T') => {
                if let Some(uid) = &state.moving_task_uid
                    && let Some(task) = state.store.get_task_ref(uid)
                    && state.store.children_index.contains_key(uid)
                {
                    let current_href = task.calendar_href.clone();
                    let new_moving_tree = !state.moving_tree;
                    let move_targets = state.move_targets_for(&current_href, new_moving_tree);
                    state.moving_tree = new_moving_tree;
                    state.move_targets = move_targets;
                    if let Some(idx) = state.move_selection_state.selected()
                        && idx >= state.move_targets.len()
                        && !state.move_targets.is_empty()
                    {
                        state
                            .move_selection_state
                            .select(Some(state.move_targets.len() - 1));
                    }
                }
            }
            KeyCode::Down | KeyCode::Char('j') => state.next_move_target(),
            KeyCode::Up | KeyCode::Char('k') => state.previous_move_target(),
            KeyCode::Enter => {
                let data = if let Some(uid) = &state.moving_task_uid {
                    if let Some(idx) = state.move_selection_state.selected() {
                        state
                            .move_targets
                            .get(idx)
                            .map(|target_cal| (uid.clone(), target_cal.href.clone()))
                    } else {
                        None
                    }
                } else {
                    None
                };

                if let Some((uid, target_href)) = data {
                    let intent = if state.moving_tree {
                        AppIntent::MoveTaskTree {
                            uid,
                            target_href: target_href.clone(),
                        }
                    } else {
                        AppIntent::MoveTask {
                            uid,
                            target_href: target_href.clone(),
                        }
                    };

                    dispatch_intent_tui(state, intent, action_tx);

                    if state.sidebar_mode == SidebarMode::Journal {
                        state.active_cal_href = Some(target_href);
                    }

                    update_alarms(state);
                    state.message = rust_i18n::t!("moving_task").to_string();
                    state.mode = InputMode::Normal;
                    state.moving_task_uid = None;
                } else {
                    state.mode = InputMode::Normal;
                    state.moving_task_uid = None;
                }
            }
            _ => {}
        },
        InputMode::SelectingExportSource => match key.code {
            KeyCode::Esc => {
                state.mode = InputMode::Normal;
                state.message = String::new();
            }
            KeyCode::Down | KeyCode::Char('j') => state.next_export_source(),
            KeyCode::Up | KeyCode::Char('k') => state.previous_export_source(),
            KeyCode::Enter => {
                if let Some(idx) = state.export_source_selection_state.selected()
                    && let Some(source) = state.export_source_calendars.get(idx)
                {
                    // Step 2: Now select destination remote calendar
                    state.export_targets = state
                        .calendars
                        .iter()
                        .filter(|c| {
                            !c.href.starts_with("local://")
                                && !state.disabled_calendars.contains(&c.href)
                        })
                        .cloned()
                        .collect();
                    if !state.export_targets.is_empty() {
                        state.export_selection_state.select(Some(0));
                        state.mode = InputMode::Exporting;
                        state.message = rust_i18n::t!(
                            "exporting_select_destination",
                            name = source.name.clone()
                        )
                        .to_string();
                    } else {
                        state.mode = InputMode::Normal;
                        state.message =
                            rust_i18n::t!("error_no_remote_calendars_export").to_string();
                    }
                }
            }
            _ => {}
        },
        InputMode::Exporting => match key.code {
            KeyCode::Esc => {
                state.mode = InputMode::Normal;
                state.message = String::new();
            }
            KeyCode::Down | KeyCode::Char('j') => state.next_export_target(),
            KeyCode::Up | KeyCode::Char('k') => state.previous_export_target(),
            KeyCode::Enter => {
                if let Some(source_idx) = state.export_source_selection_state.selected()
                    && let Some(source) = state.export_source_calendars.get(source_idx)
                    && let Some(target_idx) = state.export_selection_state.selected()
                    && let Some(target) = state.export_targets.get(target_idx)
                {
                    let source_href = source.href.clone();
                    let target_href = target.href.clone();
                    state.mode = InputMode::Normal;
                    state.message = String::new();
                    return Some(Action::MigrateLocal(source_href, target_href));
                }
            }
            _ => {}
        },
        InputMode::RelationshipBrowsing => match key.code {
            KeyCode::Esc => {
                state.mode = InputMode::Normal;
                state.message = String::new();
            }
            KeyCode::Down | KeyCode::Char('j') => state.next_relationship(),
            KeyCode::Up | KeyCode::Char('k') => state.previous_relationship(),
            KeyCode::Delete | KeyCode::Char('x') => {
                if let Some(idx) = state.relationship_selection_state.selected()
                    && let Some((target_uid, _, rel_type)) = state.relationship_items.get(idx)
                    && let Some(curr_uid) = state.get_selected_task().map(|t| t.uid.clone())
                {
                    let mut intent = None;

                    if rel_type == "dependency" {
                        intent = Some(AppIntent::RemoveDependency {
                            uid: curr_uid,
                            blocker_uid: target_uid.clone(),
                        });
                    } else if rel_type == "related_to" {
                        intent = Some(AppIntent::RemoveRelatedTo {
                            uid: curr_uid,
                            related_uid: target_uid.clone(),
                        });
                    } else if rel_type == "related_from" {
                        intent = Some(AppIntent::RemoveRelatedTo {
                            uid: target_uid.clone(),
                            related_uid: curr_uid,
                        });
                    } else if rel_type == "blocking" {
                        intent = Some(AppIntent::RemoveDependency {
                            uid: target_uid.clone(),
                            blocker_uid: curr_uid,
                        });
                    } else if rel_type == "parent" {
                        intent = Some(AppIntent::RemoveParent { uid: curr_uid });
                    }

                    if let Some(i) = intent {
                        dispatch_intent_tui(state, i, action_tx);
                    }
                    state.mode = InputMode::Normal;
                    state.message = String::new();
                }
            }
            KeyCode::Enter => {
                if let Some(idx) = state.relationship_selection_state.selected()
                    && let Some((target_uid, _, rel_type)) = state.relationship_items.get(idx)
                {
                    let target_uid = target_uid.clone();
                    let rel_type = rel_type.clone();
                    if rel_type == "url" {
                        crate::system::open_url(&target_uid);
                        state.mode = InputMode::Normal;
                        state.message = rust_i18n::t!("open_url").to_string();
                        return None;
                    }

                    let curr_uid = state.get_selected_task().map(|t| t.uid.clone());
                    let actual_target = if rel_type == "wiki_link" {
                        match state
                            .store
                            .resolve_dependency_ref(&target_uid, curr_uid.as_deref())
                        {
                            Ok(uid) => uid,
                            Err(ref e)
                                if matches!(
                                    e,
                                    crate::store::DependencyRefError::Ambiguous { .. }
                                ) =>
                            {
                                state.mode = InputMode::Normal;
                                state.message = e.to_string();
                                return None;
                            }
                            Err(_) => {
                                // Not found: create the missing page(s) along the path.
                                let config = crate::config::Config::load(state.ctx.as_ref())
                                    .unwrap_or_default();
                                let def_time = chrono::NaiveTime::parse_from_str(
                                    &config.default_reminder_time,
                                    "%H:%M",
                                )
                                .ok();
                                let context_is_journal = curr_uid
                                    .as_deref()
                                    .and_then(|uid| state.store.get_task_ref(uid))
                                    .map(|t| t.is_journal)
                                    .unwrap_or(false);
                                let (final_uid, actions) = state.store.walk_or_create_wiki_path(
                                    &target_uid,
                                    curr_uid.as_deref(),
                                    context_is_journal,
                                    &state.tag_aliases,
                                    def_time,
                                    state.active_cal_href.clone(),
                                );
                                if !actions.is_empty() {
                                    state.edit_generation = state.edit_generation.wrapping_add(1);
                                    send_persist_batch(action_tx, actions);
                                }
                                final_uid
                            }
                        }
                    } else {
                        target_uid.clone()
                    };

                    // Find which calendar this task belongs to
                    if let Some(href) = state.store.index.get(&actual_target).cloned() {
                        let target_uid = actual_target;
                        // Clear filters that might hide the task
                        state.active_search_query.clear();
                        state.selected_categories.clear();
                        state.selected_locations.clear();

                        // Switch calendar if needed and unhide
                        if state.active_cal_href.as_ref() != Some(&href) {
                            state.active_cal_href = Some(href.clone());
                            state.hidden_calendars.remove(&href);
                        }

                        if let Some(task) = state.store.get_task_ref(&target_uid).cloned() {
                            if task.status.is_done() && state.hide_completed {
                                state.hide_completed = false;
                                if let Ok(mut cfg) = crate::config::Config::load(state.ctx.as_ref())
                                {
                                    cfg.hide_completed = false;
                                    let _ = cfg.save(state.ctx.as_ref());
                                }
                            }

                            if task.status.is_done() {
                                let group_key = task.parent_uid.clone().unwrap_or_default();
                                state.expanded_done_groups.insert(group_key);
                            }

                            // Uncollapse ancestors
                            let mut to_uncollapse = Vec::new();
                            for p_uid in state.store.collect_ancestor_uids(&task.uid) {
                                if let Some(p_task) = state.store.get_task_ref(&p_uid)
                                    && p_task.collapsed
                                {
                                    to_uncollapse.push(p_uid);
                                }
                            }

                            if !to_uncollapse.is_empty() {
                                let config = crate::config::Config::load(state.ctx.as_ref())
                                    .unwrap_or_default();
                                let mut actions = Vec::new();
                                for p_uid in to_uncollapse {
                                    let intent = crate::model::AppIntent::SetTreeCollapse {
                                        uid: p_uid,
                                        collapsed: false,
                                    };
                                    actions.extend(state.apply_task_intent(&intent, &config));
                                }
                                if !actions.is_empty() {
                                    send_persist_batch(action_tx, actions);
                                }
                            }
                        }

                        state.refresh_filtered_view();

                        // Find and select the target task in the list
                        if let Some(task_idx) = state.find_task_index_by_uid(&target_uid) {
                            state.list_state.select(Some(task_idx));
                        }

                        state.mode = InputMode::Normal;
                        state.message = rust_i18n::t!("jumped_to_task").to_string();
                    } else {
                        // FALLBACK: Treat degraded/unresolved references as a search query!
                        state.input_buffer = target_uid.clone();
                        state.active_search_query = target_uid.clone();
                        state.search_collapsed_tasks.clear();
                        state.selected_categories.clear();
                        state.selected_locations.clear();

                        state.refresh_filtered_view();

                        state.mode = InputMode::Normal;
                        state.message =
                            rust_i18n::t!("searching_for", term = target_uid).to_string();
                    }
                }
            }
            _ => {}
        },
    }
    // Keep suggestions in sync with any buffer/cursor/mode change made above;
    // also the single place that (re)opens the popup when entering a mode.
    state.refresh_suggestions();
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh_state_and_tx() -> (AppState, tokio::sync::mpsc::Sender<Action>) {
        let mut state = AppState::new();
        state.mode = InputMode::Editing;
        let (tx, _rx) = tokio::sync::mpsc::channel::<Action>(16);
        (state, tx)
    }

    #[test]
    fn dispatch_command_ignores_plain_text() {
        let (mut state, tx) = fresh_state_and_tx();
        assert!(!try_dispatch_command(&mut state, &tx, "water the roses"));
        assert!(matches!(state.mode, InputMode::Editing));
    }

    #[test]
    fn dispatch_command_ignores_command_with_spaces() {
        let (mut state, tx) = fresh_state_and_tx();
        assert!(!try_dispatch_command(&mut state, &tx, ":undo now"));
        assert!(matches!(state.mode, InputMode::Editing));
    }

    #[test]
    fn dispatch_command_unknown_is_consumed() {
        let (mut state, tx) = fresh_state_and_tx();
        state.input_buffer = ":mystery".to_string();
        assert!(try_dispatch_command(&mut state, &tx, ":mystery"));
        assert!(matches!(state.mode, InputMode::Normal));
        assert!(state.input_buffer.is_empty());
    }

    #[test]
    fn dispatch_command_delete_all_opens_confirm() {
        let (mut state, tx) = fresh_state_and_tx();
        assert!(try_dispatch_command(&mut state, &tx, ":delete-all"));
        assert!(matches!(state.mode, InputMode::ConfirmDeleteAll));
    }

    #[test]
    fn dispatch_command_undo_with_empty_history_is_consumed() {
        let (mut state, tx) = fresh_state_and_tx();
        assert!(try_dispatch_command(&mut state, &tx, ":undo"));
        assert!(matches!(state.mode, InputMode::Normal));
        assert!(state.input_buffer.is_empty());
    }

    /// AppState with a task whose implicit due alarm is ringing.
    fn ringing_state() -> (AppState, tokio::sync::mpsc::Sender<Action>, String) {
        let ctx = std::sync::Arc::new(crate::context::TestContext::new());
        let mut state = AppState::new_with_ctx(ctx);
        let task = Task::new("water the ferns", &HashMap::new(), None);
        let uid = task.uid.clone();
        let alarm_uid = format!("implicit_due:|2026-10-18T07:00:00+00:00|{uid}");
        state.store.add_task(task.clone());
        state.active_alarm = Some((task, alarm_uid));
        let (tx, _rx) = tokio::sync::mpsc::channel::<Action>(16);
        (state, tx, uid)
    }

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[tokio::test]
    async fn alarm_dismiss_keys_close_popup_without_touching_task() {
        for code in [
            KeyCode::Char('d'),
            KeyCode::Char('D'),
            KeyCode::Delete,
            KeyCode::Esc,
            KeyCode::Enter,
        ] {
            let (mut state, tx, uid) = ringing_state();
            let result = handle_key_event(key(code, KeyModifiers::NONE), &mut state, &tx).await;
            assert!(result.is_none(), "{code:?} should be consumed");
            assert!(
                state.active_alarm.is_none(),
                "{code:?} should close the popup"
            );
            let task = state.store.get_task_ref(&uid).unwrap();
            assert_eq!(
                task.status,
                TaskStatus::NeedsAction,
                "{code:?} must not change the task"
            );
            assert_eq!(task.alarms.len(), 1, "{code:?} records the dismissal");
            assert!(task.alarms[0].acknowledged.is_some());
        }
    }

    #[tokio::test]
    async fn alarm_ctrl_c_quits_instead_of_completing_task() {
        let (mut state, tx, uid) = ringing_state();
        let result = handle_key_event(
            key(KeyCode::Char('c'), KeyModifiers::CONTROL),
            &mut state,
            &tx,
        )
        .await;
        assert!(matches!(result, Some(Action::Quit)));
        assert!(
            state.active_alarm.is_some(),
            "quitting leaves the alarm pending"
        );
        let task = state.store.get_task_ref(&uid).unwrap();
        assert_eq!(task.status, TaskStatus::NeedsAction);
        assert!(task.alarms.is_empty());
    }

    #[tokio::test]
    async fn alarm_q_quits() {
        let (mut state, tx, _uid) = ringing_state();
        let result =
            handle_key_event(key(KeyCode::Char('q'), KeyModifiers::NONE), &mut state, &tx).await;
        assert!(matches!(result, Some(Action::Quit)));
        assert!(state.active_alarm.is_some());
    }

    #[tokio::test]
    async fn alarm_c_completes_task() {
        let (mut state, tx, uid) = ringing_state();
        let result =
            handle_key_event(key(KeyCode::Char('c'), KeyModifiers::NONE), &mut state, &tx).await;
        assert!(result.is_none());
        assert!(state.active_alarm.is_none());
        let task = state.store.get_task_ref(&uid).unwrap();
        assert_eq!(task.status, TaskStatus::Completed);
    }

    #[tokio::test]
    async fn alarm_x_cancels_task() {
        let (mut state, tx, uid) = ringing_state();
        let result =
            handle_key_event(key(KeyCode::Char('x'), KeyModifiers::NONE), &mut state, &tx).await;
        assert!(result.is_none());
        assert!(state.active_alarm.is_none());
        let task = state.store.get_task_ref(&uid).unwrap();
        assert_eq!(task.status, TaskStatus::Cancelled);
    }

    #[tokio::test]
    async fn alarm_preset_snooze_schedules_new_alarm() {
        let (mut state, tx, uid) = ringing_state();
        let result =
            handle_key_event(key(KeyCode::Char('1'), KeyModifiers::NONE), &mut state, &tx).await;
        assert!(result.is_none());
        assert!(state.active_alarm.is_none());
        let task = state.store.get_task_ref(&uid).unwrap();
        assert_eq!(task.status, TaskStatus::NeedsAction);
        assert_eq!(task.alarms.len(), 2);
        assert!(task.alarms.iter().any(|a| a.is_snooze()));
    }

    #[tokio::test]
    async fn alarm_unbound_keys_are_blocked() {
        let (mut state, tx, uid) = ringing_state();
        let result =
            handle_key_event(key(KeyCode::Char('a'), KeyModifiers::NONE), &mut state, &tx).await;
        assert!(result.is_none());
        assert!(state.active_alarm.is_some(), "popup stays up");
        let task = state.store.get_task_ref(&uid).unwrap();
        assert_eq!(task.status, TaskStatus::NeedsAction);
        assert!(task.alarms.is_empty());
    }

    /// Appends the "home" row to the cached locations list and selects it
    /// (a submit refreshes the list from the store, so tests re-add the row
    /// and re-anchor the selection as needed).
    fn push_home_location(state: &mut AppState) {
        state.cached_locations.push(crate::store::AggregateItem {
            full_key: "home".to_string(),
            display_name: "home".to_string(),
            count: 1,
            depth: 0,
            has_children: false,
            is_expanded: false,
        });
        state
            .cal_state
            .select(Some(state.cached_locations.len() - 1));
    }

    /// State with the locations tab focused on a single "home" entry.
    fn location_coords_state() -> (AppState, tokio::sync::mpsc::Sender<Action>) {
        let ctx = std::sync::Arc::new(crate::context::TestContext::new());
        let mut state = AppState::new_with_ctx(ctx);
        state.sidebar_mode = SidebarMode::Locations;
        state.active_focus = Focus::Sidebar;
        push_home_location(&mut state);
        let (tx, _rx) = tokio::sync::mpsc::channel::<Action>(16);
        (state, tx)
    }

    #[tokio::test]
    async fn location_coords_key_opens_prefilled_prompt() {
        let (mut state, tx) = location_coords_state();
        state
            .tag_aliases
            .insert("@@home".to_string(), vec!["geo:50.1953,4.5353".to_string()]);
        handle_key_event(key(KeyCode::Char('G'), KeyModifiers::NONE), &mut state, &tx).await;
        assert!(matches!(
            &state.mode,
            InputMode::EditingLocationCoords(name) if name == "home"
        ));
        // The current coordinates pre-fill the buffer for editing.
        assert_eq!(state.input_buffer, "50.1953, 4.5353");
    }

    #[tokio::test]
    async fn location_coords_submit_saves_then_clears() {
        let (mut state, tx) = location_coords_state();
        // Save the coordinates of the garden shed.
        handle_key_event(key(KeyCode::Char('G'), KeyModifiers::NONE), &mut state, &tx).await;
        state.input_buffer = "50.1953, 4.5353".to_string();
        handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE), &mut state, &tx).await;
        assert!(matches!(state.mode, InputMode::Normal));
        assert_eq!(
            state.tag_aliases.get("@@home").map(|v| v.as_slice()),
            Some(&["geo:50.1953,4.5353".to_string()][..])
        );
        assert!(state.message.contains("home"));

        // Re-open the prompt: the saved coordinates pre-fill the buffer.
        // The submit refreshed the locations list from the (empty) store,
        // so re-add the row first.
        push_home_location(&mut state);
        handle_key_event(key(KeyCode::Char('G'), KeyModifiers::NONE), &mut state, &tx).await;
        assert_eq!(state.input_buffer, "50.1953, 4.5353");
        // Submitting empty input clears them; the emptied alias is removed.
        state.input_buffer.clear();
        handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE), &mut state, &tx).await;
        assert!(matches!(state.mode, InputMode::Normal));
        assert!(!state.tag_aliases.contains_key("@@home"));
        assert!(state.message.contains("home"));
    }

    #[tokio::test]
    async fn location_coords_invalid_input_keeps_prompt_open() {
        let (mut state, tx) = location_coords_state();
        handle_key_event(key(KeyCode::Char('G'), KeyModifiers::NONE), &mut state, &tx).await;
        state.input_buffer = "north of the compost heap".to_string();
        handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE), &mut state, &tx).await;
        assert!(matches!(state.mode, InputMode::EditingLocationCoords(_)));
        assert!(!state.tag_aliases.contains_key("@@home"));
        // The error is flagged for the footer title, and typing clears it.
        assert!(state.prompt_error);
        handle_key_event(key(KeyCode::Char('5'), KeyModifiers::NONE), &mut state, &tx).await;
        assert!(!state.prompt_error);
    }

    #[tokio::test]
    async fn location_coords_here_keyword_reports_no_gps() {
        // The TUI has no GPS: the keyword is recognized but cannot be
        // resolved (Android resolves it to the current position).
        let (mut state, tx) = location_coords_state();
        handle_key_event(key(KeyCode::Char('G'), KeyModifiers::NONE), &mut state, &tx).await;
        state.input_buffer = "here".to_string();
        handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE), &mut state, &tx).await;
        assert!(matches!(state.mode, InputMode::EditingLocationCoords(_)));
        assert!(state.prompt_error);
        assert!(!state.tag_aliases.contains_key("@@home"));
        assert_eq!(
            state.message,
            rust_i18n::t!("could_not_determine_location").to_string()
        );
    }

    #[tokio::test]
    async fn current_location_key_opens_prefilled_prompt() {
        let (mut state, tx) = location_coords_state();
        handle_key_event(key(KeyCode::Char('P'), KeyModifiers::NONE), &mut state, &tx).await;
        assert!(matches!(state.mode, InputMode::EditingCurrentLocation));
        // Pre-filled with the selected place's name: Enter marks it current.
        assert_eq!(state.input_buffer, "home");
    }

    #[tokio::test]
    async fn current_location_submit_name_coords_and_clear() {
        let (mut state, tx) = location_coords_state();
        // "home" needs coordinates before it can be the current location.
        state
            .tag_aliases
            .insert("@@home".to_string(), vec!["geo:50.1953,4.5353".to_string()]);

        // Mark the garden shed as this device's current location.
        handle_key_event(key(KeyCode::Char('P'), KeyModifiers::NONE), &mut state, &tx).await;
        handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE), &mut state, &tx).await;
        assert!(matches!(state.mode, InputMode::Normal));
        assert_eq!(state.current_location.as_deref(), Some("home"));
        // Persisted to the per-device config.
        let cfg = Config::load(state.ctx.as_ref()).unwrap();
        assert_eq!(cfg.current_location.as_deref(), Some("home"));

        // Raw coordinates are stored canonically.
        handle_key_event(key(KeyCode::Char('P'), KeyModifiers::NONE), &mut state, &tx).await;
        state.input_buffer = "50.1953, 4.5353".to_string();
        handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE), &mut state, &tx).await;
        assert_eq!(
            state.current_location.as_deref(),
            Some("geo:50.1953,4.5353")
        );

        // Empty input clears the pointer.
        handle_key_event(key(KeyCode::Char('P'), KeyModifiers::NONE), &mut state, &tx).await;
        state.input_buffer.clear();
        handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE), &mut state, &tx).await;
        assert_eq!(state.current_location, None);
        let cfg = Config::load(state.ctx.as_ref()).unwrap();
        assert_eq!(cfg.current_location, None);
    }

    #[tokio::test]
    async fn current_location_rejects_unknown_names_and_here() {
        let (mut state, tx) = location_coords_state();

        // A typo'd place name must not silently leave an unresolvable pointer.
        handle_key_event(key(KeyCode::Char('P'), KeyModifiers::NONE), &mut state, &tx).await;
        state.input_buffer = "hmoe".to_string();
        handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE), &mut state, &tx).await;
        assert!(matches!(state.mode, InputMode::EditingCurrentLocation));
        assert!(state.prompt_error);
        assert_eq!(state.current_location, None);

        // The here keyword is recognized but unresolvable without GPS.
        state.input_buffer = "here".to_string();
        handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE), &mut state, &tx).await;
        assert!(state.prompt_error);
        assert_eq!(
            state.message,
            rust_i18n::t!("could_not_determine_location").to_string()
        );
        assert_eq!(state.current_location, None);

        // A known place without coordinates is rejected too: pointing at it
        // would leave the device position unknown.
        state.cached_locations.push(crate::store::AggregateItem {
            full_key: "barn".to_string(),
            display_name: "barn".to_string(),
            count: 1,
            depth: 0,
            has_children: false,
            is_expanded: false,
        });
        state.input_buffer = "barn".to_string();
        handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE), &mut state, &tx).await;
        assert!(state.prompt_error);
        assert_eq!(
            state.message,
            rust_i18n::t!("current_location_no_coords").to_string()
        );
        assert_eq!(state.current_location, None);
    }

    /// State with a calendar ready for task creation.
    fn creating_state() -> (AppState, tokio::sync::mpsc::Sender<Action>) {
        let ctx = std::sync::Arc::new(crate::context::TestContext::new());
        let mut state = AppState::new_with_ctx(ctx);
        let href = "https://example.test/cal/".to_string();
        state.calendars.push(crate::model::CalendarListEntry {
            name: "Remote".to_string(),
            href: href.clone(),
            color: None,
            supports_vjournal: Some(true),
            supports_vevent: Some(true),
        });
        state.active_cal_href = Some(href);
        state.mode = InputMode::Creating;
        let (tx, _rx) = tokio::sync::mpsc::channel::<Action>(16);
        (state, tx)
    }

    #[tokio::test]
    async fn geo_here_resolves_via_named_current_location() {
        let (mut state, tx) = creating_state();
        state
            .tag_aliases
            .insert("@@home".to_string(), vec!["geo:50.1953,4.5353".to_string()]);
        state.current_location = Some("home".to_string());
        state.input_buffer = "Water the tomatoes geo:here".to_string();
        state.cursor_position = state.input_buffer.chars().count();

        let action =
            handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE), &mut state, &tx).await;
        let Some(Action::PersistBatch(actions)) = action else {
            panic!("expected PersistBatch, got {action:?}");
        };
        let crate::journal::Action::Create(task) = &actions[0] else {
            panic!("expected Create action");
        };
        let geo = task.geo.as_deref().expect("task should carry geo");
        assert_eq!(
            crate::model::parser::parse_geo_coords(geo),
            Some((50.1953, 4.5353))
        );
        assert!(!task.summary.contains("geo:here"));
    }

    #[tokio::test]
    async fn geo_here_resolves_via_raw_coordinate_pointer() {
        let (mut state, tx) = creating_state();
        state.current_location = Some("geo:51.5,5.25".to_string());
        state.input_buffer = "Buy milk geo:here".to_string();
        state.cursor_position = state.input_buffer.chars().count();

        let action =
            handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE), &mut state, &tx).await;
        let Some(Action::PersistBatch(actions)) = action else {
            panic!("expected PersistBatch, got {action:?}");
        };
        let crate::journal::Action::Create(task) = &actions[0] else {
            panic!("expected Create action");
        };
        let geo = task.geo.as_deref().expect("task should carry geo");
        assert_eq!(
            crate::model::parser::parse_geo_coords(geo),
            Some((51.5, 5.25))
        );
    }

    #[tokio::test]
    async fn geo_here_without_position_warns_and_keeps_literal() {
        let (mut state, tx) = creating_state();
        // No current location set: the keyword cannot be resolved.
        state.input_buffer = "Buy milk geo:here".to_string();
        state.cursor_position = state.input_buffer.chars().count();

        let action =
            handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE), &mut state, &tx).await;
        assert!(action.is_some(), "task creation should still proceed");
        assert_eq!(
            state.message,
            rust_i18n::t!("could_not_determine_location").to_string()
        );
    }
}
