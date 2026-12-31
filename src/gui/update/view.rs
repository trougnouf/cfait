// SPDX-License-Identifier: GPL-3.0-or-later
// Handles view/navigation-related messages in the GUI.
use crate::gui::async_ops::*;
use crate::gui::message::Message;
use crate::gui::state::{AppState, Focus, GuiApp, ResizeDirection, SidebarMode};
use crate::gui::update::common::{
    active_suggestion_editor, cancel_edit_sessions_for_calendar_change,
    ensure_journal_editor_caret_visible, flash_info_message, indent_line, outdent_line,
    refresh_filtered_tasks, save_config, scroll_to_selected, scroll_to_selected_delayed,
    set_active_focus, track_journal_editor_scroll,
};
use crate::gui::update::tasks;
use crate::store::select_weighted_random_index;
use fastrand;
use iced::widget::operation;
use iced::{Task, window};

/// Push the pending page title into the store and journal queue. No-op when
/// the bound entry is a dated daily note (its summary is the date and the
/// title input is hidden) or when the title is unchanged, so idle keystrokes
/// never produce an update.
fn flush_journal_title_save(app: &mut GuiApp) {
    let Some(uid) = app.journal_editing_uid.clone() else {
        return;
    };
    let Some((t, _)) = app.store.get_task_mut(&uid) else {
        return;
    };
    if t.dtstart.is_some() || t.summary == app.journal_title_input {
        return;
    }
    app.edit_generation = app.edit_generation.wrapping_add(1);
    t.summary = app.journal_title_input.clone();
    t.sequence += 1;
    let clone = t.clone();
    if let Some(tx) = &app.bg_tx {
        let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::Batch(vec![
            crate::journal::Action::Update(clone),
        ]));
    }
}

pub(crate) fn flush_journal_save(app: &mut GuiApp) {
    app.journal_debounce_version = app.journal_debounce_version.wrapping_add(1);
    // Cancel a pending debounced title save and flush it now, so leaving the
    // tab (or switching date/page/collection) never loses a typed title.
    app.journal_title_debounce_version = app.journal_title_debounce_version.wrapping_add(1);
    flush_journal_title_save(app);

    let new_text = app.journal_editor_content.text();

    let uid_to_sync = if let Some(uid) = &app.journal_editing_uid {
        Some(uid.clone())
    } else {
        let date = app.journal_date;
        let href = app.resolve_journal_href(date);

        let existing_opt = app
            .store
            .get_journal_entry(&href, date)
            .map(|t| t.uid.clone());

        if let Some(uid) = existing_opt {
            Some(uid)
        } else if !new_text.trim().is_empty() {
            let mut new_journal = crate::model::Task::new("", &app.tag_aliases, None);
            new_journal.is_journal = true;
            new_journal.calendar_href = href.clone();
            new_journal.dtstart = Some(crate::model::DateType::AllDay(date));
            // Storage stays Gregorian: the summary is the daily note's synced
            // identity; the displayed title is derived from the date at render
            // time, so it follows the active system on every device.
            new_journal.summary =
                crate::model::calendar::format_ymd(date, crate::config::CalendarSystem::Gregorian);
            app.edit_generation = app.edit_generation.wrapping_add(1);
            app.store.add_task(new_journal.clone());
            if let Some(tx) = &app.bg_tx {
                let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::Batch(vec![
                    crate::journal::Action::Create(new_journal.clone()),
                ]));
            }
            Some(new_journal.uid)
        } else {
            None
        }
    };

    if let Some(uid) = uid_to_sync {
        let config = crate::config::Config::load(app.ctx.as_ref()).unwrap_or_default();
        let def_time =
            chrono::NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M").ok();
        let sync_options = crate::store::SyncTreeOptions {
            aliases: &app.tag_aliases,
            default_reminder_time: def_time,
            trash_retention_days: config.trash_retention_days,
            calendars: &app.calendars,
        };

        app.edit_generation = app.edit_generation.wrapping_add(1);
        if let Ok((actions, _warnings, mints)) = app.store.sync_tree_from_markdown(
            &uid,
            &new_text,
            &sync_options,
            true,  // is_journal is always true here
            false, // tree_view: the journal editor is a document view
        ) {
            // Re-tag the lines this sync just minted so the next debounced
            // save matches them by uid instead of minting a fresh component
            // for every intermediate version. The cursor keeps its (line,
            // column): tags are appended at line ends and shift neither.
            if !mints.is_empty() {
                let cursor_pos = app.journal_editor_content.cursor().position;
                let retagged = crate::model::extractor::inject_uid_tags(&new_text, &mints);
                app.set_journal_editor_content(iced::widget::text_editor::Content::with_text(
                    &retagged,
                ));
                app.journal_editor_content
                    .move_to(iced::widget::text_editor::Cursor {
                        position: cursor_pos,
                        selection: None,
                    });
            }
            if !actions.is_empty()
                && let Some(tx) = &app.bg_tx
            {
                let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::Batch(actions));
            }
        }
    }
}

/// Load the daily-note content for `date` from `href` into the journal editor,
/// tracking the existing entry in `journal_editing_uid` (or clearing it when
/// no entry exists yet).
pub(crate) fn load_daily_note_into(app: &mut GuiApp, href: &str, date: chrono::NaiveDate) {
    app.journal_history.clear();
    if let Some(entry) = app.store.get_journal_entry(href, date) {
        let md = crate::model::extractor::serialize_journal_document(
            &app.store,
            &entry.uid,
            &app.calendars,
        );
        let uid = entry.uid.clone();
        app.set_journal_editor_content(iced::widget::text_editor::Content::with_text(
            &crate::model::calendar::tag_edit_buffer(md),
        ));
        app.journal_editing_uid = Some(uid);
    } else {
        app.set_journal_editor_content(iced::widget::text_editor::Content::new());
        app.journal_editing_uid = None;
    }
}

/// Re-render the open journal editor under the current calendar system.
/// Called after a calendar change flushed the editor under the old system:
/// the store then holds everything, so re-serializing loses nothing and the
/// buffer (and its marker, when non-Gregorian) matches the new system.
/// Works for both daily notes and wiki pages, which share the same
/// serialization.
pub(crate) fn reload_journal_editor(app: &mut GuiApp) {
    let Some(uid) = app.journal_editing_uid.clone() else {
        return;
    };
    let Some(task) = app.store.get_task_ref(&uid).cloned() else {
        app.journal_editing_uid = None;
        app.set_journal_editor_content(iced::widget::text_editor::Content::new());
        return;
    };
    app.journal_history.clear();
    let md = crate::model::extractor::serialize_journal_document(&app.store, &uid, &app.calendars);
    if task.dtstart.is_none() {
        // Wiki page: the title input is visible and bound to the summary.
        app.journal_title_input = task.summary.clone();
    }
    app.set_journal_editor_content(iced::widget::text_editor::Content::with_text(
        &crate::model::calendar::tag_edit_buffer(md),
    ));
}

/// Returns the full text of a text-editor `Content` and the byte offset of
/// its cursor position within that text.
fn content_text_and_offset(content: &iced::widget::text_editor::Content) -> (String, usize) {
    let text = content.text();
    let line_idx = content.cursor().position.line;
    let col_idx = content.cursor().position.column;
    let mut byte_offset = 0;
    for (current_line, line_str) in text.split('\n').enumerate() {
        if current_line == line_idx {
            let col_bytes: usize = line_str.chars().take(col_idx).map(|c| c.len_utf8()).sum();
            byte_offset += col_bytes;
            break;
        }
        byte_offset += line_str.len() + 1;
    }
    (text, byte_offset)
}

/// Index of the currently selected task in the filtered list (0 if none).
fn selected_task_idx(app: &GuiApp) -> usize {
    app.selected_uid
        .as_ref()
        .and_then(|uid| app.find_task_index_by_uid(uid))
        .unwrap_or(0)
}

/// Snaps the sidebar scrollable so that item `idx` out of `count` is visible.
fn snap_sidebar_item(app: &GuiApp, idx: usize, count: usize) -> Task<Message> {
    if count > 1 {
        let y = idx as f32 / (count - 1) as f32;
        operation::snap_to(
            app.sidebar_scrollable_id.clone(),
            iced::widget::scrollable::RelativeOffset { x: 0.0, y },
        )
    } else {
        Task::none()
    }
}

/// Snaps a modal's scrollable (250px viewport, 39px items) so that item `idx`
/// out of `count` is centered in view.
fn snap_modal_item(scrollable_id: iced::widget::Id, idx: usize, count: usize) -> Task<Message> {
    const VIEWPORT_H: f32 = 250.0;
    const ITEM_H: f32 = 39.0;
    let content_h = count as f32 * ITEM_H;
    let item_center = (idx as f32 + 0.5) * ITEM_H;
    let max_scroll_px = (content_h - VIEWPORT_H).max(0.0);
    let desired_offset_px = (item_center - VIEWPORT_H / 2.0).clamp(0.0, max_scroll_px);
    let y = if max_scroll_px > 0.0 {
        (desired_offset_px / max_scroll_px).clamp(0.0, 1.0)
    } else {
        0.0
    };
    operation::snap_to(
        scrollable_id,
        iced::widget::scrollable::RelativeOffset { x: 0.0, y },
    )
}

