// File: ./src/gui/update/tasks.rs
// SPDX-License-Identifier: GPL-3.0-or-later
// Simplified GUI task handlers: always dispatch controller actions via
// DispatchIntent which routes to the TaskController.

use crate::gui::message::Message;
use crate::gui::state::{Focus, GuiApp, SidebarMode};
use crate::gui::update::common;
use crate::gui::update::network::release_loading;
use crate::model::{AppIntent, PENDING_REFRESH_ETAG};
use chrono::NaiveTime;
use iced::Task;
use iced::widget::text_editor;

/// Build the message to open a [[wiki link]] or URL under the caret in the
/// description editor, mirroring the cursor-context "open" action (ctrl+o).
/// Returns `OpenWikiLink` for wiki links (resolves, creating the page if
/// missing), `OpenUrl` for URLs, or `None` when the caret is not on a link.
fn description_caret_link_message(app: &GuiApp, line: &str, column: usize) -> Option<Message> {
    use crate::model::parser::{SyntaxType, strip_quotes, tokenize_smart_input};
    // iced reports the caret column in chars, but token offsets are byte
    // indices — convert so the lookup stays correct on multibyte text.
    let col: usize = line.chars().take(column).map(|c| c.len_utf8()).sum();
    let col = col.min(line.len());
    let tokens = tokenize_smart_input(line, false);
    let token = tokens.iter().find(|t| col >= t.start && col <= t.end)?;
    let raw = &line[token.start..token.end];
    match token.kind {
        SyntaxType::WikiLink => {
            let clean = strip_quotes(raw.trim_start_matches("[[").trim_end_matches("]]"));
            // [[target|alias]] -> open the target segment
            let target = clean.split('|').next()?.trim();
            if target.is_empty() {
                return None;
            }
            let ctx = app
                .editing_tree_uid
                .clone()
                .or(app.editing_uid.clone())
                .or(app.journal_editing_uid.clone());
            Some(Message::OpenWikiLink(target.to_string(), ctx))
        }
        SyntaxType::Url => {
            let stripped = raw.trim_start_matches("[[").trim_end_matches("]]");
            let clean = strip_quotes(stripped.trim_start_matches("url:"));
            if clean.is_empty() {
                return None;
            }
            Some(Message::OpenUrl(clean.to_string()))
        }
        _ => None,
    }
}

fn dispatch_and_maintain_selection(app: &mut GuiApp, intent: AppIntent, focus_uid: &str) {
    let was_selected = app.selected_uid.as_deref() == Some(focus_uid);
    let old_idx = app.find_task_index_by_uid(focus_uid);

    common::dispatch_intent(app, intent);

    if was_selected
        && let Some(idx) = old_idx
        && app.find_task_index_by_uid(focus_uid).is_none()
    {
        let new_idx = idx.min(app.tasks.len().saturating_sub(1));
        let mut fallback = None;
        for i in new_idx..app.tasks.len() {
            if let Some(t) = app.get_task_at_index(i) {
                fallback = Some(t.uid.clone());
                break;
            }
        }
        if fallback.is_none() {
            for i in (0..new_idx).rev() {
                if let Some(t) = app.get_task_at_index(i) {
                    fallback = Some(t.uid.clone());
                    break;
                }
            }
        }
        if fallback.is_some() {
            app.selected_uid = fallback;
        }
    }
}

/// Dispatch an intent that re-sorts the focused task, then keep selection on the row below it instead of following that task.
fn dispatch_and_select_next_row(app: &mut GuiApp, intent: AppIntent, uid: String) {
    let was_selected = app.selected_uid.as_ref() == Some(&uid);

    let next_uid = if was_selected {
        app.find_task_index_by_uid(&uid)
            .and_then(|idx| {
                app.get_task_at_index(idx + 1).or_else(|| {
                    if idx > 0 {
                        app.get_task_at_index(idx - 1)
                    } else {
                        None
                    }
                })
            })
            .map(|task| task.uid.clone())
    } else {
        None
    };

    dispatch_and_maintain_selection(app, intent, &uid);

    if was_selected
        && let Some(next_uid) = next_uid
        && app.find_task_index_by_uid(&next_uid).is_some()
    {
        app.selected_uid = Some(next_uid);
    }
}

fn handle_gui_text_undo(app: &mut GuiApp) {
    let is_desc = app.last_edited_field == 1 || app.input_history.undo.is_empty();
    if is_desc {
        if let Some(prev) = app.desc_history.pop_undo(app.description_value.text()) {
            app.description_value = text_editor::Content::with_text(&prev);
            app.description_value
                .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        }
    } else {
        if let Some(prev) = app.input_history.pop_undo(app.input_value.text()) {
            app.input_value = text_editor::Content::with_text(&prev);
            app.input_value
                .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        }
    }
}

fn handle_gui_text_redo(app: &mut GuiApp) {
    let is_desc = app.last_edited_field == 1 || app.input_history.redo.is_empty();
    if is_desc {
        if let Some(next) = app.desc_history.pop_redo(app.description_value.text()) {
            app.description_value = text_editor::Content::with_text(&next);
            app.description_value
                .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        }
    } else {
        if let Some(next) = app.input_history.pop_redo(app.input_value.text()) {
            app.input_value = text_editor::Content::with_text(&next);
            app.input_value
                .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        }
    }
}

/// Schedule the debounced journal save so pending editor text reaches the
/// store (and disk) shortly after the last change.
pub(crate) fn schedule_journal_save(app: &mut GuiApp) -> Task<Message> {
    app.journal_debounce_version = app.journal_debounce_version.wrapping_add(1);
    let version = app.journal_debounce_version;
    Task::perform(
        async move {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            version
        },
        Message::SaveJournal,
    )
}

fn handle_journal_text_undo(app: &mut GuiApp) -> Task<Message> {
    if let Some(prev) = app
        .journal_history
        .pop_undo(app.journal_editor_content.text())
    {
        app.set_journal_editor_content(text_editor::Content::with_text(&prev));
        app.journal_editor_content
            .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        common::ensure_journal_editor_caret_visible(app);
        return schedule_journal_save(app);
    }
    Task::none()
}

fn handle_journal_text_redo(app: &mut GuiApp) -> Task<Message> {
    if let Some(next) = app
        .journal_history
        .pop_redo(app.journal_editor_content.text())
    {
        app.set_journal_editor_content(text_editor::Content::with_text(&next));
        app.journal_editor_content
            .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        common::ensure_journal_editor_caret_visible(app);
        return schedule_journal_save(app);
    }
    Task::none()
}

/// Text placed on the clipboard when yanking a task: its smart string,
/// followed by the description when there is one.
fn task_clipboard_text(t: &crate::model::Task) -> String {
    if t.description.is_empty() {
        t.to_smart_string()
    } else {
        format!("{}\n\n{}", t.to_smart_string(), t.description)
    }
}

/// Resolve the uid a keyboard tree operation should target: the journal
/// sidebar page under the caret when the sidebar is focused in journal mode,
/// the journal entry being edited (falling back to the entry for the active
/// calendar's current date), or the selected task.
fn keyboard_tree_target_uid(app: &GuiApp) -> Option<String> {
    if app.active_focus == Focus::Sidebar && app.sidebar_mode == SidebarMode::Journal {
        app.cached_journal_pages
            .get(app.sidebar_selection_idx)
            .filter(|page| page.is_task)
            .map(|page| page.key.clone())
    } else if app.sidebar_mode == SidebarMode::Journal {
        app.journal_editing_uid.clone().or_else(|| {
            let target_href = app
                .active_cal_href
                .clone()
                .unwrap_or_else(|| crate::storage::LOCAL_CALENDAR_HREF.to_string());
            app.store
                .get_journal_entry(&target_href, app.journal_date)
                .map(|t| t.uid.clone())
        })
    } else {
        app.selected_uid.clone()
    }
}

/// Bump the edit generation, refresh the visible list, and queue a
/// background update for a task that was mutated in place.
fn commit_task_update(app: &mut GuiApp, task: crate::model::Task) {
    app.edit_generation = app.edit_generation.wrapping_add(1);
    common::refresh_filtered_tasks(app);
    send_batch(app, vec![crate::journal::Action::Update(task)]);
}

/// Queue a background update for every task touched by a retroactive alias
/// change, when there are any.
fn send_retroactive_updates(app: &mut GuiApp, batch: Vec<crate::model::Task>) {
    send_batch(
        app,
        batch
            .into_iter()
            .map(crate::journal::Action::Update)
            .collect(),
    );
}

/// Queue a background update for a batch of journal actions, when non-empty.
fn send_batch(app: &mut GuiApp, actions: Vec<crate::journal::Action>) {
    if actions.is_empty() {
        return;
    }
    if let Some(tx) = &app.bg_tx {
        let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::Batch(actions));
    }
}

/// Show an info message that auto-dismisses after four seconds, scrolling
/// the list to the selected row.
fn flash_info_message(app: &mut GuiApp, msg: String) -> Task<Message> {
    let info_task = common::flash_info_message(app, msg);
    Task::batch(vec![
        common::scroll_to_selected_delayed(app, false),
        info_task,
    ])
}

