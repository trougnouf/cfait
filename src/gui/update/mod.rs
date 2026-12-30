// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./src/gui/update/mod.rs

pub mod common;
pub mod network;
pub mod settings;
pub mod tasks;
pub mod view;

use crate::gui::message::Message;
use crate::gui::state::GuiApp;
use crate::system::{AlarmMessage, SystemEvent};
use iced::Task;

/// Whether an incoming message should dismiss an open context menu: anything
/// except the menu's own messages, its keyboard navigation, and background
/// (non-interaction) messages, which can arrive at any time.
fn closes_context_menu(message: &Message) -> bool {
    !message.is_background()
        && !matches!(
            message,
            Message::OpenContextMenu(..)
                | Message::CloseContextMenu
                // Keyboard navigation of the open menu itself
                | Message::SelectNext
                | Message::SelectPrev
                | Message::SelectFirst
                | Message::SelectLast
                | Message::EnterPressed
        )
}

pub fn update(app: &mut GuiApp, message: Message) -> Task<Message> {
    // Automatically close the context menu on any user interaction. Background
    // messages (timers, sync results, window events, ...) must not dismiss it:
    // at startup and while a refresh is in flight they arrive constantly (the
    // spinner ticks every 150 ms), which used to close the menu as soon as it
    // was opened.
    if app.active_context_menu.is_some() && closes_context_menu(&message) {
        app.active_context_menu = None;
        app.context_menu_cursor = None;
    }

    let task = match message {
        Message::FontLoaded(_) => Task::none(),
        Message::Tick => Task::none(), // Just forces a view redraw
        Message::InitBackgroundWorker(_)
        | Message::BackgroundSyncComplete(_)
        | Message::BackgroundSyncFailed(_)
        | Message::AlarmSyncFetched(_) => network::handle(app, message),

        Message::JournalSaved => {
            crate::gui::update::common::update_journal_state(app);
            Task::none()
        }

        Message::ConfigLoaded(_)
        | Message::ConfigUpdated(_)
        | Message::ObUrlChanged(_)
        | Message::ObLocalUrlChanged(_)
        | Message::ToggleObLocalUrl
        | Message::ObUserChanged(_)
        | Message::ObPassChanged(_)
        | Message::ToggleObPasswordVisibility
        | Message::ObAuthModeChanged(_)
        | Message::ObOidcIssuerChanged(_)
        | Message::ObOidcClientIdChanged(_)
        | Message::OidcSignIn
        | Message::OidcSignOut
        | Message::OidcSignInResult(_)
        | Message::ObDefaultCalChanged(_)
        | Message::SetTlsClientCertPath(_)
        | Message::SetTlsClientKeyPath(_)
        | Message::ObSubmit
        | Message::OpenSettings
        | Message::CancelSettings
        | Message::ObSubmitOffline
        | Message::AliasKeyInput(_)
        | Message::AliasValueInput(_)
        | Message::AddAlias
        | Message::EditAlias(_, _)
        | Message::CancelEditAlias
        | Message::RemoveAlias(_)
        | Message::GoalKeyInput(_)
        | Message::GoalTargetInput(_)
        | Message::GoalTypeChanged(_)
        | Message::GoalAmountChanged(_)
        | Message::GoalUnitChanged(_)
        | Message::AddGoal
        | Message::EditGoal(_, _)
        | Message::CancelEditGoal
        | Message::RemoveGoal(_)
        | Message::ThemeChanged(_)
        | Message::SetDefaultReminderTime(_)
        | Message::DeleteAllCalendarEvents
        | Message::BackfillEventsComplete(_)
        | Message::ExportLocalIcs(_)
        | Message::ExportSaved(_)
        | Message::ImportLocalIcs(_)
        | Message::ImportCompleted(_)
        | Message::IcsFileLoaded(_)
        | Message::IcsImportDialogCalendarSelected(_)
        | Message::IcsImportDialogCancel
        | Message::IcsImportDialogConfirm
        | Message::ConfirmDeleteAllDialog
        | Message::CancelDeleteAll
        | Message::ExecuteDeleteAll
        | Message::AddLocalCalendar
        | Message::DeleteLocalCalendar(_)
        | Message::LocalCalendarNameChanged(_, _)
        | Message::OpenColorPicker(_, _)
        | Message::CancelColorPicker
        | Message::SubmitColorPicker(_)
        | Message::OpenLocationCoords(_)
        | Message::LocationCoordsInput(_)
        | Message::SubmitLocationCoords
        | Message::ClearLocationCoords
        | Message::CancelLocationCoords
        | Message::OpenCurrentLocation(_)
        | Message::CurrentLocationInput(_)
        | Message::SubmitCurrentLocation
        | Message::ClearCurrentLocation
        | Message::CancelCurrentLocation
        | Message::ToggleAdvancedSettings(_)
        | Message::SetLanguage(_)
        | Message::TogglePinnedAction(_, _)
        | Message::SetLogLevel(_)
        | Message::SetFirstDayOfWeek(_)
        | Message::AddRemoteCalendar
        | Message::RemoteCalendarNameChanged(_, _)
        | Message::SubmitRemoteCalendar(_)
        | Message::RemoteCalendarUpdated(_, _)
        | Message::RemoteCalendarCreated(_, _)
        | Message::MoveCalendar(_, _)
        | Message::SetNumericField(_, _)
        | Message::SetStringField(_, _)
        | Message::ToggleField(_, _) => settings::handle(app, message),

        Message::InputChanged(_)
        | Message::DescriptionChanged(_)
        | Message::DescriptionIndent(_)
        | Message::StartCreateWithDescription
        | Message::StartCreateChild(_)
        | Message::SubmitTask
        | Message::SaveTaskKeepEditing
        | Message::SaveAndSwitchEditor
        | Message::ToggleTask(_)
        | Message::EditTaskStart(_)
        | Message::CancelEdit
        | Message::DeleteTask(_)
        | Message::ChangePriority(_, _)
        | Message::CancelTask(_)
        | Message::EndRecurrence(_)
        | Message::YankTask(_)
        | Message::CopyToClipboard(_)
        | Message::CopyVersionToClipboard(_)
        | Message::VersionHoverExited
        | Message::CopyTaskUrl(_)
        | Message::EscapePressed
        | Message::EscCaptured
        | Message::MakeChild(_)
        | Message::RemoveParent(_)
        | Message::RemoveDependency(_, _)
        | Message::RemoveRelatedTo(_, _)
        | Message::AddDependency(_)
        | Message::AddRelatedTo(_)
        | Message::MoveTask(_, _)
        | Message::MigrateLocalTo(_, _)
        | Message::StartTask(_)
        | Message::PauseTask(_)
        | Message::StopTask(_)
        | Message::SnoozeCustomInput(_)
        | Message::SnoozeCustomSubmit(_, _)
        | Message::EditSelectedDescription
        | Message::PromoteSelected
        | Message::DemoteSelected
        | Message::YankSelected
        | Message::KeyboardLinkChild
        | Message::KeyboardCreateChild
        | Message::KeyboardAddDependency
        | Message::KeyboardAddRelation
        | Message::KeyboardDuplicateTask
        | Message::KeyboardDeleteTaskTree
        | Message::KeyboardOpenLocations
        | Message::KeyboardOpenUrl
        | Message::DuplicateTask(_)
        | Message::DeleteTaskTree(_)
        | Message::RestoreTask(_)
        | Message::ToggleActiveSelected
        | Message::StopSelected
        | Message::CancelSelected
        | Message::ChangePrioritySelected(_)
        | Message::CompleteTaskFromAlarm(_, _)
        | Message::CancelTaskFromAlarm(_, _)
        | Message::ToggleDoneGroup(_)
        | Message::ToggleTreeCollapse(_)
        | Message::StartAddSession(_)
        | Message::StartEditSession(_, _)
        | Message::SessionInputChanged(_)
        | Message::SubmitSession
        | Message::CancelAddSession
        | Message::DeleteSession(_, _)
        | Message::ToggleShowAllSessions(_)
        | Message::KeyboardAddSession
        | Message::KeyboardToggleSessions
        | Message::KeyboardToggleTreeCollapse
        | Message::KeyboardToggleDetails
        | Message::StartMoveTask(_)
        | Message::CancelMoveTask
        | Message::ToggleMoveTree(_)
        | Message::TogglePin(_)
        | Message::SetTreeCollapse(_, _)
        | Message::EditTaskTree(_)
        | Message::KeyboardEditTree
        | Message::EmptyTrashResult(_)
        | Message::ToggleTaskShift(_)
        | Message::CompleteTree(_)
        | Message::ShiftSpaceSelected
        | Message::Undo
        | Message::Redo
        | Message::ApplySuggestion(..)
        | Message::ApplySuggestionAt(..) => tasks::handle(app, message),

        Message::FocusInput
        | Message::FocusSearch
        | Message::DismissError
        | Message::DismissInfo(_)
        | Message::ToggleAllCalendars(_)
        | Message::ToggleCalendarVisibility(_, _)
        | Message::IsolateCalendar(_)
        | Message::SidebarModeChanged(_)
        | Message::CategoryToggled(_)
        | Message::LocationToggled(_)
        | Message::ClearAllTags
        | Message::ClearAllLocations
        | Message::ClearAllFilters
        | Message::CategoryMatchModeChanged(_)
        | Message::SetPausedSortBehavior(_)
        | Message::SetSortPreset(_)
        | Message::SetDateFormat(_)
        | Message::SetCalendarSystem(_)
        | Message::ToggleSortStandardByPriorityToggle
        | Message::SelectCalendar(_)
        | Message::ToggleCalendarDisabled(_, _)
        | Message::SearchChanged(_)
        | Message::ApplySearch(_)
        | Message::ClearSearch
        | Message::SetSearchTerm(_)
        | Message::SetMinDuration(_)
        | Message::SetMaxDuration(_)
        | Message::ToggleIncludeUnsetDuration(_)
        | Message::ToggleDetails(_)
        | Message::OpenHelp(_)
        | Message::CloseHelp
        | Message::SwitchHelpTab(_)
        | Message::WindowDragged
        | Message::MinimizeWindow
        | Message::CloseWindow
        | Message::ResizeStart(_)
        | Message::WindowResized(_)
        | Message::WindowMaximized(_)
        | Message::WindowFocused(_)
        | Message::ApplyWindowResize(_)
        | Message::JumpToTag(_)
        | Message::JumpToLocation(_)
        | Message::SelectNext
        | Message::SelectPrev
        | Message::SelectNextPage
        | Message::SelectPrevPage
        | Message::SelectFirst
        | Message::SelectLast
        | Message::EnterPressed
        | Message::DeleteSelected
        | Message::ToggleSelected
        | Message::EditSelected
        | Message::JumpToTask(_)
        | Message::JumpToRandomTask
        | Message::OpenUrl(_)
        | Message::OpenCoordinates(_)
        | Message::OpenLocations(_)
        | Message::FocusTag(_)
        | Message::TagHovered(_)
        | Message::TaskClick(_, _)
        | Message::FocusLocation(_)
        | Message::FocusSelected
        | Message::ClearFocus
        | Message::ToggleHideCompletedToggle
        | Message::CategoryMatchModeToggle
        | Message::ToggleChildLock
        | Message::ToggleYankLock
        | Message::ZoomIn
        | Message::ZoomOut
        | Message::ZoomReset
        | Message::ToggleQuickFilter
        | Message::ToggleSidebar
        | Message::ToggleEditorMaximize
        | Message::ToggleTagCollapse(_)
        | Message::ToggleLocationCollapse(_)
        | Message::MoveSelected
        | Message::CycleFocus(_)
        | Message::ArrowRight
        | Message::ArrowLeft
        | Message::SidebarInteractSpace
        | Message::SidebarInteractEnter
        | Message::OpenWikiLink(_, _)
        | Message::OpenJournalPage(_)
        | Message::CreateJournalPage
        | Message::CreateJournalSubPage(_) => view::handle(app, message),

        Message::Refresh
        | Message::Loaded(_)
        | Message::LocalLoaded(_)
        | Message::RefreshedAll(_)
        | Message::TasksRefreshed(_)
        | Message::ExternalChangeDetected
        | Message::ExternalReloaded(_, _, _)
        | Message::MigrationComplete(_) => network::handle(app, message),

        Message::OpenContextMenu(..)
        | Message::CloseContextMenu
        | Message::TabPressed(_)
        | Message::SelectJournalDate(_)
        | Message::SelectJournalCollection(_)
        | Message::JournalContentChanged(_)
        | Message::JournalIndent(_)
        | Message::FocusJournalEditor
        | Message::JournalDateInputChanged(_)
        | Message::JournalDateInputSubmit
        | Message::JournalTitleInputChanged(_)
        | Message::ApplyJournalTitle(_)
        | Message::ToggleArchivePage(_)
        | Message::SaveJournal(_)
        | Message::SpinnerTick
        | Message::ConfettiTick => view::handle(app, message),

        Message::SnapToSelected { focus } => {
            if let Some(_uid) = &app.selected_uid {
                common::scroll_to_selected(app, focus)
            } else {
                Task::none()
            }
        }

        Message::InitAlarmActor(tx) => {
            app.alarm_tx = Some(tx.clone());
            if !app.tasks.is_empty() {
                // Exclude settings-disabled calendars so the alarm actor
                // never fires for them (issue #121). Calendars merely
                // hidden/untoggled in the collections tab keep their alarms.
                let all = app
                    .store
                    .calendars
                    .iter()
                    .filter(|(href, _)| !app.disabled_calendars.contains(*href))
                    .flat_map(|(_, m)| m.values())
                    .cloned()
                    .collect();
                let _ = tx.try_send(SystemEvent::UpdateTasks(all));
            }
            Task::none()
        }
        Message::AlarmSignalReceived(msg) => {
            let mut triggered = false;
            match &*msg {
                AlarmMessage::Fire(task_uid, alarm_uid) => {
                    if let Some((task, _)) = app.store.get_task_mut(task_uid) {
                        let is_implicit = alarm_uid.starts_with("implicit_");
                        let exists = is_implicit || task.alarms.iter().any(|a| a.uid == *alarm_uid);

                        if exists {
                            let alarm_obj =
                                if let Some(a) = task.alarms.iter().find(|a| a.uid == *alarm_uid) {
                                    (*a).clone() // Safely deref &&Alarm
                                } else {
                                    crate::model::Alarm {
                                        uid: alarm_uid.clone(),
                                        action: "DISPLAY".to_string(),
                                        trigger: crate::model::AlarmTrigger::Relative(0),
                                        description: Some(if alarm_uid.contains("due") {
                                            rust_i18n::t!("alarm_due_now").to_string()
                                        } else {
                                            rust_i18n::t!("alarm_task_starting").to_string()
                                        }),
                                        acknowledged: None,
                                        related_to_uid: None,
                                        relation_type: None,
                                    }
                                };
                            app.ringing_tasks.push((task.clone(), alarm_obj));
                            triggered = true;
                        }
                    }
                }
                AlarmMessage::FocusTask(task_uid) => {
                    return Task::done(Message::JumpToTask(task_uid.clone()));
                }
                AlarmMessage::TriggerSync => {
                    // Just-in-time sync before the alarm fires (SPECS.md):
                    // push queued local changes, then PULL remote state so a
                    // dismissal made on another device can still prune this
                    // alarm before it notifies. The fetch goes through the
                    // ctag fast path, so it costs one small PROPFIND per
                    // calendar when nothing changed remotely.
                    if let Some(tx) = &app.bg_tx {
                        let _ = tx.try_send(crate::gui::async_ops::WorkerCommand::SyncNow);
                    }
                    if !app.loading
                        && let Some(client) = app.client.clone()
                    {
                        app.pending_refresh_generation = app.edit_generation;
                        let cals = app.calendars.clone();
                        return Task::perform(
                            crate::gui::async_ops::async_fetch_all_wrapper(client, cals),
                            |res| Message::AlarmSyncFetched(res.map_err(|e| e.to_string())),
                        );
                    }
                    return Task::none();
                }
            }
            if triggered {
                Task::done(Message::Refresh)
            } else {
                Task::none()
            }
        }
        Message::SnoozeAlarm(t_uid, a_uid, mins) => {
            app.ringing_tasks
                .retain(|(t, a)| !(t.uid == t_uid && a.uid == a_uid));
            tasks::handle(app, Message::SnoozeAlarm(t_uid, a_uid, mins))
        }
        Message::DismissAlarm(t_uid, a_uid) => {
            app.ringing_tasks
                .retain(|(t, a)| !(t.uid == t_uid && a.uid == a_uid));
            tasks::handle(app, Message::DismissAlarm(t_uid, a_uid))
        }
    };

    // Prune ringing tasks that are no longer valid (done, canceled, or alarm acknowledged/snoozed/removed)
    app.ringing_tasks
        .retain(|(t, alarm)| is_ringing_valid(&app.store, &app.default_reminder_time, t, alarm));

    // A background update (e.g. a sync) may have removed the task the context
    // menu acts on; the menu can no longer render, so clear it.
    let menu_task_gone = app
        .active_context_menu
        .as_ref()
        .is_some_and(|(uid, _, _)| app.find_task_index_by_uid(uid).is_none());
    if menu_task_gone {
        app.active_context_menu = None;
        app.context_menu_cursor = None;
    }

    update_placeholders(app);

    task
}