/// Clear the search box, the session search term, and collapsed search tasks.
fn clear_search(app: &mut GuiApp) {
    app.search_value = iced::widget::text_editor::Content::new();
    app.session.search_term.clear();
    app.session.search_collapsed_tasks.clear();
}

/// Create a new journal page in the active collection (optionally under
/// `parent_uid`), send it to the background worker, and open it in the editor.
fn create_journal_page(app: &mut GuiApp, parent_uid: Option<String>) -> Task<Message> {
    flush_journal_save(app);
    let target_href = app
        .journal_editing_href
        .clone()
        .or(app.active_cal_href.clone())
        .unwrap_or_else(|| crate::storage::LOCAL_CALENDAR_HREF.to_string());

    let mut new_page = crate::model::Task::new("", &app.tag_aliases, None);
    new_page.summary = rust_i18n::t!("untitled_page", default = "Untitled page").to_string();
    app.journal_title_input = new_page.summary.clone();
    new_page.is_journal = true;
    new_page.calendar_href = target_href.clone();
    new_page.parent_uid = parent_uid;
    let uid = new_page.uid.clone();

    app.edit_generation = app.edit_generation.wrapping_add(1);
    app.store.add_task(new_page.clone());
    if let Some(tx) = &app.bg_tx {
        let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::Batch(vec![
            crate::journal::Action::Create(new_page),
        ]));
    }

    app.active_cal_href = Some(target_href);
    app.journal_editing_uid = Some(uid);
    app.set_journal_editor_content(iced::widget::text_editor::Content::with_text(""));
    app.journal_history.clear();
    app.editor_maximized = true;
    set_active_focus(app, Focus::JournalTitle);

    refresh_filtered_tasks(app);
    operation::focus(iced::widget::Id::new("journal_title"))
}

/// Run `f` on the latest window handle, or do nothing if there is none.
fn on_latest_window(f: impl Fn(window::Id) -> Task<Message> + Send + 'static) -> Task<Message> {
    window::latest().then(move |id| {
        if let Some(id) = id {
            f(id)
        } else {
            Task::none()
        }
    })
}

/// Step the sidebar selection forward or back (wrapping), snapping the list.
fn step_sidebar(app: &mut GuiApp, forward: bool) -> Task<Message> {
    let max = app.get_sidebar_len();
    if max == 0 {
        return Task::none();
    }
    app.sidebar_selection_idx = if forward {
        (app.sidebar_selection_idx + 1) % max
    } else {
        (app.sidebar_selection_idx + max - 1) % max
    };
    snap_sidebar_item(app, app.sidebar_selection_idx, max)
}

/// Step the move-target modal selection forward or back, snapping the list.
fn step_move_target(app: &mut GuiApp, forward: bool) -> Task<Message> {
    let Some(task) = app
        .moving_task_uid
        .as_ref()
        .and_then(|uid| app.store.get_task_ref(uid))
    else {
        return Task::none();
    };
    let targets_len = app
        .get_move_targets(&task.calendar_href, app.moving_task_is_tree)
        .len();
    if forward {
        if targets_len == 0 {
            return Task::none();
        }
        app.move_target_idx = (app.move_target_idx + 1).min(targets_len - 1);
    } else {
        app.move_target_idx = app.move_target_idx.saturating_sub(1);
    }
    snap_modal_item(
        iced::widget::Id::new("move_modal_scrollable"),
        app.move_target_idx,
        targets_len,
    )
}

/// Step the ICS import calendar selection forward or back, snapping the list.
fn step_ics_import_calendar(app: &mut GuiApp, forward: bool) -> Task<Message> {
    let targets: Vec<_> = app
        .calendars
        .iter()
        .filter(|c| !app.disabled_calendars.contains(&c.href))
        .collect();
    if targets.is_empty() {
        return Task::none();
    }
    let current_idx = targets
        .iter()
        .position(|c| Some(&c.href) == app.ics_import_selected_calendar.as_ref())
        .unwrap_or(0);
    let next_idx = if forward {
        (current_idx + 1).min(targets.len() - 1)
    } else {
        current_idx.saturating_sub(1)
    };
    app.ics_import_selected_calendar = Some(targets[next_idx].href.clone());
    snap_modal_item(
        iced::widget::Id::new("ics_import_scrollable"),
        next_idx,
        targets.len(),
    )
}

/// Step the main-list selection by one row (wrapping), scrolling to it.
/// Inactive in journal mode, where the task list is not shown.
fn step_task_list(app: &mut GuiApp, forward: bool) -> Task<Message> {
    if app.sidebar_mode == SidebarMode::Journal || app.tasks.is_empty() {
        return Task::none();
    }
    let len = app.tasks.len();
    let current_idx = selected_task_idx(app);
    let next_idx = if forward {
        (current_idx + 1) % len
    } else {
        (current_idx + len - 1) % len
    };
    if let Some(task) = app.get_task_at_index(next_idx) {
        app.selected_uid = Some(task.uid.clone());
        return scroll_to_selected(app, true);
    }
    Task::none()
}

/// Home/End: jumps the selection of whichever list currently owns the
/// keyboard to its first/last row, mirroring the SelectNext/SelectPrev
/// dispatch chain.
fn jump_to_list_edge(app: &mut GuiApp, to_end: bool) -> Task<Message> {
    if app.active_context_menu.is_some() {
        return jump_context_menu(app, to_end);
    }
    if app.active_focus == crate::gui::state::Focus::Sidebar {
        return jump_sidebar(app, to_end);
    }
    if app.moving_task_uid.is_some() {
        return jump_move_target(app, to_end);
    }
    if app.ics_import_dialog_open {
        return jump_ics_import_calendar(app, to_end);
    }
    jump_task_list(app, to_end)
}

/// Jumps the sidebar selection to the first/last row, snapping the list.
fn jump_sidebar(app: &mut GuiApp, to_end: bool) -> Task<Message> {
    let max = app.get_sidebar_len();
    if max == 0 {
        return Task::none();
    }
    app.sidebar_selection_idx = if to_end { max - 1 } else { 0 };
    snap_sidebar_item(app, app.sidebar_selection_idx, max)
}

/// Jumps the move-target modal selection to the first/last target.
fn jump_move_target(app: &mut GuiApp, to_end: bool) -> Task<Message> {
    let Some(task) = app
        .moving_task_uid
        .as_ref()
        .and_then(|uid| app.store.get_task_ref(uid))
    else {
        return Task::none();
    };
    let targets_len = app
        .get_move_targets(&task.calendar_href, app.moving_task_is_tree)
        .len();
    if targets_len == 0 {
        return Task::none();
    }
    app.move_target_idx = if to_end { targets_len - 1 } else { 0 };
    snap_modal_item(
        iced::widget::Id::new("move_modal_scrollable"),
        app.move_target_idx,
        targets_len,
    )
}

/// Jumps the ICS import calendar selection to the first/last calendar.
fn jump_ics_import_calendar(app: &mut GuiApp, to_end: bool) -> Task<Message> {
    let targets: Vec<_> = app
        .calendars
        .iter()
        .filter(|c| !app.disabled_calendars.contains(&c.href))
        .collect();
    if targets.is_empty() {
        return Task::none();
    }
    let next_idx = if to_end { targets.len() - 1 } else { 0 };
    app.ics_import_selected_calendar = Some(targets[next_idx].href.clone());
    snap_modal_item(
        iced::widget::Id::new("ics_import_scrollable"),
        next_idx,
        targets.len(),
    )
}

/// Jumps the main-list selection to the first/last row, scrolling to it.
/// Inactive in journal mode, where the task list is not shown.
fn jump_task_list(app: &mut GuiApp, to_end: bool) -> Task<Message> {
    if app.sidebar_mode == SidebarMode::Journal || app.tasks.is_empty() {
        return Task::none();
    }
    let idx = if to_end { app.tasks.len() - 1 } else { 0 };
    if let Some(task) = app.get_task_at_index(idx) {
        app.selected_uid = Some(task.uid.clone());
        return scroll_to_selected(app, true);
    }
    Task::none()
}

/// Available actions of the currently open context menu, in display order.
fn open_context_menu_actions(app: &GuiApp) -> Option<Vec<crate::config::TaskAction>> {
    let (uid, is_full, _) = app.active_context_menu.as_ref()?;
    let idx = app.find_task_index_by_uid(uid)?;
    let task = app.get_task_at_index(idx)?;
    Some(crate::gui::view::context_menu_actions(app, task, *is_full))
}

/// Steps the keyboard cursor inside the open context menu.
fn step_context_menu(app: &mut GuiApp, forward: bool) -> Task<Message> {
    let count = open_context_menu_actions(app).map(|a| a.len()).unwrap_or(0);
    if count == 0 {
        return Task::none();
    }
    let next = match app.context_menu_cursor {
        Some(c) => {
            if forward {
                (c + 1) % count
            } else {
                (c + count - 1) % count
            }
        }
        None => 0,
    };
    app.context_menu_cursor = Some(next);
    snap_context_menu(app, next, count)
}