/// Apply an undo/redo record: replay its actions, push it onto the opposite
/// history stack, refocus the affected task and report the outcome.
fn apply_history_record(
    app: &mut GuiApp,
    record: crate::journal::UndoRecord,
    is_undo: bool,
) -> Task<Message> {
    app.edit_generation = app.edit_generation.wrapping_add(1);
    let saved = record.clone();
    let actions = if is_undo {
        record.reverse
    } else {
        record.forward
    };
    app.store.apply_actions(&actions);
    if is_undo {
        app.undo_history.push_redo(saved);
    } else {
        app.undo_history.push_undo(saved);
    }

    // Prevent jump: focus the task that was modified
    app.selected_uid = record.primary_uid.clone();
    common::refresh_filtered_tasks(app);

    if let Some(tx) = &app.bg_tx {
        let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::Batch(actions));
    }

    let msg = if is_undo {
        rust_i18n::t!("task_action_undone", desc = record.description).to_string()
    } else {
        rust_i18n::t!("task_action_redone", desc = record.description).to_string()
    };
    flash_info_message(app, msg)
}

/// Replace the token at `range` in `current` with `text`, keeping the rest
/// of the text. When the token is at the end a trailing space is appended so
/// subsequent input does not stick to the replacement.
fn apply_text_replacement(current: &str, range: &std::ops::Range<usize>, text: &str) -> String {
    let mut new_text = current[..range.start].to_string();
    new_text.push_str(text);
    if range.end < current.len() {
        new_text.push_str(&current[range.end..]);
    } else {
        new_text.push(' ');
    }
    new_text
}

/// The editor position (line, byte column) of a byte offset in `text`.
fn byte_offset_to_position(text: &str, offset: usize) -> text_editor::Position {
    let offset = offset.min(text.len());
    let mut line = 0;
    let mut line_start = 0;
    for (i, ch) in text.char_indices() {
        if i >= offset {
            return text_editor::Position {
                line,
                column: offset - line_start,
            };
        }
        if ch == '\n' {
            line += 1;
            line_start = i + 1;
        }
    }
    text_editor::Position {
        line,
        column: offset - line_start,
    }
}

/// Apply a suggestion to an editor's content: replace the token at `range`
/// with `text` and leave the caret right after it (plus the trailing space
/// appended when the token ended the buffer) instead of jumping to the end
/// of the document.
fn apply_suggestion_to_content(
    content: &mut text_editor::Content,
    range: std::ops::Range<usize>,
    text: &str,
) {
    let current = content.text();
    let at_buffer_end = range.end == current.len();
    let new_text = apply_text_replacement(&current, &range, text);
    *content = text_editor::Content::with_text(&new_text);
    content.move_to(text_editor::Cursor {
        position: byte_offset_to_position(
            &new_text,
            range.start + text.len() + usize::from(at_buffer_end),
        ),
        selection: None,
    });
}

/// Log dependency resolution warnings and surface them as a dismissible
/// error banner: an ambiguous or dangling `parent:`/`dep:`/`rel:` reference
/// must not fail silently.
fn handle_dependency_warnings(app: &mut GuiApp, warnings: Vec<crate::store::DependencyWarning>) {
    if warnings.is_empty() {
        return;
    }
    for w in &warnings {
        log::warn!("Dependency resolution: {}", w);
    }
    let details = warnings
        .iter()
        .map(|w| w.to_string())
        .collect::<Vec<_>>()
        .join("; ");
    app.error_msg =
        Some(rust_i18n::t!("dependency_resolution_failed", warnings = details).to_string());
}

/// Append `extra` to a description, joining with a blank line.
fn append_description(target: &mut String, extra: &str) {
    if extra.is_empty() {
        return;
    }
    if target.is_empty() {
        *target = extra.to_string();
    } else {
        target.push_str("\n\n");
        target.push_str(extra);
    }
}

/// Yank a task: mark it as the pending yank source and copy its text to the
/// clipboard when it is visible in the list. Yanking the already-yanked item
/// clears the yank state instead.
fn yank_task(app: &mut GuiApp, uid: &str) -> Task<Message> {
    if app.yanked_uid.as_deref() == Some(uid) {
        app.yanked_uid = None;
        app.yank_lock_active = false;
        return Task::none();
    }
    app.yanked_uid = Some(uid.to_string());
    let mut tasks = vec![common::scroll_to_selected(app, false)];
    if let Some(idx) = app.find_task_index_by_uid(uid)
        && let Some(t) = app.get_task_at_index(idx)
    {
        tasks.push(iced::clipboard::write(task_clipboard_text(t)));
    }
    Task::batch(tasks)
}

/// Apply an alarm action (snooze or dismiss) to a task and persist it when it
/// changed.
fn commit_alarm_update(
    app: &mut GuiApp,
    t_uid: &str,
    update: impl FnOnce(&mut crate::model::Task) -> bool,
) -> Task<Message> {
    let updated = app.store.get_task_mut(t_uid).and_then(|(task, _)| {
        if update(task) {
            // Snoozing/dismissing edits the task like any other change: the
            // sequence bump keeps fetches from overwriting the local alarm
            // state, stops the journal from confusing a newer queued snooze
            // with the action a sync is pushing, and lets 412 conflict
            // resolution recognize our own edit chain (TUI and mobile do the
            // same).
            task.sequence += 1;
            Some(task.clone())
        } else {
            None
        }
    });
    if let Some(task) = updated {
        commit_task_update(app, task);
    }
    Task::none()
}