/// Returns true if a ringing (task, alarm) pair should keep being shown: the
/// task still exists, is not done or trashed, and the alarm still matches.
fn is_ringing_valid(
    store: &crate::store::TaskStore,
    default_reminder_time: &str,
    task: &crate::model::Task,
    alarm: &crate::model::Alarm,
) -> bool {
    let Some(store_task) = store.get_task_ref(&task.uid) else {
        return false;
    };
    if store_task.status.is_done() || crate::storage::is_system_calendar(&store_task.calendar_href)
    {
        return false;
    }

    // A done history snapshot covering the task's current stored occurrence
    // means that instance was completed — possibly on another device — even
    // if the local master has not advanced yet (its sync can be masked by a
    // pending local edit). History snapshots sync as new uids, so trust them.
    let default_time = chrono::NaiveTime::parse_from_str(default_reminder_time, "%H:%M")
        .unwrap_or_else(|_| chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap());
    let occurrence_ts = store_task
        .due
        .as_ref()
        .map(|d| d.to_utc_with_default_time(default_time))
        .or_else(|| {
            store_task
                .dtstart
                .as_ref()
                .map(|d| d.to_utc_with_default_time(default_time))
        });
    if let Some(ts) = occurrence_ts
        && store.occurrence_completed_at(&store_task.uid, ts, default_time)
    {
        return false;
    }

    if alarm.uid.starts_with("implicit_") {
        let parts: Vec<&str> = alarm.uid.split('|').collect();
        if parts.len() < 2 {
            return false;
        }
        let type_key_with_colon = parts[0];
        let expected_ts = parts[1];

        let mut current_ts = None;
        if type_key_with_colon == "implicit_due:" {
            // Accept the stored due date or any projected RRULE occurrence: by
            // the time the reminder rings, the projection has already advanced
            // to the next one.
            if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(expected_ts)
                && crate::model::RecurrenceEngine::is_due_moment(
                    store_task,
                    dt.with_timezone(&chrono::Utc),
                    default_time,
                )
            {
                current_ts = Some(expected_ts.to_string());
            }
        } else if type_key_with_colon == "implicit_start:"
            && let Some(start) = &store_task.dtstart
        {
            current_ts = Some(start.to_utc_with_default_time(default_time).to_rfc3339());
        }
        if current_ts.as_deref() != Some(expected_ts) {
            return false;
        }

        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(expected_ts)
            && store_task.has_alarm_at(dt.with_timezone(&chrono::Utc), default_time)
        {
            return false;
        }
    } else {
        let Some(store_alarm) = store_task.alarms.iter().find(|a| a.uid == alarm.uid) else {
            return false; // explicit alarm was removed
        };
        if store_alarm.acknowledged.is_some() || store_alarm.trigger != alarm.trigger {
            return false;
        }
    }
    true
}