/// Snaps the context menu's scrollable (34px items) so that entry `next` out
/// of `count` stays visible.
fn snap_context_menu(app: &GuiApp, next: usize, count: usize) -> Task<Message> {
    const ITEM_H: f32 = 34.0;
    let content_h = count as f32 * ITEM_H;
    let viewport_h = (app.current_window_size.height - 20.0)
        .max(100.0)
        .min(content_h);
    let max_scroll_px = (content_h - viewport_h).max(0.0);
    let item_center = (next as f32 + 0.5) * ITEM_H;
    let desired_offset_px = (item_center - viewport_h / 2.0).clamp(0.0, max_scroll_px);
    let y = if max_scroll_px > 0.0 {
        (desired_offset_px / max_scroll_px).clamp(0.0, 1.0)
    } else {
        0.0
    };
    operation::snap_to(
        iced::widget::Id::new("context_menu_scrollable"),
        iced::widget::scrollable::RelativeOffset { x: 0.0, y },
    )
}

/// Jumps the keyboard cursor inside the open context menu to its first or
/// last entry (Home/End).
fn jump_context_menu(app: &mut GuiApp, to_end: bool) -> Task<Message> {
    let count = open_context_menu_actions(app).map(|a| a.len()).unwrap_or(0);
    if count == 0 {
        return Task::none();
    }
    let next = if to_end { count - 1 } else { 0 };
    app.context_menu_cursor = Some(next);
    snap_context_menu(app, next, count)
}

/// Activates the keyboard-selected (or first) entry of the open context menu.
fn activate_context_menu(app: &mut GuiApp) -> Task<Message> {
    let Some((uid, _, _)) = app.active_context_menu.clone() else {
        return Task::none();
    };
    let msg = {
        let Some(actions) = open_context_menu_actions(app) else {
            return Task::none();
        };
        let cursor = app
            .context_menu_cursor
            .unwrap_or(0)
            .min(actions.len().saturating_sub(1));
        let Some(action) = actions.get(cursor) else {
            return Task::none();
        };
        let Some(idx) = app.find_task_index_by_uid(&uid) else {
            return Task::none();
        };
        let Some(task) = app.get_task_at_index(idx) else {
            return Task::none();
        };
        let Some(msg) = crate::gui::view::context_menu_action_message(action, task, idx) else {
            return Task::none();
        };
        msg
    };
    app.active_context_menu = None;
    app.context_menu_cursor = None;
    crate::gui::update::update(app, msg)
}