pub fn handle(app: &mut GuiApp, message: Message) -> Task<Message> {
    match message {
        Message::Undo => {
            if app.active_focus == Focus::AddTaskInput {
                handle_gui_text_undo(app);
                return Task::none();
            }
            if app.active_focus == Focus::Journal {
                return handle_journal_text_undo(app);
            }

            if let Some(record) = app.undo_history.pop_undo() {
                return apply_history_record(app, record, true);
            }
            Task::none()
        }
        Message::Redo => {
            if app.active_focus == Focus::AddTaskInput {
                handle_gui_text_redo(app);
                return Task::none();
            }
            if app.active_focus == Focus::Journal {
                return handle_journal_text_redo(app);
            }

            if let Some(record) = app.undo_history.pop_redo() {
                return apply_history_record(app, record, false);
            }
            Task::none()
        }
        Message::EmptyTrashResult(Ok(count)) => {
            if count > 0 {
                // Invalidate any refresh that started before the purge so it
                // cannot resurrect the trashed items.
                app.edit_generation = app.edit_generation.wrapping_add(1);
                app.store.remove(crate::storage::LOCAL_TRASH_HREF);
                common::refresh_filtered_tasks(app);
            }
            flash_info_message(
                app,
                if count > 0 {
                    crate::i18n::t_plural("trash_emptied", count)
                } else {
                    rust_i18n::t!("trash_is_empty").to_string()
                },
            )
        }
        Message::EmptyTrashResult(Err(e)) => {
            log::error!("Empty trash failed: {}", e);
            app.error_msg = Some(e);
            Task::none()
        }
        Message::ApplySuggestionAt(range, index) => {
            // A suggestion chip was clicked: resolve the list the banner
            // rendered — the intact cycle's list when Tab already picked from
            // it, otherwise a fresh suggestion run for the word at `range` —
            // then apply the clicked entry and drop the cycle: a click is
            // definitive, so the banner re-runs the engine at the new caret
            // and closes instead of staying open on the applied entry.
            let editor = common::active_suggestion_editor(app);
            let text = match editor {
                crate::gui::state::SuggestionEditor::Journal => app.journal_editor_content.text(),
                crate::gui::state::SuggestionEditor::TaskDescription => {
                    app.description_value.text()
                }
                crate::gui::state::SuggestionEditor::TaskInput => app.input_value.text(),
                crate::gui::state::SuggestionEditor::Search => app.search_value.text(),
            };

            let cycled = app.suggestion_cycle.as_ref().filter(|c| {
                c.editor == editor
                    && c.range == range
                    && text.get(c.range.clone())
                        == Some(c.suggestions[c.index].replacement.as_str())
            });
            let suggs = match cycled {
                Some(c) => c.suggestions.clone(),
                None => {
                    let fresh = if editor == crate::gui::state::SuggestionEditor::Search {
                        crate::model::autocomplete::suggest_search(
                            &text,
                            range.end,
                            &app.store,
                            &app.tag_aliases,
                            &app.calendars,
                            &app.visible_calendar_hrefs(),
                        )
                    } else {
                        crate::model::autocomplete::suggest(
                            &text,
                            range.end,
                            &app.store,
                            &app.tag_aliases,
                            &app.calendars,
                            &app.visible_calendar_hrefs(),
                        )
                    };
                    let Some((_, suggs)) = fresh else {
                        return Task::none();
                    };
                    suggs
                }
            };
            let Some(s) = suggs.get(index) else {
                return Task::none();
            };
            let replacement = s.replacement.clone();
            app.suggestion_cycle = None;
            handle(app, Message::ApplySuggestion(range, replacement))
        }
        Message::ApplySuggestion(range, text) => {
            if common::active_suggestion_editor(app) == crate::gui::state::SuggestionEditor::Search
            {
                apply_suggestion_to_content(&mut app.search_value, range, &text);
                app.session.search_term = app.search_value.text();
                return iced::widget::operation::focus(iced::widget::Id::new(
                    "header_search_input",
                ));
            }
            if app.sidebar_mode == SidebarMode::Journal {
                let current = app.journal_editor_content.text();
                app.journal_history.push(current.clone());
                apply_suggestion_to_content(&mut app.journal_editor_content, range, &text);
                app.refresh_journal_counts();

                common::set_active_focus(app, Focus::Journal);
                return Task::batch(vec![
                    iced::widget::operation::focus(iced::widget::Id::new("journal_editor")),
                    schedule_journal_save(app),
                ]);
            }

            common::set_active_focus(app, Focus::AddTaskInput);

            let is_desc = app.last_edited_field == 1 || app.editing_tree_uid.is_some();

            if is_desc {
                let current = app.description_value.text();
                app.desc_history.push(current.clone());

                apply_suggestion_to_content(&mut app.description_value, range, &text);
                iced::widget::operation::focus(iced::widget::Id::new("description_input"))
            } else {
                let current = app.input_value.text();
                app.input_history.push(current.clone());

                apply_suggestion_to_content(&mut app.input_value, range, &text);
                iced::widget::operation::focus(iced::widget::Id::new("main_input"))
            }
        }
        Message::InputChanged(action) => {
            common::set_active_focus(app, Focus::AddTaskInput);
            // Any interaction with the add-task input makes it the target of
            // suggestion Tab cycling.
            app.last_edited_field = 0;
            if let text_editor::Action::Edit(text_editor::Edit::Enter) = action {
                return handle_submit(app, false);
            }
            let old_text = app.input_value.text();
            app.input_value.perform(action);
            if old_text != app.input_value.text() {
                app.input_history.push(old_text);
            }
            Task::none()
        }

        Message::DescriptionChanged(action) => {
            // Any interaction with the description editor makes it the
            // target of suggestion Tab cycling.
            app.last_edited_field = 1;
            // Ctrl+click a [[wiki link]] or URL in the description to open it,
            // mirroring the cursor-context open action (ctrl+o).
            if let text_editor::Action::Click(_) = action
                && crate::gui::subscription::cmd_held()
            {
                app.description_value.perform(action);
                let cursor_pos = app.description_value.cursor().position;
                if let Some(line) = app.description_value.line(cursor_pos.line)
                    && let Some(msg) =
                        description_caret_link_message(app, &line.text, cursor_pos.column)
                {
                    return Task::done(msg);
                }
                return Task::none();
            }

            let is_enter = matches!(action, text_editor::Action::Edit(text_editor::Edit::Enter));
            let old_text = app.description_value.text();

            app.description_value.perform(action);

            if is_enter {
                let cursor_pos = app.description_value.cursor().position;
                let line_idx = cursor_pos.line;
                let text = app.description_value.text();

                if line_idx > 0 {
                    let lines: Vec<&str> = text.split('\n').collect();
                    if line_idx - 1 < lines.len() {
                        let prev_line = lines[line_idx - 1];
                        let prefix = crate::model::extractor::extract_list_prefix(prev_line);
                        if !prefix.is_empty() {
                            if prev_line.trim() == prefix.trim() {
                                // User hit enter on an empty item: remove the newline and prefix.
                                app.description_value.perform(text_editor::Action::Edit(
                                    text_editor::Edit::Backspace,
                                ));
                                for _ in 0..prefix.chars().count() {
                                    app.description_value.perform(text_editor::Action::Edit(
                                        text_editor::Edit::Backspace,
                                    ));
                                }
                            } else {
                                // Auto-indent the next item
                                for c in prefix.chars() {
                                    app.description_value.perform(text_editor::Action::Edit(
                                        text_editor::Edit::Insert(c),
                                    ));
                                }
                            }
                        }
                    }
                }
            }

            if old_text != app.description_value.text() {
                app.desc_history.push(old_text);
            }

            Task::none()
        }

        Message::DescriptionIndent(indent) => {
            let old_text = app.description_value.text();
            if indent {
                common::indent_line(&mut app.description_value);
            } else {
                common::outdent_line(&mut app.description_value);
            }
            if old_text != app.description_value.text() {
                app.desc_history.push(old_text);
                app.last_edited_field = 1;
            }
            Task::none()
        }

        Message::StartCreateChild(parent_uid) => {
            app.creating_child_of = Some(parent_uid.clone());
            app.selected_uid = Some(parent_uid.clone());
            app.creating_with_desc = false;

            prefill_child_input(app, &parent_uid);

            app.input_history.clear();
            app.desc_history.clear();
            app.last_edited_field = 0;

            common::set_active_focus(app, Focus::AddTaskInput);

            iced::widget::operation::focus(iced::widget::Id::new("main_input"))
        }

        Message::StartCreateWithDescription => {
            app.creating_with_desc = true;

            common::set_active_focus(app, Focus::AddTaskInput);

            if app.input_value.text().trim().is_empty() {
                iced::widget::operation::focus(iced::widget::Id::new("main_input"))
            } else {
                iced::widget::operation::focus(iced::widget::Id::new("description_input"))
            }
        }

        Message::SubmitTask => handle_submit(app, false),
        Message::SaveTaskKeepEditing => handle_submit(app, true),

        Message::SaveAndSwitchEditor => {
            // Save the current edit, then reopen the other editor for the
            // same task (tree editor <-> summary/description editor).
            let tree_uid = app.editing_tree_uid.clone();
            let desc_uid = app.editing_uid.clone();

            let task = handle_submit(app, false);

            if let Some(uid) = tree_uid {
                if let Some(idx) = app.find_task_index_by_uid(&uid) {
                    return Task::batch(vec![task, handle(app, Message::EditTaskStart(idx))]);
                }
            } else if let Some(uid) = desc_uid {
                return Task::batch(vec![task, handle(app, Message::EditTaskTree(uid))]);
            }
            task
        }

        Message::EditTaskStart(index) => {
            let data = app
                .get_task_at_index(index)
                .map(|t| (t.uid.clone(), t.to_smart_string()));
            if let Some((task_uid, task_summary)) = data {
                app.input_value = text_editor::Content::with_text(&task_summary);
                app.input_value
                    .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));

                // The subtree minus the root line: a save re-binds what the
                // user saw (child shadows render inline).
                let desc_md = crate::model::extractor::serialize_merged_description(
                    &app.store,
                    &task_uid,
                    &app.calendars,
                );
                // Calendar guard: record the system this edit session was
                // rendered under (inline input field) and mark the
                // description buffer, so a mid-edit setting change aborts
                // the save instead of misparsing dates.
                crate::model::calendar::record_inline_edit(&task_uid);
                app.description_value = text_editor::Content::with_text(
                    &crate::model::calendar::tag_edit_buffer(desc_md),
                );

                app.input_history.clear();
                app.desc_history.clear();
                app.last_edited_field = 0;

                app.editing_uid = Some(task_uid.clone());
                app.selected_uid = Some(task_uid);

                common::set_active_focus(app, Focus::AddTaskInput);

                return iced::widget::operation::focus(iced::widget::Id::new("main_input"));
            }
            Task::none()
        }

        Message::EditTaskTree(uid) => {
            if let Some(idx) = app.find_task_index_by_uid(&uid) {
                let data = app
                    .get_task_at_index(idx)
                    .map(|t| (t.uid.clone(), t.is_journal));
                if let Some((task_uid, is_journal)) = data {
                    // For tree editing, we don't use the top input field for the summary anymore.
                    // The entire tree (including root) is edited in the description field.
                    app.input_value = text_editor::Content::new();

                    let tree_md = crate::model::extractor::serialize_task_tree(
                        &app.store,
                        &task_uid,
                        &app.calendars,
                        is_journal,
                    );
                    app.description_value = text_editor::Content::with_text(
                        &crate::model::calendar::tag_edit_buffer(tree_md),
                    );

                    app.input_history.clear();
                    app.desc_history.clear();
                    app.last_edited_field = 1;

                    app.editing_tree_uid = Some(task_uid.clone());
                    app.selected_uid = Some(task_uid);

                    common::set_active_focus(app, Focus::AddTaskInput);

                    return iced::widget::operation::focus(iced::widget::Id::new(
                        "description_input",
                    ));
                }
            }
            Task::none()
        }

        Message::KeyboardEditTree => {
            if let Some(uid) = keyboard_tree_target_uid(app) {
                return handle(app, Message::EditTaskTree(uid));
            }
            Task::none()
        }

        Message::CancelEdit => {
            app.input_history.clear();
            app.desc_history.clear();

            app.input_value = text_editor::Content::new();
            app.description_value = text_editor::Content::new();
            if let Some(uid) = app.editing_uid.take() {
                crate::model::calendar::clear_inline_edit(&uid);
            }
            app.editing_tree_uid = None;
            app.creating_child_of = None;
            app.child_lock_active = false;
            app.creating_with_desc = false;
            app.editor_maximized = false;
            common::scroll_to_selected(app, true)
        }

        Message::ToggleTaskShift(uid) => {
            app.maybe_celebrate(&uid);
            dispatch_and_select_next_row(app, AppIntent::ToggleTaskShift { uid: uid.clone() }, uid);
            Task::none()
        }

        Message::CompleteTree(uid) => {
            app.maybe_celebrate(&uid);
            dispatch_and_select_next_row(app, AppIntent::CompleteTree { uid: uid.clone() }, uid);
            Task::none()
        }

        Message::ShiftSpaceSelected => {
            if let Some(uid) = app.selected_uid.clone()
                && let Some(idx) = app.find_task_index_by_uid(&uid)
                && let Some(t) = app.get_task_at_index(idx)
            {
                if t.is_note_like() {
                    return Task::none();
                }
                let intent = if t.rrule.is_some() {
                    AppIntent::ToggleTaskShift { uid: uid.clone() }
                } else if t.has_subtasks {
                    AppIntent::CompleteTree { uid: uid.clone() }
                } else {
                    AppIntent::ToggleTask { uid: uid.clone() }
                };
                app.maybe_celebrate(&uid);
                dispatch_and_select_next_row(app, intent, uid);
            }
            Task::none()
        }

        Message::ToggleTask(index) => {
            let data = app.get_task_at_index(index).map(|t| {
                (
                    t.uid.clone(),
                    t.etag == PENDING_REFRESH_ETAG,
                    t.status.is_done(),
                )
            });
            if let Some((uid, is_pending, is_done)) = data {
                if is_pending {
                    return Task::none();
                }
                if is_done {
                    dispatch_and_maintain_selection(
                        app,
                        AppIntent::ToggleTask { uid: uid.clone() },
                        &uid,
                    );
                } else {
                    app.maybe_celebrate(&uid);
                    dispatch_and_select_next_row(
                        app,
                        AppIntent::ToggleTask { uid: uid.clone() },
                        uid,
                    );
                }
            }
            Task::none()
        }

        Message::ToggleDoneGroup(key) => {
            common::dispatch_intent(app, crate::model::AppIntent::ToggleDoneGroup { key });
            common::save_config(app);
            Task::none()
        }
        Message::ToggleTreeCollapse(uid) => {
            common::dispatch_intent(app, AppIntent::ToggleTreeCollapse { uid });
            Task::none()
        }
        Message::SetTreeCollapse(uid, collapsed) => {
            common::dispatch_intent(app, AppIntent::SetTreeCollapse { uid, collapsed });
            Task::none()
        }
        Message::DeleteTask(index) => {
            if let Some(uid) = app.get_task_at_index(index).map(|t| t.uid.clone()) {
                app.selected_uid = Some(uid.clone());
                dispatch_and_maintain_selection(
                    app,
                    AppIntent::DeleteTask { uid: uid.clone() },
                    &uid,
                );
            }
            Task::none()
        }

        Message::EditSelectedDescription => {
            if let Some(uid) = &app.selected_uid
                && let Some(idx) = app.find_task_index_by_uid(uid)
            {
                return Task::batch(vec![
                    handle(app, Message::EditTaskStart(idx)),
                    iced::widget::operation::focus(iced::widget::Id::new("description_input")),
                ]);
            }
            Task::none()
        }

        Message::PromoteSelected => {
            if let Some(uid) = app.selected_uid.clone() {
                common::dispatch_intent(app, AppIntent::RemoveParent { uid });
            }
            Task::none()
        }

        Message::DemoteSelected => {
            if let Some(uid) = app.selected_uid.clone()
                && let Some(idx) = app.find_task_index_by_uid(&uid)
                && idx > 0
                // The row above may be a group header (not a task); in that
                // case there is no visible parent to demote into, so no-op.
                && let Some(parent) = app.get_task_at_index(idx - 1)
            {
                let parent_candidate_uid = parent.uid.clone();
                if parent_candidate_uid != uid {
                    app.yanked_uid = Some(parent_candidate_uid);
                    return handle(app, Message::MakeChild(uid));
                }
            }
            Task::none()
        }

        Message::YankSelected => {
            if let Some(uid) = app.selected_uid.clone() {
                yank_task(app, &uid)
            } else {
                Task::none()
            }
        }

        Message::KeyboardLinkChild => {
            if let Some(parent_uid) = app.yanked_uid.clone()
                && let Some(selected_uid) = app.selected_uid.clone()
                && parent_uid != selected_uid
            {
                dispatch_and_maintain_selection(
                    app,
                    AppIntent::MakeChild {
                        uid: selected_uid.clone(),
                        parent_uid,
                    },
                    &selected_uid,
                );
            }
            Task::none()
        }

        Message::KeyboardCreateChild => {
            if let Some(uid) = keyboard_tree_target_uid(app) {
                return handle(app, Message::StartCreateChild(uid));
            }
            Task::none()
        }

        Message::KeyboardAddDependency => {
            if let Some(blocker_uid) = app.yanked_uid.clone()
                && let Some(uid) = app.selected_uid.clone()
            {
                common::dispatch_intent(app, AppIntent::AddDependency { uid, blocker_uid });
            }
            Task::none()
        }

        Message::KeyboardAddRelation => {
            if let Some(related_uid) = app.yanked_uid.clone()
                && let Some(uid) = app.selected_uid.clone()
            {
                common::dispatch_intent(app, AppIntent::AddRelatedTo { uid, related_uid });
            }
            Task::none()
        }

        Message::KeyboardToggleDetails => {
            if let Some(uid) = app.selected_uid.clone() {
                return crate::gui::update::view::handle(app, Message::ToggleDetails(uid));
            }
            Task::none()
        }

        Message::KeyboardDuplicateTask => {
            if let Some(selected) = app.selected_uid.clone() {
                return handle(app, Message::DuplicateTask(selected));
            }
            Task::none()
        }

        Message::KeyboardToggleTreeCollapse => {
            if app.active_focus == crate::gui::state::Focus::Sidebar {
                match app.sidebar_mode {
                    SidebarMode::Calendars => {}
                    SidebarMode::Categories => {
                        let cats = &app.cached_categories;
                        if let Some(cat) = cats.get(app.sidebar_selection_idx)
                            && cat.has_children
                        {
                            return crate::gui::update::view::handle(
                                app,
                                Message::ToggleTagCollapse(cat.full_key.clone()),
                            );
                        }
                    }
                    SidebarMode::Locations => {
                        let locs = &app.cached_locations;
                        if let Some(loc) = locs.get(app.sidebar_selection_idx)
                            && loc.has_children
                        {
                            return crate::gui::update::view::handle(
                                app,
                                Message::ToggleLocationCollapse(loc.full_key.clone()),
                            );
                        }
                    }
                    SidebarMode::Journal => {
                        if let Some(page) = app.cached_journal_pages.get(app.sidebar_selection_idx)
                            && page.has_children
                        {
                            if page.is_task {
                                return crate::gui::update::tasks::handle(
                                    app,
                                    Message::ToggleTreeCollapse(page.key.clone()),
                                );
                            } else {
                                return crate::gui::update::view::handle(
                                    app,
                                    Message::ToggleTagCollapse(page.key.clone()),
                                );
                            }
                        }
                    }
                    SidebarMode::Goals => {}
                }
                return Task::none();
            }

            if let Some(uid) = app.selected_uid.clone()
                && let Some(idx) = app.find_task_index_by_uid(&uid)
                && let Some(task) = app.get_task_at_index(idx)
            {
                return handle(app, Message::SetTreeCollapse(uid, !task.collapsed));
            }
            Task::none()
        }

        Message::DuplicateTask(uid) => {
            app.yanked_uid = None;
            app.yank_lock_active = false;
            common::dispatch_intent(app, AppIntent::DuplicateTaskTree { uid });
            Task::none()
        }

        Message::KeyboardOpenLocations => {
            if let Some(uid) = app.selected_uid.clone()
                && let Some(task) = app.store.get_task_ref(&uid)
            {
                let count = task.tree_location_count;
                if count > 1 {
                    return crate::gui::update::view::handle(app, Message::OpenLocations(uid));
                } else if count == 1 {
                    return crate::gui::update::view::handle(app, Message::OpenCoordinates(uid));
                }
            }
            Task::none()
        }

        Message::KeyboardOpenUrl => {
            if let Some(uid) = app.selected_uid.clone()
                && let Some(task) = app.store.get_task_ref(&uid)
                && let Some(url) = &task.url
            {
                return crate::gui::update::view::handle(app, Message::OpenUrl(url.clone()));
            }
            Task::none()
        }

        Message::KeyboardDeleteTaskTree => {
            // In journal mode the main list is hidden, so `selected_uid` is stale.
            // Only the visible page being edited may be deleted; otherwise the
            // hotkey would yank an unrelated task from the previous view.
            if app.sidebar_mode == SidebarMode::Journal {
                if let Some(uid) = app.journal_editing_uid.clone() {
                    return handle(app, Message::DeleteTaskTree(uid));
                }
                return Task::none();
            }
            if let Some(uid) = app.selected_uid.clone() {
                return handle(app, Message::DeleteTaskTree(uid));
            }
            Task::none()
        }

        Message::DeleteTaskTree(uid) => {
            app.yanked_uid = None;
            app.yank_lock_active = false;

            if app.journal_editing_uid.as_ref() == Some(&uid) {
                app.journal_editing_uid = None;
            }

            dispatch_and_maintain_selection(
                app,
                AppIntent::DeleteTaskTree { uid: uid.clone() },
                &uid,
            );
            Task::none()
        }

        Message::RestoreTask(uid) => {
            dispatch_and_maintain_selection(
                app,
                AppIntent::RestoreTaskTree { uid: uid.clone() },
                &uid,
            );
            Task::none()
        }

        Message::ToggleActiveSelected => {
            if let Some(uid) = app.selected_uid.clone()
                && let Some(idx) = app.find_task_index_by_uid(&uid)
                && let Some(t) = app.get_task_at_index(idx)
            {
                if t.status == crate::model::TaskStatus::InProcess {
                    common::dispatch_intent(app, AppIntent::PauseTask { uid });
                } else {
                    common::dispatch_intent(app, AppIntent::StartTask { uid });
                }
            }
            Task::none()
        }

        Message::StopSelected => {
            if let Some(uid) = app.selected_uid.clone() {
                common::dispatch_intent(app, AppIntent::StopTask { uid });
            }
            Task::none()
        }

        Message::CancelSelected => {
            if let Some(uid) = app.selected_uid.clone() {
                dispatch_and_select_next_row(app, AppIntent::CancelTask { uid: uid.clone() }, uid);
            }
            Task::none()
        }

        Message::ChangePrioritySelected(delta) => {
            if let Some(uid) = app.selected_uid.clone() {
                common::dispatch_intent(app, AppIntent::ChangePriority { uid, delta });
            }
            Task::none()
        }

        Message::ChangePriority(index, delta) => {
            if let Some(uid) = app.get_task_at_index(index).map(|t| t.uid.clone()) {
                app.selected_uid = Some(uid.clone());
                common::dispatch_intent(app, AppIntent::ChangePriority { uid, delta });
            }
            Task::none()
        }

        Message::CancelTask(index) => {
            if let Some(uid) = app.get_task_at_index(index).map(|t| t.uid.clone()) {
                app.selected_uid = Some(uid.clone());
                dispatch_and_select_next_row(app, AppIntent::CancelTask { uid: uid.clone() }, uid);
            }
            Task::none()
        }

        Message::EndRecurrence(uid) => {
            app.selected_uid = Some(uid.clone());
            dispatch_and_select_next_row(app, AppIntent::EndRecurrence { uid: uid.clone() }, uid);
            Task::none()
        }

        Message::MoveTask(uid, target_href) => {
            app.selected_uid = Some(uid.clone());
            app.moving_task_uid = None;
            let intent = if app.moving_task_is_tree {
                AppIntent::MoveTaskTree {
                    uid: uid.clone(),
                    target_href: target_href.clone(),
                }
            } else {
                AppIntent::MoveTask {
                    uid: uid.clone(),
                    target_href: target_href.clone(),
                }
            };
            dispatch_and_maintain_selection(app, intent, &uid);

            if app.sidebar_mode == SidebarMode::Journal {
                app.journal_editing_href = Some(target_href.clone());
                app.active_cal_href = Some(target_href);
                crate::gui::update::common::refresh_filtered_tasks(app);
            }

            Task::none()
        }

        Message::StartTask(uid) => {
            common::dispatch_intent(app, AppIntent::StartTask { uid });
            Task::none()
        }

        Message::PauseTask(uid) => {
            common::dispatch_intent(app, AppIntent::PauseTask { uid });
            Task::none()
        }

        Message::StopTask(uid) => {
            common::dispatch_intent(app, AppIntent::StopTask { uid });
            Task::none()
        }

        Message::YankTask(uid) => {
            app.selected_uid = Some(uid.clone());
            yank_task(app, &uid)
        }

        Message::CopyToClipboard(text) => {
            let mut tasks = vec![iced::clipboard::write(text)];
            tasks.push(flash_info_message(
                app,
                rust_i18n::t!("copied_to_clipboard").to_string(),
            ));
            Task::batch(tasks)
        }

        Message::CopyVersionToClipboard(text) => {
            app.version_copied = true;
            let mut tasks = vec![iced::clipboard::write(text)];
            tasks.push(common::flash_info_message(
                app,
                rust_i18n::t!("copied_to_clipboard").to_string(),
            ));
            Task::batch(tasks)
        }

        Message::VersionHoverExited => {
            app.version_copied = false;
            Task::none()
        }

        Message::CopyTaskUrl(uid) => {
            let url = app.store.get_task_ref(&uid).and_then(|t| t.first_url());
            match url {
                Some(url) => {
                    let mut tasks = vec![iced::clipboard::write(url)];
                    tasks.push(flash_info_message(
                        app,
                        rust_i18n::t!("copied_to_clipboard").to_string(),
                    ));
                    Task::batch(tasks)
                }
                None => Task::none(),
            }
        }

        Message::TogglePin(uid) => {
            common::dispatch_intent(app, AppIntent::TogglePin { uid });
            Task::none()
        }

        Message::EscCaptured => {
            common::set_active_focus(app, Focus::MainList);
            app.info_msg = None;
            if app.editing_uid.is_some()
                || app.editing_tree_uid.is_some()
                || app.creating_child_of.is_some()
                || app.creating_with_desc
            {
                app.input_value = text_editor::Content::new();
                app.description_value = text_editor::Content::new();
                if let Some(uid) = app.editing_uid.take() {
                    crate::model::calendar::clear_inline_edit(&uid);
                }
                app.editing_tree_uid = None;
                app.creating_child_of = None;
                app.creating_with_desc = false;
                app.editor_maximized = false;
            }
            common::scroll_to_selected_delayed(app, false)
        }

        Message::EscapePressed => {
            common::set_active_focus(app, Focus::MainList);
            let mut needs_refresh = false;
            let mut captured_action = false;

            if app.info_msg.is_some() {
                app.info_msg = None;
                captured_action = true;
            } else if app.moving_task_uid.is_some() {
                app.moving_task_uid = None;
                captured_action = true;
            } else if app.location_coords_target.is_some() {
                app.location_coords_target = None;
                app.location_coords_input.clear();
                captured_action = true;
            } else if app.current_location_target.is_some() {
                app.current_location_target = None;
                app.current_location_input.clear();
                captured_action = true;
            } else if app.confirm_delete_all_open {
                app.confirm_delete_all_open = false;
                captured_action = true;
            } else if app.ics_import_dialog_open {
                app.ics_import_dialog_open = false;
                app.ics_import_file_path = None;
                app.ics_import_content = None;
                app.ics_import_selected_calendar = None;
                app.ics_import_task_count = None;
                captured_action = true;
            } else if app.editing_uid.is_some()
                || app.editing_tree_uid.is_some()
                || app.creating_child_of.is_some()
                || app.creating_with_desc
            {
                app.input_value = text_editor::Content::new();
                app.description_value = text_editor::Content::new();
                if let Some(uid) = app.editing_uid.take() {
                    crate::model::calendar::clear_inline_edit(&uid);
                }
                app.editing_tree_uid = None;
                app.creating_child_of = None;
                app.child_lock_active = false;
                app.creating_with_desc = false;
                app.editor_maximized = false;
                captured_action = true;
            } else if app.yanked_uid.is_some() {
                app.yanked_uid = None;
                app.yank_lock_active = false;
                captured_action = true;
            } else if !app.input_value.text().is_empty() {
                app.input_value = text_editor::Content::new();
                captured_action = true;
            } else if !app.search_value.text().is_empty() {
                app.search_value = text_editor::Content::new();
                needs_refresh = true;
                captured_action = true;
            } else if app.session.focused_task_uid.is_some() {
                app.session.focused_task_uid = None;
                needs_refresh = true;
                captured_action = true;
            } else if !app.session.selected_categories.is_empty() {
                app.session.selected_categories.clear();
                needs_refresh = true;
                captured_action = true;
            } else if !app.session.selected_locations.is_empty() {
                app.session.selected_locations.clear();
                needs_refresh = true;
                captured_action = true;
            }

            if needs_refresh {
                common::refresh_filtered_tasks(app);
            }

            if captured_action || (app.editing_uid.is_none() && app.editing_tree_uid.is_none()) {
                return common::scroll_to_selected_delayed(app, true);
            }

            Task::none()
        }

        Message::MakeChild(target_uid) => {
            if let Some(parent_uid) = app.yanked_uid.clone()
                && let Some(_orig) = app.store.get_task_ref(&target_uid)
            {
                if !app.yank_lock_active {
                    app.yanked_uid = None;
                }
                dispatch_and_maintain_selection(
                    app,
                    AppIntent::MakeChild {
                        uid: target_uid.clone(),
                        parent_uid,
                    },
                    &target_uid,
                );
            }
            Task::none()
        }

        Message::RemoveParent(child_uid) => {
            dispatch_and_maintain_selection(
                app,
                AppIntent::RemoveParent {
                    uid: child_uid.clone(),
                },
                &child_uid,
            );
            Task::none()
        }

        Message::RemoveDependency(uid, blocker_uid) => {
            dispatch_and_maintain_selection(
                app,
                AppIntent::RemoveDependency {
                    uid: uid.clone(),
                    blocker_uid,
                },
                &uid,
            );
            Task::none()
        }

        Message::RemoveRelatedTo(uid, related_uid) => {
            dispatch_and_maintain_selection(
                app,
                AppIntent::RemoveRelatedTo {
                    uid: uid.clone(),
                    related_uid,
                },
                &uid,
            );
            Task::none()
        }

        Message::AddDependency(target_uid) => {
            if let Some(blocker_uid) = app.yanked_uid.clone() {
                if !app.yank_lock_active {
                    app.yanked_uid = None;
                }
                dispatch_and_maintain_selection(
                    app,
                    AppIntent::AddDependency {
                        uid: target_uid.clone(),
                        blocker_uid,
                    },
                    &target_uid,
                );
            }
            Task::none()
        }

        Message::AddRelatedTo(target_uid) => {
            if let Some(related_uid) = app.yanked_uid.clone() {
                if !app.yank_lock_active {
                    app.yanked_uid = None;
                }
                dispatch_and_maintain_selection(
                    app,
                    AppIntent::AddRelatedTo {
                        uid: target_uid.clone(),
                        related_uid,
                    },
                    &target_uid,
                );
            }
            Task::none()
        }

        Message::StartMoveTask(uid) => {
            app.active_context_menu = None; // Hide context menu if open
            app.context_menu_cursor = None;
            if let Some(task) = app.store.get_task_ref(&uid) {
                let has_subtasks = app.store.children_index.contains_key(&uid);
                // Without a valid target (e.g. the task's own calendar is the
                // only enabled one) the modal would be an empty dead end.
                if !app
                    .get_move_targets(&task.calendar_href, has_subtasks)
                    .is_empty()
                {
                    app.moving_task_uid = Some(uid.clone());
                    app.move_target_idx = 0;
                    app.moving_task_is_tree = has_subtasks;
                }
            }
            Task::none()
        }

        Message::ToggleMoveTree(is_tree) => {
            app.moving_task_is_tree = is_tree;
            if let Some(uid) = &app.moving_task_uid
                && let Some(task) = app.store.get_task_ref(uid)
            {
                let targets = app.get_move_targets(&task.calendar_href, is_tree);
                if app.move_target_idx >= targets.len() {
                    app.move_target_idx = targets.len().saturating_sub(1);
                }
            }
            Task::none()
        }

        Message::CancelMoveTask => {
            app.moving_task_uid = None;
            Task::none()
        }

        Message::MigrateLocalTo(source_href, target_href) => {
            if let Some(local_map) = app.store.calendars.get(&source_href) {
                let tasks_to_move: Vec<_> = local_map.values().cloned().collect();

                if tasks_to_move.is_empty() {
                    return Task::none();
                }
                app.loading = true;

                if let Some(client) = &app.client {
                    return Task::perform(
                        crate::gui::async_ops::async_migrate_wrapper(
                            client.clone(),
                            tasks_to_move,
                            target_href,
                        ),
                        |res| Message::MigrationComplete(res.map_err(|e| e.to_string())),
                    );
                } else {
                    app.error_msg = Some(rust_i18n::t!("error_cannot_export_offline").to_string());
                    return release_loading(app);
                }
            }
            Task::none()
        }

        Message::SnoozeCustomInput(val) => {
            app.snooze_custom_input = val;
            Task::none()
        }

        Message::SnoozeCustomSubmit(t_uid, a_uid) => {
            // Parse before dismissing the alarm: on a typo the alarm keeps
            // ringing instead of silently snoozing for a fallback 10 minutes.
            let input = app.snooze_custom_input.trim();
            let default_time = app.core_config.parsed_default_reminder_time();
            let mins = crate::model::parser::parse_snooze_target(input, default_time);
            match mins {
                Some(mins) => {
                    app.ringing_tasks
                        .retain(|(t, a)| !(t.uid == t_uid && a.uid == a_uid));
                    app.snooze_custom_input.clear();
                    handle(app, Message::SnoozeAlarm(t_uid, a_uid, mins))
                }
                None => {
                    app.error_msg = Some(
                        rust_i18n::t!("error_invalid_duration", val = input.to_string())
                            .to_string(),
                    );
                    Task::none()
                }
            }
        }

        Message::CompleteTaskFromAlarm(t_uid, a_uid) => {
            app.ringing_tasks
                .retain(|(t, a)| !(t.uid == t_uid && a.uid == a_uid));

            if let Some(idx) = app.find_task_index_by_uid(&t_uid)
                && let Some(task) = app.get_task_at_index(idx)
                && !task.status.is_done()
            {
                if task.etag == PENDING_REFRESH_ETAG {
                    return Task::none();
                }
                app.maybe_celebrate(&t_uid);
                dispatch_and_select_next_row(
                    app,
                    AppIntent::ToggleTask { uid: t_uid.clone() },
                    t_uid.clone(),
                );
            }
            Task::none()
        }

        Message::CancelTaskFromAlarm(t_uid, a_uid) => {
            app.ringing_tasks
                .retain(|(t, a)| !(t.uid == t_uid && a.uid == a_uid));

            if app.find_task_index_by_uid(&t_uid).is_some() {
                dispatch_and_select_next_row(
                    app,
                    AppIntent::CancelTask { uid: t_uid.clone() },
                    t_uid.clone(),
                );
            }
            Task::none()
        }

        Message::SnoozeAlarm(t_uid, a_uid, mins) => {
            commit_alarm_update(app, &t_uid, |task| task.handle_snooze(&a_uid, mins))
        }

        Message::DismissAlarm(t_uid, a_uid) => {
            commit_alarm_update(app, &t_uid, |task| task.handle_dismiss(&a_uid))
        }

        Message::StartAddSession(uid) => {
            app.adding_session_uid = Some(uid.clone());
            app.editing_session_idx = None;
            app.session_input = iced::widget::text_editor::Content::new();
            app.expanded_tasks.insert(uid.clone());

            common::set_active_focus(app, Focus::AddTaskInput);

            iced::widget::operation::focus(iced::widget::Id::from(format!("session_input_{}", uid)))
        }

        Message::SessionInputChanged(action) => {
            if let iced::widget::text_editor::Action::Edit(iced::widget::text_editor::Edit::Enter) =
                action
            {
                return handle(app, Message::SubmitSession);
            }
            if let iced::widget::text_editor::Action::Edit(
                iced::widget::text_editor::Edit::Insert('\t'),
            ) = action
            {
                return Task::none();
            }
            app.session_input.perform(action);
            Task::none()
        }

        Message::StartEditSession(uid, idx) => {
            app.adding_session_uid = Some(uid.clone());
            app.editing_session_idx = Some(idx);
            app.expanded_tasks.insert(uid.clone());

            if let Some(task) = app.store.get_task_ref(&uid)
                && let Some(session) = task.sessions.get(idx)
            {
                let s_dt = chrono::DateTime::from_timestamp(session.start, 0)
                    .unwrap_or(chrono::DateTime::UNIX_EPOCH)
                    .with_timezone(&chrono::Local);
                let e_dt = chrono::DateTime::from_timestamp(session.end, 0)
                    .unwrap_or(chrono::DateTime::UNIX_EPOCH)
                    .with_timezone(&chrono::Local);
                let prefill = format!(
                    "{} {}-{}",
                    crate::model::calendar::format_ymd(
                        s_dt.date_naive(),
                        crate::model::calendar::calendar_system()
                    ),
                    s_dt.format("%H:%M"),
                    e_dt.format("%H:%M")
                );
                app.session_input = iced::widget::text_editor::Content::with_text(&prefill);
                app.session_input
                    .perform(iced::widget::text_editor::Action::Move(
                        iced::widget::text_editor::Motion::DocumentEnd,
                    ));
            }

            common::set_active_focus(app, Focus::AddTaskInput);
            iced::widget::operation::focus(iced::widget::Id::from(format!("session_input_{}", uid)))
        }

        Message::CancelAddSession => {
            app.adding_session_uid = None;
            app.editing_session_idx = None;
            app.session_input = iced::widget::text_editor::Content::new();
            Task::none()
        }

        Message::SubmitSession => {
            if let Some(uid) = app.adding_session_uid.clone() {
                let input_text = app.session_input.text();

                match crate::model::parser::parse_session_input(&input_text) {
                    Some(session) => {
                        let mut updated: Option<crate::model::Task> = None;
                        if let Some((t_mut, _)) = app.store.get_task_mut(&uid) {
                            if let Some(idx) = app.editing_session_idx {
                                t_mut.remove_session(idx);
                            }

                            t_mut.add_session(session);
                            t_mut.sequence += 1;
                            updated = Some(t_mut.clone());
                        }

                        if let Some(task) = updated {
                            app.adding_session_uid = None;
                            app.editing_session_idx = None;
                            app.session_input = iced::widget::text_editor::Content::new();
                            commit_task_update(app, task);
                        } else {
                            app.error_msg = Some(rust_i18n::t!("error_task_not_found").to_string());
                        }
                    }
                    // Keep the session input open so the user can correct it.
                    None => {
                        app.error_msg = Some(
                            rust_i18n::t!("error_format", msg = "Invalid time format").to_string(),
                        );
                    }
                }
            }
            Task::none()
        }

        Message::DeleteSession(uid, idx) => {
            let mut updated: Option<crate::model::Task> = None;
            if let Some((t_mut, _)) = app.store.get_task_mut(&uid) {
                t_mut.remove_session(idx);
                t_mut.sequence += 1;
                updated = Some(t_mut.clone());
            }
            if let Some(task) = updated {
                commit_task_update(app, task);
            }
            Task::none()
        }

        Message::ToggleShowAllSessions(uid) => {
            app.expanded_tasks.insert(uid.clone());
            if app.show_all_sessions.contains(&uid) {
                app.show_all_sessions.remove(&uid);
            } else {
                app.show_all_sessions.insert(uid);
            }
            Task::none()
        }

        Message::KeyboardAddSession => {
            if let Some(selected_uid) = app.selected_uid.clone() {
                return handle(app, Message::StartAddSession(selected_uid));
            }
            Task::none()
        }

        Message::KeyboardToggleSessions => {
            if let Some(selected_uid) = app.selected_uid.clone() {
                return handle(app, Message::ToggleDetails(selected_uid));
            }
            Task::none()
        }

        _ => Task::none(),
    }
}