/// Recompute the editor and search placeholder strings.
fn update_placeholders(app: &mut GuiApp) {
    if app.editing_uid.is_some() {
        app.current_placeholder = rust_i18n::t!("edit_task_title").to_string();
    } else if app.editing_tree_uid.is_some() {
        app.current_placeholder = "Editing Tree".to_string();
    } else if let Some(parent_uid) = &app.creating_child_of {
        let parent_name = app
            .store
            .get_summary(parent_uid)
            .unwrap_or_else(|| rust_i18n::t!("parent").to_string());
        app.current_placeholder = rust_i18n::t!("new_child_of", name = parent_name).to_string();
    } else {
        let default_str = rust_i18n::t!("default_calendar");
        let target_name: &str = app
            .calendars
            .iter()
            .find(|c| Some(&c.href) == app.active_cal_href.as_ref())
            .map(|c| c.name.as_str())
            .unwrap_or(&default_str);
        app.current_placeholder = format!(
            "{} ({} {} !1 @tomorrow #groceries ~30m)",
            rust_i18n::t!("add_task_to_target", target = target_name),
            rust_i18n::t!("eg"),
            rust_i18n::t!("example_buy_cat_food")
        );
    }

    // Persist search/notes placeholder translations
    app.search_placeholder = rust_i18n::t!("search_placeholder").to_string();
    app.notes_placeholder = rust_i18n::t!("notes_placeholder").to_string();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Task;
    use crate::store::TaskListItem;
    use std::collections::HashMap;

    fn app_with_open_menu() -> GuiApp {
        let mut app = GuiApp::default();
        let task = Task::new("Water the tomatoes", &HashMap::new(), None);
        let uid = task.uid.clone();
        app.tasks.push(TaskListItem::Task(Box::new(task)));
        app.active_context_menu = Some((uid, true, iced::Point::new(10.0, 10.0)));
        app.context_menu_cursor = Some(2);
        app
    }

    #[test]
    fn context_menu_stays_open_across_background_messages() {
        // While the app starts up or a refresh is in flight, these arrive on
        // their own (the spinner ticks every 150 ms while syncing) and must
        // not dismiss an open context menu.
        let background = [
            Message::Refresh,
            Message::SpinnerTick,
            Message::Tick,
            Message::ConfettiTick,
            Message::WindowResized(iced::Size::new(800.0, 600.0)),
            Message::WindowFocused(true),
            Message::BackgroundSyncFailed("sync error".to_string()),
        ];
        for msg in background {
            let mut app = app_with_open_menu();
            let _ = update(&mut app, msg.clone());
            assert!(
                app.active_context_menu.is_some(),
                "context menu was closed by background message {msg:?}"
            );
            assert_eq!(app.context_menu_cursor, Some(2));
        }
    }

    #[test]
    fn context_menu_closes_on_user_interaction() {
        let mut app = app_with_open_menu();
        let _ = update(&mut app, Message::ZoomIn);
        assert!(app.active_context_menu.is_none());
        assert!(app.context_menu_cursor.is_none());
    }

    #[test]
    fn context_menu_keyboard_navigation_keeps_it_open() {
        for msg in [
            Message::SelectNext,
            Message::SelectPrev,
            Message::SelectFirst,
            Message::SelectLast,
        ] {
            let mut app = app_with_open_menu();
            let _ = update(&mut app, msg.clone());
            assert!(
                app.active_context_menu.is_some(),
                "context menu was closed by {msg:?}"
            );
        }
    }

    #[test]
    fn context_menu_cleared_when_its_task_disappears() {
        // A sync may remove the task the menu acts on; the menu can no longer
        // render, so it must be cleared even though the message is background.
        let mut app = app_with_open_menu();
        app.tasks.clear();
        let _ = update(&mut app, Message::SpinnerTick);
        assert!(app.active_context_menu.is_none());
        assert!(app.context_menu_cursor.is_none());
    }
}