pub fn handle(app: &mut GuiApp, message: Message) -> Task<Message> {
    match message {
        Message::TaskClick(index, uid) => {
            set_active_focus(app, Focus::MainList);
            let now = std::time::Instant::now();
            let mut is_double = false;

            if let Some((last_time, last_uid)) = &app.last_click
                && last_uid == &uid
                && now.duration_since(*last_time).as_millis() < 400
            {
                is_double = true;
            }

            app.last_click = Some((now, uid.clone()));

            if is_double {
                app.last_click = None;
                tasks::handle(app, Message::EditTaskStart(index))
            } else {
                handle(app, Message::ToggleDetails(uid))
            }
        }
        // --- UI Zoom (global scale factor) ---
        Message::ZoomIn => {
            // Increase scale by 10%, clamp at 300%
            app.ui_scale = (app.ui_scale + 0.1).min(3.0);
            save_config(app);
            Task::none()
        }
        Message::ZoomOut => {
            // Decrease scale by 10%, clamp at 50%
            app.ui_scale = (app.ui_scale - 0.1).max(0.5);
            save_config(app);
            Task::none()
        }
        Message::ZoomReset => {
            app.ui_scale = 1.0;
            save_config(app);
            Task::none()
        }

        Message::SelectNextPage => {
            if app.sidebar_mode == SidebarMode::Journal || app.tasks.is_empty() {
                return Task::none();
            }
            let current_idx = selected_task_idx(app);

            let next_idx = (current_idx + 10).min(app.tasks.len() - 1);

            if let Some(task) = app.get_task_at_index(next_idx) {
                app.selected_uid = Some(task.uid.clone());
                return scroll_to_selected(app, true);
            }
            Task::none()
        }
        Message::FocusSelected => {
            if let Some(uid) = app.selected_uid.clone() {
                crate::gui::update::common::dispatch_intent(
                    app,
                    crate::model::AppIntent::FocusTaskTree { uid: Some(uid) },
                );
            }
            Task::none()
        }
        Message::ClearFocus => {
            crate::gui::update::common::dispatch_intent(
                app,
                crate::model::AppIntent::FocusTaskTree { uid: None },
            );
            Task::none()
        }
        Message::ArrowRight => {
            if app.active_focus == crate::gui::state::Focus::Sidebar {
                match app.sidebar_mode {
                    SidebarMode::Calendars => {
                        let cals = app.get_filtered_calendars();
                        if let Some(cal) = cals.get(app.sidebar_selection_idx) {
                            return handle(app, Message::IsolateCalendar(cal.href.clone()));
                        }
                    }
                    SidebarMode::Categories => {
                        let cats = &app.cached_categories;
                        if let Some(cat) = cats.get(app.sidebar_selection_idx) {
                            return handle(app, Message::FocusTag(cat.full_key.clone()));
                        }
                    }
                    SidebarMode::Locations => {
                        let locs = &app.cached_locations;
                        if let Some(loc) = locs.get(app.sidebar_selection_idx) {
                            return handle(app, Message::FocusLocation(loc.full_key.clone()));
                        }
                    }
                    SidebarMode::Journal => {}
                    SidebarMode::Goals => {
                        let mut keys: Vec<_> = app.core_config.goals.keys().cloned().collect();
                        keys.sort();
                        if let Some(key) = keys.get(app.sidebar_selection_idx) {
                            if key.starts_with('#') {
                                return handle(
                                    app,
                                    Message::FocusTag(key.trim_start_matches('#').to_string()),
                                );
                            } else if key.starts_with("@@") {
                                return handle(
                                    app,
                                    Message::FocusLocation(
                                        key.trim_start_matches("@@").to_string(),
                                    ),
                                );
                            }
                        }
                    }
                }
            }
            Task::none()
        }
        Message::ArrowLeft => {
            if app.active_focus == crate::gui::state::Focus::Sidebar {
                return handle(app, Message::CycleFocus(true));
            }
            Task::none()
        }
        Message::OpenWikiLink(title, context_uid) => {
            let clean_title = title.trim_start_matches("[[").trim_end_matches("]]").trim();
            // A bare "+" has no path segments to resolve or create.
            let bare_plus = clean_title
                .strip_prefix('+')
                .is_some_and(|rest| rest.trim().is_empty());
            if clean_title.is_empty() || bare_plus {
                app.error_msg = Some(rust_i18n::t!("error_empty_wiki_link").to_string());
                return Task::none();
            }

            match app
                .store
                .resolve_dependency_ref(clean_title, context_uid.as_deref())
            {
                Ok(uid) => handle(app, Message::JumpToTask(uid)),
                Err(ref e) if matches!(e, crate::store::DependencyRefError::Ambiguous { .. }) => {
                    app.error_msg = Some(e.to_string());
                    Task::none()
                }
                Err(_) => {
                    // Not found. Proceed with standard wiki behavior: create it.
                    if app.sidebar_mode == SidebarMode::Journal {
                        flush_journal_save(app);
                    }

                    let config = crate::config::Config::load(app.ctx.as_ref()).unwrap_or_default();
                    let def_time =
                        chrono::NaiveTime::parse_from_str(&config.default_reminder_time, "%H:%M")
                            .ok();

                    let context_is_journal = if let Some(uid) = &context_uid {
                        app.store
                            .get_task_ref(uid)
                            .map(|t| t.is_journal)
                            .unwrap_or(false)
                    } else {
                        app.sidebar_mode == SidebarMode::Journal
                    };

                    let (final_uid, actions) = {
                        app.edit_generation = app.edit_generation.wrapping_add(1);
                        app.store.walk_or_create_wiki_path(
                            clean_title,
                            context_uid.as_deref(),
                            context_is_journal,
                            &app.tag_aliases,
                            def_time,
                            app.active_cal_href.clone(),
                        )
                    };

                    if let Some(tx) = &app.bg_tx {
                        let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::Batch(actions));
                    }

                    if app.sidebar_mode == SidebarMode::Journal {
                        let path_str = clean_title
                            .strip_prefix('+')
                            .map(|s| s.trim())
                            .unwrap_or(clean_title);
                        let path_segs =
                            crate::model::parser::split_path_respecting_quotes(path_str);
                        app.journal_editing_uid = Some(final_uid);
                        app.journal_title_input =
                            crate::model::parser::strip_quotes(path_segs.last().unwrap());
                        app.set_journal_editor_content(
                            iced::widget::text_editor::Content::with_text(""),
                        );
                        app.journal_history.clear();
                        app.editor_maximized = true;

                        refresh_filtered_tasks(app);
                        Task::none()
                    } else {
                        refresh_filtered_tasks(app);
                        handle(app, Message::JumpToTask(final_uid))
                    }
                }
            }
        }
        Message::SidebarInteractSpace => {
            if let Some(msg) = app.get_sidebar_action(false) {
                return handle(app, msg);
            }
            Task::none()
        }
        Message::SidebarInteractEnter => {
            if let Some(msg) = app.get_sidebar_action(true) {
                return handle(app, msg);
            }
            Task::none()
        }
        Message::SelectPrevPage => {
            if app.sidebar_mode == SidebarMode::Journal || app.tasks.is_empty() {
                return Task::none();
            }
            let current_idx = selected_task_idx(app);

            let prev_idx = current_idx.saturating_sub(10);

            if let Some(task) = app.get_task_at_index(prev_idx) {
                app.selected_uid = Some(task.uid.clone());
                return scroll_to_selected(app, true);
            }
            Task::none()
        }

        // Stateless toggles: read current state, flip it, call existing logic
        Message::ToggleChildLock => {
            app.child_lock_active = !app.child_lock_active;
            Task::none()
        }
        Message::ToggleYankLock => {
            app.yank_lock_active = !app.yank_lock_active;
            Task::none()
        }
        Message::ToggleHideCompletedToggle => {
            let new_val = !app.hide_completed;
            super::update(
                app,
                Message::ToggleField(crate::gui::message::BoolField::HideCompleted, new_val),
            )
        }
        Message::OpenContextMenu(uid, is_full) => {
            let mut pt = iced::Point::new(
                app.current_window_size.width / 2.0,
                app.current_window_size.height / 2.0,
            ); // Fallback

            if let Some(id) = app.task_ids.get(&uid)
                && let Some(bounds) = crate::gui::view::focusable::get_focus_bounds(id)
            {
                if let Ok(pos) = crate::gui::subscription::LAST_MOUSE_POS.read()
                    && bounds.contains(*pos)
                {
                    // If the mouse is directly over the task, open exactly at the cursor
                    pt = *pos;
                } else if !is_full {
                    // Ellipsis button clicked via keyboard navigation
                    pt = iced::Point::new(
                        bounds.x + bounds.width - 20.0,
                        bounds.y + (bounds.height / 2.0),
                    );
                } else {
                    // Right-click triggered via keyboard navigation
                    pt = iced::Point::new(
                        bounds.x + (bounds.width / 2.0),
                        bounds.y + (bounds.height / 2.0),
                    );
                }
            } else if let Ok(pos) = crate::gui::subscription::LAST_MOUSE_POS.read()
                && (pos.x > 0.0 || pos.y > 0.0)
            {
                pt = *pos;
            }

            // The highlight must always reflect the task the menu acts on,
            // otherwise right-clicking a different task than the selected one
            // invites acting on the wrong row.
            app.selected_uid = Some(uid.clone());
            app.active_context_menu = Some((uid, is_full, pt));
            app.context_menu_cursor = None;
            Task::none()
        }
        Message::CloseContextMenu => {
            app.active_context_menu = None;
            app.context_menu_cursor = None;
            Task::none()
        }
        Message::CategoryMatchModeToggle => {
            app.session.match_all_categories = !app.session.match_all_categories;
            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::MoveSelected => {
            if let Some(uid) = &app.selected_uid {
                return crate::gui::update::tasks::handle(app, Message::StartMoveTask(uid.clone()));
            }
            Task::none()
        }

        Message::TabPressed(forward) => {
            let editor = active_suggestion_editor(app);
            let (target_text, cursor_pos) = match editor {
                crate::gui::state::SuggestionEditor::Journal => {
                    content_text_and_offset(&app.journal_editor_content)
                }
                crate::gui::state::SuggestionEditor::TaskDescription => {
                    content_text_and_offset(&app.description_value)
                }
                crate::gui::state::SuggestionEditor::TaskInput => {
                    content_text_and_offset(&app.input_value)
                }
                crate::gui::state::SuggestionEditor::Search => {
                    content_text_and_offset(&app.search_value)
                }
            };

            // Repeated Tab presses cycle through the suggestions produced for
            // the same word: the stored range covers the completed word, so if
            // the text is still intact there and the caret is still on it,
            // the next match replaces it. Once the user moves on (e.g. pressed
            // space to start a new word), the cycle is over.
            if let Some(cycle) = app.suggestion_cycle.take()
                && cycle.editor == editor
                && cycle.is_live_at(&target_text, cursor_pos)
            {
                let len = cycle.suggestions.len();
                let step = if forward { 1 } else { len - 1 };
                let next = (cycle.index + step) % len;
                let replacement = cycle.suggestions[next].replacement.clone();
                app.suggestion_cycle = Some(crate::gui::state::SuggestionCycle {
                    range: cycle.range.start..cycle.range.start + replacement.len(),
                    caret_end: crate::gui::state::SuggestionCycle::caret_after_apply(
                        &cycle.range,
                        &replacement,
                        target_text.len(),
                    ),
                    index: next,
                    suggestions: cycle.suggestions,
                    editor: cycle.editor,
                });
                return tasks::handle(app, Message::ApplySuggestion(cycle.range, replacement));
            }

            let fresh = if editor == crate::gui::state::SuggestionEditor::Search {
                crate::model::autocomplete::suggest_search(
                    &target_text,
                    cursor_pos,
                    &app.store,
                    &app.tag_aliases,
                    &app.calendars,
                    &app.visible_calendar_hrefs(),
                )
            } else {
                crate::model::autocomplete::suggest(
                    &target_text,
                    cursor_pos,
                    &app.store,
                    &app.tag_aliases,
                    &app.calendars,
                    &app.visible_calendar_hrefs(),
                )
            };
            if let Some((range, suggs)) = fresh
                && let Some(s) = suggs.first().cloned()
            {
                app.suggestion_cycle = Some(crate::gui::state::SuggestionCycle {
                    range: range.start..range.start + s.replacement.len(),
                    caret_end: crate::gui::state::SuggestionCycle::caret_after_apply(
                        &range,
                        &s.replacement,
                        target_text.len(),
                    ),
                    index: 0,
                    suggestions: suggs,
                    editor,
                });
                return tasks::handle(app, Message::ApplySuggestion(range, s.replacement));
            }

            // No suggestion to apply: fall back to the editor's normal Tab
            // behavior (line indent in list editors, focus cycling elsewhere).
            match editor {
                crate::gui::state::SuggestionEditor::Journal => {
                    handle(app, Message::JournalIndent(forward))
                }
                crate::gui::state::SuggestionEditor::TaskDescription => {
                    tasks::handle(app, Message::DescriptionIndent(forward))
                }
                crate::gui::state::SuggestionEditor::TaskInput
                | crate::gui::state::SuggestionEditor::Search => {
                    handle(app, Message::CycleFocus(forward))
                }
            }
        }
        Message::CycleFocus(forward) => {
            if app.editing_uid.is_some() || app.creating_with_desc || app.editing_tree_uid.is_some()
            {
                return Task::none();
            }

            let order = [
                crate::gui::state::Focus::MainList,
                crate::gui::state::Focus::Sidebar,
                crate::gui::state::Focus::SearchInput,
                crate::gui::state::Focus::AddTaskInput,
            ];
            let current_idx = order
                .iter()
                .position(|&f| f == app.active_focus)
                .unwrap_or(0);
            let next_idx = if forward {
                (current_idx + 1) % order.len()
            } else {
                (current_idx + order.len() - 1) % order.len()
            };
            set_active_focus(app, order[next_idx]);

            match app.active_focus {
                crate::gui::state::Focus::MainList => {
                    let unfocus =
                        iced::widget::operation::focus(iced::widget::Id::new("dummy_unfocus"));
                    let scroll = crate::gui::update::common::scroll_to_selected(app, true);
                    Task::batch(vec![unfocus, scroll])
                }
                crate::gui::state::Focus::Sidebar => {
                    let unfocus =
                        iced::widget::operation::focus(iced::widget::Id::new("dummy_unfocus"));
                    let snap =
                        snap_sidebar_item(app, app.sidebar_selection_idx, app.get_sidebar_len());
                    Task::batch(vec![unfocus, snap])
                }
                crate::gui::state::Focus::SearchInput => {
                    iced::widget::operation::focus("header_search_input")
                }
                crate::gui::state::Focus::AddTaskInput => {
                    iced::widget::operation::focus("main_input")
                }
                crate::gui::state::Focus::Journal => {
                    iced::widget::operation::focus("journal_editor")
                }
                crate::gui::state::Focus::JournalTitle => {
                    iced::widget::operation::focus("journal_title")
                }
            }
        }
        Message::FocusInput => {
            set_active_focus(app, Focus::AddTaskInput);
            operation::focus("main_input")
        }
        Message::FocusSearch => {
            set_active_focus(app, Focus::SearchInput);
            operation::focus("header_search_input")
        }
        Message::EnterPressed => {
            // Enter activates the keyboard-selected entry when the context
            // menu is already open (Up/Down move the selection).
            if app.active_context_menu.is_some() {
                return activate_context_menu(app);
            }

            if let Some(uid) = &app.moving_task_uid {
                if let Some(task) = app.store.get_task_ref(uid) {
                    let targets =
                        app.get_move_targets(&task.calendar_href, app.moving_task_is_tree);
                    if let Some(target) = targets.get(app.move_target_idx) {
                        return crate::gui::update::tasks::handle(
                            app,
                            Message::MoveTask(task.uid.clone(), target.href.clone()),
                        );
                    }
                }
                return Task::none();
            }

            if app.ics_import_dialog_open {
                if app.ics_import_selected_calendar.is_some()
                    && app.ics_import_task_count.unwrap_or(0) > 0
                {
                    return crate::gui::update::settings::handle(
                        app,
                        Message::IcsImportDialogConfirm,
                    );
                }
                return Task::none();
            }

            if app.active_focus == crate::gui::state::Focus::Sidebar {
                return handle(app, Message::SidebarInteractEnter);
            }

            if let Some(uid) = app.selected_uid.clone() {
                let task =
                    crate::gui::update::view::handle(app, Message::OpenContextMenu(uid, true));
                // Keyboard-opened menus start on the first entry so Enter
                // twice activates it, mirroring the TUI action menu.
                app.context_menu_cursor = Some(0);
                return task;
            }

            Task::none()
        }
        Message::SelectNext => {
            if app.active_context_menu.is_some() {
                return step_context_menu(app, true);
            }
            if app.active_focus == crate::gui::state::Focus::Sidebar {
                return step_sidebar(app, true);
            }
            if app.moving_task_uid.is_some() {
                return step_move_target(app, true);
            }
            if app.ics_import_dialog_open {
                return step_ics_import_calendar(app, true);
            }
            step_task_list(app, true)
        }
        Message::SelectPrev => {
            if app.active_context_menu.is_some() {
                return step_context_menu(app, false);
            }
            if app.active_focus == crate::gui::state::Focus::Sidebar {
                return step_sidebar(app, false);
            }
            if app.moving_task_uid.is_some() {
                return step_move_target(app, false);
            }
            if app.ics_import_dialog_open {
                return step_ics_import_calendar(app, false);
            }
            step_task_list(app, false)
        }
        Message::SelectFirst => jump_to_list_edge(app, false),
        Message::SelectLast => jump_to_list_edge(app, true),
        Message::DeleteSelected => {
            if app.sidebar_mode == SidebarMode::Journal {
                if let Some(uid) = app.journal_editing_uid.clone() {
                    return crate::gui::update::tasks::handle(app, Message::DeleteTaskTree(uid));
                }
                return Task::none();
            }
            if let Some(uid) = &app.selected_uid
                && let Some(idx) = app.find_task_index_by_uid(uid)
            {
                return crate::gui::update::tasks::handle(app, Message::DeleteTask(idx));
            }
            Task::none()
        }
        Message::ToggleSelected => {
            if app.active_focus == crate::gui::state::Focus::Sidebar {
                return handle(app, Message::SidebarInteractSpace);
            }
            if let Some(uid) = &app.selected_uid
                && let Some(idx) = app.find_task_index_by_uid(uid)
            {
                let task = app.get_task_at_index(idx).unwrap();
                if task.is_note_like() {
                    return Task::none();
                }
                return crate::gui::update::tasks::handle(app, Message::ToggleTask(idx));
            }
            Task::none()
        }
        Message::EditSelected => {
            if let Some(uid) = &app.selected_uid
                && let Some(idx) = app.find_task_index_by_uid(uid)
            {
                return crate::gui::update::tasks::handle(app, Message::EditTaskStart(idx));
            }
            Task::none()
        }
        Message::DismissError => {
            app.error_msg = None;
            Task::none()
        }
        Message::DismissInfo(version) => {
            if app.info_msg_version == version {
                app.info_msg = None;
                // Prevent the list from jumping to the top when the banner layout is removed
                return crate::gui::update::common::scroll_to_selected_delayed(app, false);
            }
            Task::none()
        }
        Message::ToggleAllCalendars(show_all) => {
            if show_all {
                app.hidden_calendars.clear();
                // Explicitly re-hide trash unless it is active
                if app.active_cal_href.as_deref() != Some(crate::storage::LOCAL_TRASH_HREF) {
                    app.hidden_calendars
                        .insert(crate::storage::LOCAL_TRASH_HREF.to_string());
                }
            } else {
                for cal in &app.calendars {
                    if app.active_cal_href.as_ref() != Some(&cal.href) {
                        app.hidden_calendars.insert(cal.href.clone());
                    }
                }
            }
            save_config(app);
            refresh_filtered_tasks(app);
            Task::perform(async { Ok::<(), String>(()) }, |_| Message::Refresh)
        }
        Message::IsolateCalendar(href) => {
            if app.sidebar_mode == SidebarMode::Categories {
                app.sidebar_mode = SidebarMode::Calendars;
            }
            app.session.focused_task_uid = None;
            app.active_cal_href = Some(href.clone());
            app.hidden_calendars.clear();
            for cal in &app.calendars {
                if cal.href != href {
                    app.hidden_calendars.insert(cal.href.clone());
                }
            }
            if app.disabled_calendars.contains(&href) {
                app.disabled_calendars.remove(&href);
            }
            save_config(app);
            refresh_filtered_tasks(app);

            if let Some(client) = &app.client {
                if !app.store.calendars.contains_key(&href) {
                    app.loading = true;
                }
                app.pending_refresh_generation = app.edit_generation;
                return Task::perform(async_fetch_wrapper(client.clone(), href), |res| {
                    Message::TasksRefreshed(res.map_err(|e| e.to_string()))
                });
            }
            Task::none()
        }
        Message::SidebarModeChanged(mode) => {
            if mode == SidebarMode::Calendars && !app.show_calendars_tab {
                return Task::none();
            }
            if mode == SidebarMode::Categories && !app.show_tags_tab {
                return Task::none();
            }
            if mode == SidebarMode::Locations && !app.show_locations_tab {
                return Task::none();
            }
            if mode == SidebarMode::Goals && !app.show_goals_tab {
                return Task::none();
            }
            if mode == SidebarMode::Journal && !app.show_journal_tab {
                return Task::none();
            }
            if app.sidebar_mode == SidebarMode::Journal && mode != SidebarMode::Journal {
                flush_journal_save(app);
            }
            app.sidebar_mode = mode;
            app.sidebar_selection_idx = 0;
            set_active_focus(app, Focus::Sidebar);
            if mode == SidebarMode::Journal {
                if app.journal_date_input.is_empty() {
                    app.journal_date_input = crate::model::calendar::format_ymd(
                        app.journal_date,
                        crate::model::calendar::calendar_system(),
                    );
                }
                if !app.journal_initialized {
                    // First visit since app start: default to today's daily
                    // note in the current write collection.
                    app.journal_initialized = true;
                    app.journal_date = chrono::Local::now().date_naive();
                    let today = app.journal_date;
                    app.journal_date_input = crate::model::calendar::format_ymd(
                        today,
                        crate::model::calendar::calendar_system(),
                    );
                    let href = app.resolve_journal_href(today);
                    app.journal_editing_uid = None;
                    app.journal_title_input.clear();
                    load_daily_note_into(app, &href, today);
                } else {
                    // Subsequent visit: restore whatever page/date was left,
                    // but fall back to today's daily note if the bound
                    // page/collection no longer exists or is filtered out.
                    let needs_fallback = if let Some(uid) = app.journal_editing_uid.clone() {
                        match app.store.get_task_ref(&uid) {
                            Some(t) if t.is_journal && app.collection_visible(&t.calendar_href) => {
                                app.active_cal_href = Some(t.calendar_href.clone());
                                false
                            }
                            _ => true,
                        }
                    } else {
                        let bound = app
                            .journal_editing_href
                            .clone()
                            .or_else(|| app.active_cal_href.clone());
                        !matches!(bound, Some(h) if app.collection_visible(&h))
                    };
                    if needs_fallback {
                        app.journal_title_input.clear();
                        app.journal_date = chrono::Local::now().date_naive();
                        let today = app.journal_date;
                        app.journal_date_input = crate::model::calendar::format_ymd(
                            today,
                            crate::model::calendar::calendar_system(),
                        );
                        let href = app.resolve_journal_href(today);
                        app.journal_editing_href = Some(href.clone());
                        app.active_cal_href = Some(href.clone());
                        load_daily_note_into(app, &href, today);
                    } else if let Some(uid) = app.journal_editing_uid.clone() {
                        // Reload the editor from the store: a sync that ran
                        // while this tab was closed may have updated the entry,
                        // and keeping the stale editor text would flush it back
                        // over the newer version when leaving the tab.
                        if app.store.get_task_ref(&uid).is_some() {
                            let md = crate::model::extractor::serialize_journal_document(
                                &app.store,
                                &uid,
                                &app.calendars,
                            );
                            app.set_journal_editor_content(
                                iced::widget::text_editor::Content::with_text(
                                    &crate::model::calendar::tag_edit_buffer(md),
                                ),
                            );
                            app.journal_history.clear();
                        }
                    } else if let Some(href) = app
                        .journal_editing_href
                        .clone()
                        .or_else(|| app.active_cal_href.clone())
                    {
                        // Same reload for the daily-note binding (no page uid).
                        let date = app.journal_date;
                        load_daily_note_into(app, &href, date);
                    }
                }
            }
            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::SelectJournalDate(date) => {
            flush_journal_save(app);
            app.journal_title_input.clear();
            app.journal_date = date;
            app.journal_date_input =
                crate::model::calendar::format_ymd(date, crate::model::calendar::calendar_system());
            let href = app.resolve_journal_href(date);
            load_daily_note_into(app, &href, date);
            Task::none()
        }
        Message::SelectJournalCollection(href) => {
            flush_journal_save(app);
            app.journal_editing_href = Some(href.clone());
            app.active_cal_href = Some(href.clone());
            app.journal_title_input.clear();
            let date = app.journal_date;
            load_daily_note_into(app, &href, date);
            Task::none()
        }
        Message::OpenJournalPage(uid) => {
            flush_journal_save(app);
            if let Some(task) = app.store.get_task_ref(&uid) {
                app.journal_editing_uid = Some(uid.clone());
                app.active_cal_href = Some(task.calendar_href.clone());
                app.journal_title_input = task.summary.clone();
                let md = crate::model::extractor::serialize_journal_document(
                    &app.store,
                    &uid,
                    &app.calendars,
                );
                app.set_journal_editor_content(iced::widget::text_editor::Content::with_text(
                    &crate::model::calendar::tag_edit_buffer(md),
                ));
                app.journal_history.clear();
                app.editor_maximized = true;
            } else {
                app.error_msg = Some(rust_i18n::t!("error_task_not_found").to_string());
            }
            Task::none()
        }
        Message::CreateJournalPage => create_journal_page(app, None),
        Message::CreateJournalSubPage(parent_uid) => create_journal_page(app, Some(parent_uid)),
        Message::JournalDateInputChanged(s) => {
            app.journal_date_input = s;
            Task::none()
        }
        Message::JournalTitleInputChanged(s) => {
            set_active_focus(app, Focus::JournalTitle);
            app.journal_title_input = s;
            // Debounce the store/journal update: a burst of keystrokes yields
            // a single update (applied in ApplyJournalTitle or on flush), not
            // one Batch per keystroke.
            app.journal_title_debounce_version = app.journal_title_debounce_version.wrapping_add(1);
            let version = app.journal_title_debounce_version;
            Task::perform(
                async move {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    version
                },
                Message::ApplyJournalTitle,
            )
        }
        Message::ApplyJournalTitle(version) => {
            if version == app.journal_title_debounce_version {
                flush_journal_title_save(app);
                refresh_filtered_tasks(app);
            }
            Task::none()
        }
        Message::ToggleArchivePage(uid) => {
            crate::gui::update::common::dispatch_intent(
                app,
                crate::model::AppIntent::ToggleArchive { uid },
            );
            Task::none()
        }
        Message::JournalDateInputSubmit => {
            let input = app.journal_date_input.trim().to_string();
            match crate::model::parser::parse_single_date_input(&input) {
                Some(parsed) => {
                    flush_journal_save(app);
                    app.journal_date = parsed;
                    let href = app.resolve_journal_href(parsed);
                    load_daily_note_into(app, &href, parsed);
                }
                None => {
                    app.error_msg = Some(rust_i18n::t!("error_invalid_date").to_string());
                }
            }
            Task::none()
        }
        Message::JournalContentChanged(action) => {
            set_active_focus(app, Focus::Journal);
            // The editor only scrolls on mouse wheel; track the offset so the
            // caret can be kept visible while typing.
            let is_scroll = matches!(action, iced::widget::text_editor::Action::Scroll { .. });
            if let iced::widget::text_editor::Action::Scroll { lines } = action {
                track_journal_editor_scroll(app, lines);
            }
            let is_enter = matches!(
                action,
                iced::widget::text_editor::Action::Edit(iced::widget::text_editor::Edit::Enter)
            );
            let old_text = app.journal_editor_content.text();
            app.journal_editor_content.perform(action);
            if is_enter {
                let cursor_pos = app.journal_editor_content.cursor().position;
                let line_idx = cursor_pos.line;
                let text = app.journal_editor_content.text();
                if line_idx > 0 {
                    let lines: Vec<&str> = text.split('\n').collect();
                    if line_idx - 1 < lines.len() {
                        let prev_line = lines[line_idx - 1];
                        let prefix = crate::model::extractor::extract_list_prefix(prev_line);
                        if !prefix.is_empty() {
                            if prev_line.trim() == prefix.trim() {
                                // Enter on an empty item: remove the newline and prefix.
                                app.journal_editor_content.perform(
                                    iced::widget::text_editor::Action::Edit(
                                        iced::widget::text_editor::Edit::Backspace,
                                    ),
                                );
                                for _ in 0..prefix.chars().count() {
                                    app.journal_editor_content.perform(
                                        iced::widget::text_editor::Action::Edit(
                                            iced::widget::text_editor::Edit::Backspace,
                                        ),
                                    );
                                }
                            } else {
                                // Continue the list on the new line.
                                for c in prefix.chars() {
                                    app.journal_editor_content.perform(
                                        iced::widget::text_editor::Action::Edit(
                                            iced::widget::text_editor::Edit::Insert(c),
                                        ),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            // Keep the caret on screen while typing; manual (wheel) scrolls
            // are left alone so the user can scroll away to re-read.
            if !is_scroll {
                ensure_journal_editor_caret_visible(app);
                // Scrolls change neither the text nor the selection, so the
                // cached counts stay valid for them.
                app.refresh_journal_counts();
            }
            if old_text != app.journal_editor_content.text() {
                app.journal_history.push(old_text);
                return tasks::schedule_journal_save(app);
            }
            Task::none()
        }
        Message::JournalIndent(indent) => {
            set_active_focus(app, Focus::Journal);
            let old_text = app.journal_editor_content.text();
            if indent {
                indent_line(&mut app.journal_editor_content);
            } else {
                outdent_line(&mut app.journal_editor_content);
            }
            if old_text != app.journal_editor_content.text() {
                app.journal_history.push(old_text);
                app.refresh_journal_counts();
                return tasks::schedule_journal_save(app);
            }
            Task::none()
        }
        Message::FocusJournalEditor => {
            set_active_focus(app, Focus::Journal);
            operation::focus(iced::widget::Id::new("journal_editor"))
        }
        Message::SpinnerTick => {
            app.spinner_frame = (app.spinner_frame + 1) % crate::gui::icon::SPINNER_FRAMES.len();
            Task::none()
        }
        Message::ConfettiTick => {
            if app
                .confetti
                .as_ref()
                .is_some_and(crate::gui::confetti::Confetti::is_finished)
            {
                app.confetti = None;
            }
            Task::none()
        }
        Message::SaveJournal(version) => {
            if version == app.journal_debounce_version {
                flush_journal_save(app);
            }
            Task::none()
        }
        Message::CategoryToggled(cat) => {
            set_active_focus(app, Focus::Sidebar);
            if let Some(pos) = app
                .session
                .selected_categories
                .iter()
                .position(|x| x == &cat)
            {
                app.session.selected_categories.remove(pos);
            } else {
                app.session.selected_categories.push(cat.clone());
            }
            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::LocationToggled(loc) => {
            set_active_focus(app, Focus::Sidebar);
            if let Some(pos) = app
                .session
                .selected_locations
                .iter()
                .position(|x| x == &loc)
            {
                app.session.selected_locations.remove(pos);
            } else {
                app.session.selected_locations.push(loc.clone());
            }
            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::ClearAllTags => {
            app.session.selected_categories.clear();
            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::ClearAllLocations => {
            app.session.selected_locations.clear();
            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::ClearAllFilters => {
            app.session.selected_categories.clear();
            app.session.selected_locations.clear();
            clear_search(app);
            app.session.focused_task_uid = None;
            refresh_filtered_tasks(app);
            if app.show_calendars_tab {
                app.sidebar_mode = SidebarMode::Calendars;
            }
            Task::none()
        }
        Message::CategoryMatchModeChanged(val) => {
            app.session.match_all_categories = val;
            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::ToggleTagCollapse(tag) => {
            crate::gui::update::common::dispatch_intent(
                app,
                crate::model::AppIntent::ToggleTagCollapse { tag },
            );
            save_config(app);
            Task::none()
        }
        Message::ToggleLocationCollapse(location) => {
            crate::gui::update::common::dispatch_intent(
                app,
                crate::model::AppIntent::ToggleLocationCollapse { location },
            );
            save_config(app);
            Task::none()
        }
        Message::SetPausedSortBehavior(val) => {
            app.paused_sort_behavior = val;
            save_config(app);
            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::SetSortPreset(val) => {
            app.sort_preset = val;
            save_config(app);
            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::SetDateFormat(val) => {
            app.date_format = val;
            crate::model::parser::set_configured_date_formats(val.chrono_formats());
            save_config(app);
            Task::none()
        }
        Message::SetCalendarSystem(val) => {
            if val == app.calendar_system {
                return Task::none();
            }
            // Flush and close edit sessions while the old system is still
            // active, so their rendered text parses under the system it was
            // rendered in; re-render the journal editor under the new one.
            // Without this, an open buffer rendered under the old system
            // (untagged when that system was Gregorian) would be parsed
            // under the new system on save.
            let journal_open = app.journal_editing_uid.is_some();
            if journal_open {
                flush_journal_save(app);
            }
            let had_sessions = cancel_edit_sessions_for_calendar_change(app);
            app.calendar_system = val;
            crate::model::calendar::set_calendar_system(val);
            // Selecting Jalali defaults the week start to Saturday (the
            // Jalali week start) while it is still the Monday default; a
            // deliberate Monday choice is overridden once, visibly, and can
            // be changed back in settings.
            if val == crate::config::CalendarSystem::Jalali
                && app.first_day_of_week == crate::config::FirstDayOfWeek::Monday
            {
                app.first_day_of_week = crate::config::FirstDayOfWeek::Saturday;
            }
            if journal_open {
                reload_journal_editor(app);
            }
            save_config(app);
            if had_sessions || journal_open {
                return flash_info_message(
                    app,
                    rust_i18n::t!("edit_cancelled_calendar_changed").to_string(),
                );
            }
            Task::none()
        }
        Message::ToggleSortStandardByPriorityToggle => {
            let new_val = !app.sort_standard_by_priority;
            super::update(
                app,
                Message::ToggleField(
                    crate::gui::message::BoolField::SortStandardByPriority,
                    new_val,
                ),
            )
        }
        Message::SelectCalendar(href) => {
            set_active_focus(app, Focus::Sidebar);
            if app.sidebar_mode == SidebarMode::Categories {
                app.sidebar_mode = SidebarMode::Calendars;
            }
            app.session.focused_task_uid = None;
            app.active_cal_href = Some(href.clone());
            if app.hidden_calendars.contains(&href) {
                app.hidden_calendars.remove(&href);
                save_config(app);
            }
            refresh_filtered_tasks(app);
            if let Some(client) = &app.client {
                if !app.store.calendars.contains_key(&href) {
                    app.loading = true;
                }
                app.pending_refresh_generation = app.edit_generation;
                return Task::perform(async_fetch_wrapper(client.clone(), href), |res| {
                    Message::TasksRefreshed(res.map_err(|e| e.to_string()))
                });
            }
            Task::none()
        }
        Message::ToggleCalendarDisabled(href, is_disabled) => {
            if is_disabled {
                app.disabled_calendars.insert(href.clone());
                if app.active_cal_href.as_ref() == Some(&href) {
                    app.active_cal_href = None;
                }
            } else {
                app.disabled_calendars.remove(&href);
            }
            save_config(app);
            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::ToggleCalendarVisibility(href, is_visible) => {
            if !is_visible && app.active_cal_href.as_ref() == Some(&href) {
                return Task::none();
            }
            if is_visible {
                app.hidden_calendars.remove(&href);
            } else {
                app.hidden_calendars.insert(href);
            }
            save_config(app);
            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::SearchChanged(action) => {
            set_active_focus(app, Focus::SearchInput);
            if let iced::widget::text_editor::Action::Edit(
                iced::widget::text_editor::Edit::Insert('\t'),
            ) = &action
            {
                // Tab in the search box applies/cycles a search suggestion when
                // one is available; TabPressed falls back to focus cycling.
                return Task::done(Message::TabPressed(true));
            }
            app.search_value.perform(action);
            app.session.search_term = app.search_value.text();
            if app.session.search_term.is_empty() {
                app.session.search_collapsed_tasks.clear();
            }

            app.search_debounce_version = app.search_debounce_version.wrapping_add(1);
            let version = app.search_debounce_version;

            Task::perform(
                async move {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    version
                },
                Message::ApplySearch,
            )
        }
        Message::ApplySearch(version) => {
            // Only refresh if the user hasn't typed anything else
            if version == app.search_debounce_version {
                refresh_filtered_tasks(app);
            }
            Task::none()
        }
        Message::ClearSearch => {
            clear_search(app);
            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::SetSearchTerm(term) => {
            app.search_value = iced::widget::text_editor::Content::with_text(&term);
            app.session.search_term = term;
            app.session.search_collapsed_tasks.clear();
            app.search_value
                .perform(iced::widget::text_editor::Action::Move(
                    iced::widget::text_editor::Motion::DocumentEnd,
                ));
            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::ToggleSidebar => {
            app.sidebar_is_hidden = !app.sidebar_is_hidden;
            save_config(app);
            Task::none()
        }
        Message::ToggleEditorMaximize => {
            app.editor_maximized = !app.editor_maximized;
            Task::none()
        }
        Message::ToggleQuickFilter => {
            let current = app.search_value.text();
            let new_text = if current.contains(&app.quick_filter_term) {
                current
                    .replace(&app.quick_filter_term, "")
                    .trim()
                    .to_string()
            } else {
                if current.is_empty() {
                    app.quick_filter_term.clone()
                } else {
                    format!("{} {}", app.quick_filter_term, current)
                }
            };
            app.search_value = iced::widget::text_editor::Content::with_text(&new_text);
            app.session.search_term = new_text.clone();
            app.search_value
                .perform(iced::widget::text_editor::Action::Move(
                    iced::widget::text_editor::Motion::DocumentEnd,
                ));
            app.search_debounce_version = app.search_debounce_version.wrapping_add(1);
            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::SetMinDuration(val) => {
            app.filter_min_duration = val;
            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::SetMaxDuration(val) => {
            app.filter_max_duration = val;
            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::ToggleIncludeUnsetDuration(val) => {
            app.filter_include_unset_duration = val;
            refresh_filtered_tasks(app);
            Task::none()
        }
        Message::ToggleDetails(uid) => {
            if app.expanded_tasks.contains(&uid) {
                app.expanded_tasks.remove(&uid);
            } else {
                app.expanded_tasks.insert(uid.clone());
            }
            app.selected_uid = Some(uid);
            Task::none()
        }
        Message::OpenHelp(tab) => {
            let icon_choice = match app.state {
                AppState::Help(_, choice) => choice,
                _ => fastrand::u8(0..crate::help::SUPPORT_ICONS.len() as u8),
            };
            app.state = AppState::Help(tab, icon_choice);
            Task::none()
        }
        Message::CloseHelp => {
            app.state = AppState::Active;
            Task::none()
        }
        Message::SwitchHelpTab(forward) => {
            if let AppState::Help(current_tab, icon_choice) = app.state {
                let next_tab = if forward {
                    match current_tab {
                        crate::help::HelpTab::Syntax => crate::help::HelpTab::Shortcuts,
                        crate::help::HelpTab::Shortcuts => crate::help::HelpTab::About,
                        crate::help::HelpTab::About => crate::help::HelpTab::Syntax,
                    }
                } else {
                    match current_tab {
                        crate::help::HelpTab::Syntax => crate::help::HelpTab::About,
                        crate::help::HelpTab::Shortcuts => crate::help::HelpTab::Syntax,
                        crate::help::HelpTab::About => crate::help::HelpTab::Shortcuts,
                    }
                };
                app.state = AppState::Help(next_tab, icon_choice);
            }
            Task::none()
        }
        Message::WindowDragged => {
            let now = std::time::Instant::now();
            let mut is_double = false;

            if let Some(last_time) = app.last_title_click
                && now.duration_since(last_time).as_millis() < 400
            {
                is_double = true;
            }
            app.last_title_click = Some(now);

            if is_double {
                app.last_title_click = None;
                on_latest_window(window::toggle_maximize)
            } else {
                on_latest_window(window::drag)
            }
        }
        Message::MinimizeWindow => on_latest_window(|id| window::minimize(id, true)),
        Message::CloseWindow => on_latest_window(window::close),
        Message::ResizeStart(direction) => {
            let dir = match direction {
                ResizeDirection::North => window::Direction::North,
                ResizeDirection::South => window::Direction::South,
                ResizeDirection::East => window::Direction::East,
                ResizeDirection::West => window::Direction::West,
                ResizeDirection::NorthEast => window::Direction::NorthEast,
                ResizeDirection::NorthWest => window::Direction::NorthWest,
                ResizeDirection::SouthEast => window::Direction::SouthEast,
                ResizeDirection::SouthWest => window::Direction::SouthWest,
            };
            on_latest_window(move |id| window::drag_resize(id, dir))
        }
        Message::WindowFocused(focused) => {
            app.is_window_focused = focused;
            Task::none()
        }
        Message::WindowResized(size) => {
            let was_narrow = app.current_window_size.width < 750.0;
            let is_narrow = size.width < 750.0;
            app.current_window_size = size;
            // A maximized window reports the full monitor size, which is not a
            // meaningful size to restore, so only persist while in the normal
            // (non-maximized) state.
            if !app.is_maximized {
                app.core_config.window_width = size.width;
                app.core_config.window_height = size.height;
            }

            // iced has no maximize-state event, so re-query it after every
            // resize and reconcile via Message::WindowMaximized.
            let maximized_task =
                on_latest_window(|id| window::is_maximized(id).map(Message::WindowMaximized));

            if !was_narrow && is_narrow {
                app.sidebar_is_hidden = true;
                save_config(app);
                maximized_task
            } else if was_narrow && !is_narrow {
                app.sidebar_is_hidden = false;
                save_config(app);
                maximized_task
            } else {
                app.resize_debounce_version = app.resize_debounce_version.wrapping_add(1);
                let version = app.resize_debounce_version;
                Task::batch(vec![
                    Task::perform(
                        async move {
                            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                            version
                        },
                        Message::ApplyWindowResize,
                    ),
                    maximized_task,
                ])
            }
        }
        Message::WindowMaximized(maximized) => {
            if app.is_maximized != maximized {
                app.is_maximized = maximized;
                if maximized {
                    // Entering maximized: the reported size is the full monitor,
                    // so keep the last normal size as the persisted size.
                    app.core_config.window_width = app.last_normal_size.width;
                    app.core_config.window_height = app.last_normal_size.height;
                } else {
                    // Entering normal: persist the restored size.
                    app.core_config.window_width = app.current_window_size.width;
                    app.core_config.window_height = app.current_window_size.height;
                    app.last_normal_size = app.current_window_size;
                }
                app.core_config.window_maximized = maximized;
                save_config(app);
            }
            Task::none()
        }
        Message::ApplyWindowResize(version) => {
            if version == app.resize_debounce_version {
                save_config(app);
            }
            Task::none()
        }
        // Focus Handlers (No scrolling)
        Message::FocusTag(tag) => {
            app.sidebar_mode = SidebarMode::Categories;
            app.session.selected_categories.clear();
            app.session.selected_categories.push(tag.clone());

            clear_search(app);
            refresh_filtered_tasks(app);
            // DO NOT scroll sidebar here, as user just clicked the arrow
            Task::none()
        }
        Message::FocusLocation(loc) => {
            app.sidebar_mode = SidebarMode::Locations;
            app.session.selected_locations.clear();
            app.session.selected_locations.push(loc.clone());

            clear_search(app);
            refresh_filtered_tasks(app);
            // DO NOT scroll sidebar here
            Task::none()
        }
        // KEEP: JumpToTag still scrolls (used for tags in task list)
        Message::JumpToTag(tag) => {
            app.sidebar_mode = SidebarMode::Categories;
            app.session.selected_categories.clear();

            let tags =
                crate::model::parser::resolve_selection_aliases(&tag, false, &app.tag_aliases);
            for t in &tags {
                app.session.selected_categories.push(t.clone());
            }

            clear_search(app);
            refresh_filtered_tasks(app);

            // Auto-scroll logic is kept for JumpTo...
            let all_cats = &app.cached_categories;
            let scroll_target = tags.first().unwrap_or(&tag);
            if let Some(index) = all_cats
                .iter()
                .position(|item| item.full_key == *scroll_target)
            {
                return snap_sidebar_item(app, index, all_cats.len());
            }
            Task::none()
        }
        // KEEP: JumpToLocation still scrolls
        Message::JumpToLocation(loc) => {
            app.sidebar_mode = SidebarMode::Locations;
            app.session.selected_locations.clear();

            let locs =
                crate::model::parser::resolve_selection_aliases(&loc, true, &app.tag_aliases);
            for l in &locs {
                app.session.selected_locations.push(l.clone());
            }

            clear_search(app);
            refresh_filtered_tasks(app);

            let all_locs = &app.cached_locations;
            let scroll_target = locs.first().unwrap_or(&loc);
            if let Some(index) = all_locs
                .iter()
                .position(|item| item.full_key == *scroll_target)
            {
                return snap_sidebar_item(app, index, all_locs.len());
            }
            Task::none()
        }
        Message::JumpToTask(uid) => {
            // Check if it's a journal page first
            if let Some(task) = app.store.get_task_ref(&uid).cloned()
                && task.is_journal
            {
                if app.sidebar_mode != SidebarMode::Journal {
                    app.sidebar_mode = SidebarMode::Journal;
                }
                if app.active_cal_href.as_ref() != Some(&task.calendar_href) {
                    app.active_cal_href = Some(task.calendar_href.clone());
                    if app.hidden_calendars.contains(&task.calendar_href) {
                        app.hidden_calendars.remove(&task.calendar_href);
                        save_config(app);
                    }
                }
                refresh_filtered_tasks(app);
                return handle(app, Message::OpenJournalPage(uid));
            }

            // 1. Find which calendar this task belongs to
            if let Some(href) = app.store.index.get(&uid).cloned() {
                // 2. If it's in a hidden or different active calendar, switch to it
                let mut needs_refresh = false;

                if app.active_cal_href.as_ref() != Some(&href) {
                    app.active_cal_href = Some(href.clone());
                    // Ensure it's not hidden
                    if app.hidden_calendars.contains(&href) {
                        app.hidden_calendars.remove(&href);
                        save_config(app);
                    }
                    needs_refresh = true;
                }

                // 3. Clear filters that might hide the task
                if app.sidebar_mode == SidebarMode::Journal
                    || app.sidebar_mode == SidebarMode::Goals
                {
                    app.sidebar_mode = SidebarMode::Calendars;
                    needs_refresh = true;
                }
                if !app.search_value.text().is_empty() {
                    clear_search(app);
                    needs_refresh = true;
                }
                if !app.session.selected_categories.is_empty() {
                    app.session.selected_categories.clear();
                    needs_refresh = true;
                }
                if !app.session.selected_locations.is_empty() {
                    app.session.selected_locations.clear();
                    needs_refresh = true;
                }

                if let Some(task) = app.store.get_task_ref(&uid).cloned() {
                    if task.status.is_done() && app.hide_completed {
                        app.hide_completed = false;
                        app.core_config.hide_completed = false;
                        save_config(app);
                        needs_refresh = true;
                    }

                    if task.status.is_done() {
                        let group_key = task.parent_uid.clone().unwrap_or_default();
                        if !app.session.expanded_done_groups.contains(&group_key) {
                            app.session.expanded_done_groups.push(group_key);
                            needs_refresh = true;
                        }
                    }

                    // Uncollapse ancestors
                    let mut to_uncollapse = Vec::new();
                    for p_uid in app.store.collect_ancestor_uids(&task.uid) {
                        if let Some(p_task) = app.store.get_task_ref(&p_uid)
                            && p_task.collapsed
                        {
                            to_uncollapse.push(p_uid);
                        }
                    }
                    for p_uid in to_uncollapse {
                        crate::gui::update::common::dispatch_intent(
                            app,
                            crate::model::AppIntent::SetTreeCollapse {
                                uid: p_uid,
                                collapsed: false,
                            },
                        );
                        needs_refresh = true;
                    }
                }

                if needs_refresh {
                    refresh_filtered_tasks(app);
                }

                // 4. Select and Expand
                app.selected_uid = Some(uid.clone());
                app.expanded_tasks.insert(uid.clone()); // Auto-expand details

                // 5. USE DELAYED SCROLL
                // We use delayed here because if we just un-hid the calendar or cleared filters,
                // the row widget does not exist in the current frame.
                scroll_to_selected_delayed(app, true)
            } else {
                // FALLBACK: Treat degraded/unresolved references as a search query!
                app.search_value = iced::widget::text_editor::Content::with_text(&uid);
                app.session.search_term = uid.clone();
                app.session.search_collapsed_tasks.clear();
                app.session.selected_categories.clear();
                app.session.selected_locations.clear();

                app.search_value
                    .perform(iced::widget::text_editor::Action::Move(
                        iced::widget::text_editor::Motion::DocumentEnd,
                    ));

                refresh_filtered_tasks(app);

                set_active_focus(app, Focus::SearchInput);

                iced::widget::operation::focus(iced::widget::Id::new("header_search_input"))
            }
        }
        Message::TagHovered(uid) => {
            app.hovered_tag_uid = uid;
            Task::none()
        }
        Message::OpenUrl(target) => {
            crate::system::open_url(&target);
            Task::none()
        }
        Message::OpenCoordinates(uid) => {
            if let Some(task) = app.store.get_task_ref(&uid)
                && let Some(geo) = &task.geo
            {
                crate::system::open_url(&format!("geo:{}", geo));
            }
            Task::none()
        }
        Message::OpenLocations(uid) => {
            let waypoints = app.store.get_tree_waypoints(&uid);
            if !waypoints.is_empty() {
                // Generate GPX content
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

                if let Ok(cache_dir) = app.ctx.get_cache_dir() {
                    let path = cache_dir.join(format!("locations_{}.gpx", uuid::Uuid::new_v4()));
                    if std::fs::write(&path, gpx_string).is_ok() {
                        crate::system::open_url(&path.to_string_lossy());
                    }
                }
            }
            Task::none()
        }
        Message::JumpToRandomTask => {
            // 1. Randomize icon for next time
            let mut rng = fastrand::Rng::new();
            let icons = crate::gui::icon::RANDOM_ICONS;
            app.random_icon = icons[rng.usize(..icons.len())];

            // Extract real tasks for the random weighted selector
            let real_tasks: Vec<crate::model::Task> = app
                .tasks
                .iter()
                .filter_map(|item| {
                    if let crate::store::TaskListItem::Task(t) = item {
                        Some((**t).clone())
                    } else {
                        None
                    }
                })
                .collect();

            // 2. Select Weighted Random Task
            if let Some(idx) = select_weighted_random_index(&real_tasks, app.default_priority)
                && let Some(task) = real_tasks.get(idx)
            {
                app.selected_uid = Some(task.uid.clone());
                // 3. Scroll to it
                return scroll_to_selected(app, true);
            }
            Task::none()
        }
        _ => Task::none(),
    }
}