fn prefill_child_input(app: &mut GuiApp, parent_uid: &str) {
    let text = app
        .store
        .get_task_ref(parent_uid)
        .map(|parent| parent.initial_child_input())
        .unwrap_or_default();
    app.input_value = text_editor::Content::with_text(&text);
    app.input_value
        .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
}

fn handle_submit(app: &mut GuiApp, keep_editing: bool) -> Task<Message> {
    use crate::gui::update::common::{
        apply_alias_retroactively, refresh_filtered_tasks, save_config,
    };
    use crate::model::{Task as TodoTask, extract_inline_aliases};

    app.input_history.clear();
    app.desc_history.clear();

    let raw_text = app.input_value.text();
    let mut text_to_submit = raw_text.trim().to_string();

    // Resolve `geo:here` against this device's current location before
    // parsing, mirroring Android's UI-level substitution (GPS there, the
    // current-location pointer here). Unknown position: warn and keep the
    // literal text, like Android.
    let position = crate::model::resolve_current_position(
        app.core_config.current_location.as_deref(),
        &app.tag_aliases,
    );
    match crate::model::parser::substitute_here_keyword(&text_to_submit, position) {
        crate::model::parser::HereSubstitution::Resolved(t) => text_to_submit = t,
        crate::model::parser::HereSubstitution::Unresolved => {
            app.info_msg = Some(rust_i18n::t!("could_not_determine_location").to_string());
        }
        crate::model::parser::HereSubstitution::Absent => {}
    }

    if text_to_submit.is_empty() && app.editing_tree_uid.is_none() {
        if !keep_editing {
            app.input_value = text_editor::Content::new();
        }
        return Task::none();
    }

    if text_to_submit.starts_with(':') && !text_to_submit.contains(' ') {
        match text_to_submit.to_lowercase().as_str() {
            ":undo" => {
                app.input_value = text_editor::Content::new();
                return handle(app, Message::Undo);
            }
            ":redo" => {
                app.input_value = text_editor::Content::new();
                return handle(app, Message::Redo);
            }
            ":empty-trash" => {
                app.input_value = text_editor::Content::new();
                let ctrl = app.controller.clone();
                return Task::perform(
                    async move { ctrl.empty_trash().await },
                    Message::EmptyTrashResult,
                );
            }
            ":delete-all" => {
                app.input_value = text_editor::Content::new();
                return Task::done(Message::ConfirmDeleteAllDialog);
            }
            ":login" | ":settings" => {
                app.input_value = text_editor::Content::new();
                return Task::done(Message::OpenSettings);
            }
            _ => {}
        }
    }

    let (clean_input_1, new_goals) = crate::model::parser::extract_inline_goals(&text_to_submit);
    let (clean_input, new_aliases) = extract_inline_aliases(&clean_input_1);

    let mut retroactive_sync_batch = Vec::new();

    let mut config_changed = false;
    if !new_goals.is_empty() {
        let old_config = app.core_config.clone();
        for (key, goal) in new_goals {
            app.core_config.goals.insert(key, goal);
        }
        app.core_config
            .update_sync_timestamp_if_changed(&old_config);
        if app.core_config.settings_updated_at != old_config.settings_updated_at
            && let Some(tx) = &app.bg_tx
        {
            let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::SyncNow);
        }
        config_changed = true;
    }

    if !new_aliases.is_empty() {
        for (key, tags) in new_aliases {
            app.tag_aliases.insert(key.clone(), tags.clone());
            retroactive_sync_batch.extend(apply_alias_retroactively(app, &key, &tags));
        }
        config_changed = true;
    }

    if config_changed {
        save_config(app);
    }

    // A pure alias/goal definition leaves only the key token behind
    // (e.g. `#garden := #balcony, #green` -> `#garden`); skip task
    // creation for it. Mirrors the mobile ALIAS_UPDATED early return.
    let is_alias_only = crate::model::is_pure_alias_remainder(&clean_input, config_changed);

    if is_alias_only && app.editing_uid.is_none() && app.editing_tree_uid.is_none() {
        app.info_msg = Some(rust_i18n::t!("alias_updated").to_string());
        if !keep_editing {
            app.input_value = text_editor::Content::new();
            app.editor_maximized = false;
        }
        refresh_filtered_tasks(app);
        send_retroactive_updates(app, retroactive_sync_batch);
        return Task::none();
    }

    if clean_input.starts_with('#')
        && !clean_input.trim().contains(' ')
        && app.editing_uid.is_none()
        && app.editing_tree_uid.is_none()
    {
        let tag = clean_input.trim().trim_start_matches('#').to_string();
        if !tag.is_empty() && !text_to_submit.contains(":=") {
            let tags =
                crate::model::parser::resolve_selection_aliases(&tag, false, &app.tag_aliases);
            app.sidebar_mode = SidebarMode::Categories;
            app.session.selected_categories.clear();
            for t in tags {
                app.session.selected_categories.push(t);
            }
            if !keep_editing {
                app.input_value = text_editor::Content::new();
            }
            refresh_filtered_tasks(app);

            send_retroactive_updates(app, retroactive_sync_batch);
            return Task::none();
        }
    }
    let is_loc_jump = clean_input.starts_with("@@") || clean_input.starts_with("loc:");
    if is_loc_jump
        && !clean_input.trim().contains(' ')
        && app.editing_uid.is_none()
        && app.editing_tree_uid.is_none()
    {
        let loc = crate::model::parser::strip_quotes(
            clean_input
                .trim_start_matches("@@")
                .trim_start_matches("loc:"),
        );
        if !loc.is_empty() {
            let locs =
                crate::model::parser::resolve_selection_aliases(&loc, true, &app.tag_aliases);
            app.sidebar_mode = SidebarMode::Locations;
            app.session.selected_locations.clear();
            for l in locs {
                app.session.selected_locations.push(l);
            }
            if !keep_editing {
                app.input_value = text_editor::Content::new();
            }
            refresh_filtered_tasks(app);

            send_retroactive_updates(app, retroactive_sync_batch);
            return Task::none();
        }
    }

    let config_time = NaiveTime::parse_from_str(&app.default_reminder_time, "%H:%M").ok();

    let desc_text = app.description_value.text();
    let is_journal = app
        .editing_tree_uid
        .as_ref()
        .or(app.editing_uid.as_ref())
        .and_then(|uid| app.store.get_task_ref(uid))
        .map(|t| t.is_journal)
        .unwrap_or(false);

    if let Some(tree_uid) = app.editing_tree_uid.clone() {
        let sync_options = crate::store::SyncTreeOptions {
            aliases: &app.tag_aliases,
            default_reminder_time: config_time,
            trash_retention_days: app.core_config.trash_retention_days,
            calendars: &app.calendars,
        };
        app.edit_generation = app.edit_generation.wrapping_add(1);
        let (mut actions, warnings, _mints) = match app.store.sync_tree_from_markdown(
            &tree_uid,
            &desc_text,
            &sync_options,
            is_journal,
            true, // tree_view: the buffer is the whole tree
        ) {
            Ok(res) => res,
            Err(e) => {
                app.error_msg = Some(e);
                return Task::none();
            }
        };

        handle_dependency_warnings(app, warnings);

        app.selected_uid = Some(tree_uid.clone());
        if !keep_editing {
            app.input_value = text_editor::Content::new();
            app.description_value = text_editor::Content::new();
            app.editing_tree_uid = None;
            app.editor_maximized = false;
        } else {
            let tree_md = crate::model::extractor::serialize_task_tree(
                &app.store,
                &tree_uid,
                &app.calendars,
                is_journal,
            );
            app.description_value =
                text_editor::Content::with_text(&crate::model::calendar::tag_edit_buffer(tree_md));
        }

        refresh_filtered_tasks(app);

        actions.extend(
            retroactive_sync_batch
                .into_iter()
                .map(crate::journal::Action::Update),
        );
        send_batch(app, actions);

        return Task::none();
    } else if let Some(edit_uid) = app.editing_uid.clone() {
        // Calendar guard: refuse the save when the calendar system changed
        // since this edit session's buffer was rendered.
        if let Err(e) = crate::model::calendar::check_inline_edit(&edit_uid) {
            app.error_msg = Some(e);
            return Task::none();
        }
        if let Some(task_ref) = app.store.get_task_ref(&edit_uid) {
            app.edit_generation = app.edit_generation.wrapping_add(1);
            let old_href = task_ref.calendar_href.clone();
            let mut task = task_ref.clone();
            // Mirror the create branch: a freshly typed, unescaped [[wiki
            // link]] to an existing task becomes a literal link title rather
            // than a plain duplicate of the target name. The pre-filled
            // escaped form (\[[X]]) is left untouched.
            let edit_input = app
                .store
                .escape_pure_wiki_link(&clean_input)
                .unwrap_or_else(|| clean_input.clone());
            task.apply_smart_input(&edit_input, &app.tag_aliases, config_time);

            let warnings = app
                .store
                .resolve_dependencies_scoped(&mut task, &app.visible_calendar_hrefs());
            handle_dependency_warnings(app, warnings);

            if let Some(target) = task.target_collection.take() {
                task.calendar_href =
                    crate::model::resolve_collection(&target, &app.calendars, &old_href);
            }
            let new_href = task.calendar_href.clone();

            task.sequence += 1;
            let task_copy = task.clone();
            app.store.update_or_add_task(task);

            if !keep_editing {
                app.input_value = text_editor::Content::new();
                app.description_value = text_editor::Content::new();
                app.editing_uid = None;
                app.editor_maximized = false;
                crate::model::calendar::clear_inline_edit(&edit_uid);
            } else {
                app.input_value = text_editor::Content::with_text(&clean_input);
                // The buffer just parsed successfully under the active
                // system, so it is known-good under it going forward.
                crate::model::calendar::record_inline_edit(&edit_uid);
            }
            app.selected_uid = Some(task_copy.uid.clone());

            let mut actions = Vec::new();
            if old_href != new_href {
                actions.push(crate::journal::Action::Move(
                    task_copy.clone(),
                    new_href.clone(),
                ));
            }
            actions.push(crate::journal::Action::Update(task_copy.clone()));

            // The description editor holds the serialized subtree minus the
            // root line (see EditTaskStart): reconcile it as a tree so
            // shadow-bound children update in place instead of duplicating,
            // and deleted lines soft-delete.
            let sync_options = crate::store::SyncTreeOptions {
                aliases: &app.tag_aliases,
                default_reminder_time: config_time,
                trash_retention_days: app.core_config.trash_retention_days,
                calendars: &app.calendars,
            };
            match app.store.sync_tree_from_markdown(
                &edit_uid,
                &desc_text,
                &sync_options,
                is_journal,
                false, // tree_view: the description editor is a document view
            ) {
                Ok((tree_actions, warnings, mints)) => {
                    handle_dependency_warnings(app, warnings);
                    actions.extend(tree_actions);
                    if keep_editing && !mints.is_empty() {
                        // Re-tag the lines this sync minted so the next save
                        // matches them by uid; the cursor keeps its position.
                        let cursor_pos = app.description_value.cursor().position;
                        let retagged = crate::model::extractor::inject_uid_tags(&desc_text, &mints);
                        app.description_value = text_editor::Content::with_text(&retagged);
                        app.description_value.move_to(text_editor::Cursor {
                            position: cursor_pos,
                            selection: None,
                        });
                    }
                }
                Err(e) => {
                    app.error_msg = Some(e);
                }
            }

            refresh_filtered_tasks(app);

            actions.extend(
                retroactive_sync_batch
                    .into_iter()
                    .map(crate::journal::Action::Update),
            );
            send_batch(app, actions);

            return Task::none();
        }
    } else if !clean_input.is_empty() {
        // If the input is exactly a [[wiki link]] to an existing task, escape
        // it so the new task stores the link as a literal title (a clickable
        // link in the list) instead of a plain duplicate of the target name.
        let create_input = app
            .store
            .escape_pure_wiki_link(&clean_input)
            .unwrap_or_else(|| clean_input.clone());
        let mut new_task = TodoTask::new(&create_input, &app.tag_aliases, config_time);
        // Extract the description with the new task's semantics: a flat
        // document (a journal page or an is:flat/is:doc task) only turns
        // explicit items into subtasks, while a plain task also turns list
        // items and headings into subtasks.
        let (cleaned_desc, extracted_subtasks) = crate::model::extractor::extract_markdown_tasks(
            &desc_text,
            new_task.is_flat_doc(),
            &mut new_task.inline_media,
        );

        let visible_hrefs = app.visible_calendar_hrefs();
        let warnings = app
            .store
            .resolve_dependencies_scoped(&mut new_task, &visible_hrefs);
        handle_dependency_warnings(app, warnings);

        if new_task.summary.trim().is_empty() && cleaned_desc.is_empty() {
            if !keep_editing {
                app.input_value = text_editor::Content::new();
                app.description_value = text_editor::Content::new();
                app.creating_with_desc = false;
                app.editor_maximized = false;
            }
            return Task::none();
        }

        append_description(&mut new_task.description, &cleaned_desc);
        // Pasted lines may carry the uid tags of unrelated existing tasks:
        // re-mint them so the new tree is a copy, never a hijack.
        let extracted_subtasks = crate::model::extractor::remint_existing_uids(
            &app.store,
            &mut new_task.description,
            extracted_subtasks,
        );
        // A plain task stores prose only: the extracted lines live on as
        // child tasks, not as shadow text in the description. Flat documents
        // (journal pages, is:flat/is:doc tasks) keep their shadows.
        new_task.description = crate::model::extractor::stored_description(
            &new_task.description,
            new_task.is_flat_doc(),
        );

        let parent = if let Some(parent_uid) = &app.creating_child_of {
            app.store.get_task_ref(parent_uid).cloned()
        } else {
            None
        };
        if let Some(parent_ref) = &parent {
            new_task.parent_uid = Some(parent_ref.uid.clone());
            if !app.child_lock_active {
                app.creating_child_of = None;
            }
        }

        let target_href = parent
            .as_ref()
            .map(|p| p.calendar_href.clone())
            .or_else(|| app.active_cal_href.clone())
            .or_else(|| {
                app.calendars
                    .iter()
                    .find(|c| {
                        !app.hidden_calendars.contains(&c.href)
                            && !app.disabled_calendars.contains(&c.href)
                            && !crate::storage::is_system_calendar(&c.href)
                    })
                    .map(|c| c.href.clone())
            })
            .unwrap_or_default();

        if !target_href.is_empty() {
            app.edit_generation = app.edit_generation.wrapping_add(1);
            new_task.calendar_href = target_href.clone();

            if let Some(target) = new_task.target_collection.take() {
                new_task.calendar_href = crate::model::resolve_collection(
                    &target,
                    &app.calendars,
                    &new_task.calendar_href,
                );
            }
            let inherited_href = new_task.calendar_href.clone();

            let parent_uid = new_task.uid.clone();

            let mut resolved_props = std::collections::HashMap::new();
            resolved_props.insert(
                parent_uid.clone(),
                (
                    new_task.categories.clone(),
                    new_task.locations.clone(),
                    new_task.priority,
                ),
            );

            let mut tasks_to_create = vec![new_task];

            for ext in extracted_subtasks {
                let mut sub = TodoTask::new(&ext.raw_text, &app.tag_aliases, config_time);
                sub.uid = ext.uid;

                let p_uid_str = ext.parent_uid.clone().unwrap_or_else(|| parent_uid.clone());
                if let Some((p_cats, p_loc, p_prio)) = resolved_props.get(&p_uid_str) {
                    sub.inherit_properties(p_cats, p_loc, *p_prio);
                }
                resolved_props.insert(
                    sub.uid.clone(),
                    (sub.categories.clone(), sub.locations.clone(), sub.priority),
                );

                let warnings = app
                    .store
                    .resolve_dependencies_scoped(&mut sub, &app.visible_calendar_hrefs());
                handle_dependency_warnings(app, warnings);

                // A plain subtask stores prose only; a flat document
                // (journal sub-page, is:flat/is:doc task) keeps its shadow
                // lines.
                let ext_desc = crate::model::extractor::stored_description(
                    &ext.description,
                    sub.is_flat_doc(),
                );
                append_description(&mut sub.description, &ext_desc);
                sub.inline_media = ext.inline_media.clone();

                sub.apply_extracted_status(ext.status);

                sub.parent_uid = Some(ext.parent_uid.unwrap_or(parent_uid.clone()));
                sub.dependencies.extend(ext.dependencies);
                sub.dependencies.sort();
                sub.dependencies.dedup();

                if let Some(target) = sub.target_collection.take() {
                    sub.calendar_href =
                        crate::model::resolve_collection(&target, &app.calendars, &inherited_href);
                } else {
                    sub.calendar_href = inherited_href.clone();
                }

                if let Some(pc) = ext.percent_complete {
                    sub.percent_complete = Some(pc);
                }
                // Journal components are never serialized with a checkbox, so
                // `ext.is_note` is noise for them; `Task::new` already derived
                // the note state from the explicit `is:note` token.
                if !sub.is_journal {
                    sub.is_note = ext.is_note;
                }

                tasks_to_create.push(sub);
            }

            // Resolve dependencies atomically before mutating store
            let mut all_warnings = Vec::new();
            for t in &mut tasks_to_create {
                all_warnings.extend(
                    app.store
                        .resolve_dependencies_scoped(t, &app.visible_calendar_hrefs()),
                );
            }
            handle_dependency_warnings(app, all_warnings);

            app.task_ids
                .entry(parent_uid.clone())
                .or_insert_with(iced::widget::Id::unique);

            for t in &tasks_to_create {
                app.store.add_task(t.clone());
            }

            app.selected_uid = Some(parent_uid.clone());
            refresh_filtered_tasks(app);

            if keep_editing {
                app.creating_with_desc = false;
                app.editing_uid = Some(parent_uid.clone());
                app.input_value = text_editor::Content::with_text(&clean_input);
                app.description_value = text_editor::Content::with_text(&cleaned_desc);
            } else {
                if app.child_lock_active
                    && let Some(lock_parent_uid) = app.creating_child_of.clone()
                {
                    prefill_child_input(app, &lock_parent_uid);
                } else {
                    app.input_value = text_editor::Content::new();
                }
                app.description_value = text_editor::Content::new();
                app.creating_with_desc = false;
                app.editor_maximized = false;
            }

            let scroll_cmd = common::scroll_to_selected_delayed(app, false);
            let focus_cmd = iced::widget::operation::focus(iced::widget::Id::new("main_input"));

            let mut actions = Vec::new();
            for t in tasks_to_create {
                actions.push(crate::journal::Action::Create(t));
            }

            actions.extend(
                retroactive_sync_batch
                    .into_iter()
                    .map(crate::journal::Action::Update),
            );
            send_batch(app, actions);

            return Task::batch(vec![scroll_cmd, focus_cmd]);
        }
    }

    send_retroactive_updates(app, retroactive_sync_batch);

    Task::none()
}
