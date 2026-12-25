// SPDX-License-Identifier: GPL-3.0-or-later
//! Tests for export and roundtrip functionality.
use cfait::context::TestContext;
use cfait::model::{Alarm, DateType, Task, TaskStatus};
use cfait::storage::LocalStorage;
use chrono::{Datelike, TimeZone, Utc};
use serial_test::serial;
use std::collections::HashMap;

// ==================== Export Tests ====================

#[test]
#[serial]
fn test_export_single_task() {
    let task = Task::new("Test Task", &HashMap::new(), None);
    let tasks = vec![task];

    let ics = LocalStorage::to_ics_string(&tasks).unwrap();

    assert!(ics.contains("BEGIN:VCALENDAR"));
    assert!(ics.contains("SUMMARY:Test Task"));
    assert_eq!(ics.matches("BEGIN:VTODO").count(), 1);
}

#[test]
#[serial]
fn test_export_multiple_tasks() {
    let task1 = Task::new("Task One", &HashMap::new(), None);
    let task2 = Task::new("Task Two", &HashMap::new(), None);
    let task3 = Task::new("Task Three", &HashMap::new(), None);
    let tasks = vec![task1, task2, task3];

    let ics = LocalStorage::to_ics_string(&tasks).unwrap();

    assert_eq!(ics.matches("BEGIN:VTODO").count(), 3);
    assert!(ics.contains("SUMMARY:Task One"));
}

#[test]
#[serial]
fn test_export_empty_task_list() {
    let tasks: Vec<Task> = vec![];
    let ics = LocalStorage::to_ics_string(&tasks).unwrap();
    assert!(ics.contains("BEGIN:VCALENDAR"));
    assert_eq!(ics.matches("BEGIN:VTODO").count(), 0);
}

#[test]
#[serial]
fn test_export_task_with_due_date() {
    let mut task = Task::new("Task with Due", &HashMap::new(), None);
    task.due = Some(DateType::Specific(
        Utc.with_ymd_and_hms(2026, 3, 15, 14, 30, 0).unwrap(),
    ));
    let tasks = vec![task];
    let ics = LocalStorage::to_ics_string(&tasks).unwrap();
    assert!(ics.contains("DUE:20260315T143000Z"));
}

#[test]
#[serial]
fn test_export_task_with_alarm() {
    let mut task = Task::new("Task with Alarm", &HashMap::new(), None);
    task.due = Some(DateType::Specific(
        Utc.with_ymd_and_hms(2026, 3, 15, 14, 0, 0).unwrap(),
    ));
    task.alarms.push(Alarm::new_relative(15));
    let tasks = vec![task];

    let ics = LocalStorage::to_ics_string(&tasks).unwrap();
    assert!(ics.contains("BEGIN:VALARM"));
    assert!(ics.contains("TRIGGER:-PT15M"));
}

#[test]
#[serial]
fn test_export_task_with_priority() {
    let mut task = Task::new("High Priority Task", &HashMap::new(), None);
    task.priority = 1;
    let tasks = vec![task];
    let ics = LocalStorage::to_ics_string(&tasks).unwrap();
    assert!(ics.contains("PRIORITY:1"));
}

#[test]
#[serial]
fn test_export_completed_task() {
    let mut task = Task::new("Completed Task", &HashMap::new(), None);
    task.status = TaskStatus::Completed;
    task.percent_complete = Some(100);
    let tasks = vec![task];
    let ics = LocalStorage::to_ics_string(&tasks).unwrap();
    assert!(ics.contains("STATUS:COMPLETED"));
}

#[test]
#[serial]
fn test_export_task_with_recurrence() {
    let mut task = Task::new("Weekly Task", &HashMap::new(), None);
    task.rrule = Some("FREQ=WEEKLY;BYDAY=MO,WE,FR".to_string());
    let tasks = vec![task];
    let ics = LocalStorage::to_ics_string(&tasks).unwrap();
    assert!(ics.contains("RRULE:FREQ=WEEKLY;BYDAY=MO,WE,FR"));
}

#[test]
#[serial]
fn test_export_task_with_relative_recurrence() {
    let task = Task::new("Water plants @after 1w", &HashMap::new(), None);
    let tasks = vec![task.clone()];
    let ics = LocalStorage::to_ics_string(&tasks).unwrap();

    assert!(ics.contains("RRULE:FREQ=WEEKLY;INTERVAL=1"));
    assert!(ics.contains("X-CFAIT-RECUR-FROM-COMPLETION:TRUE"));

    // Roundtrip verification
    let parsed = Task::from_ics(&ics, "etag".into(), "href".into(), "cal".into()).unwrap();
    assert!(
        parsed
            .unmapped_properties
            .iter()
            .any(|p| p.key == "X-CFAIT-RECUR-FROM-COMPLETION" && p.value == "TRUE")
    );

    // Display string verification
    let smart = parsed.to_smart_string();
    assert!(smart.contains("@after 1w"));
}

#[test]
fn test_import_folded_alarm_description() {
    // RFC 5545 requires folding lines over 75 octets; a compliant server or
    // client may fold a long alarm DESCRIPTION, which must be reassembled.
    let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//Client//EN\r\nBEGIN:VTODO\r\nUID:folded-alarm-uid\r\nSUMMARY:Water the tomatoes\r\nDTSTAMP:20260924T120000Z\r\nBEGIN:VALARM\r\nUID:alarm-1\r\nACTION:DISPLAY\r\nDESCRIPTION:Water the tomatoes before the long hot afternoon comes and \r\n the soil dries out in the raised bed\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\nEND:VTODO\r\nEND:VCALENDAR";

    let parsed = Task::from_ics(ics, "etag".into(), "href".into(), "cal".into()).unwrap();
    assert_eq!(parsed.alarms.len(), 1);
    assert_eq!(
        parsed.alarms[0].description.as_deref(),
        Some(
            "Water the tomatoes before the long hot afternoon comes and the soil dries out in the raised bed"
        )
    );
}

#[test]
#[serial]
fn test_import_task_with_marker_text_in_description() {
    let ctx = TestContext::new();
    let href = "local://marker-in-desc-test";

    // A description quoting iCalendar syntax must not fragment the component:
    // exactly one task is imported, with its full description intact.
    let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//Client//EN\r\nBEGIN:VTODO\r\nUID:marker-desc-uid\r\nSUMMARY:Document the ics format\r\nDTSTAMP:20260924T120000Z\r\nDESCRIPTION:An ics file starts with BEGIN:VTODO and ends with END:VTODO\r\nEND:VTODO\r\nEND:VCALENDAR";

    let result = LocalStorage::import_from_ics(&ctx, href, ics);
    assert!(result.is_ok());
    assert_eq!(result.unwrap(), 1);

    let imported = LocalStorage::load_for_href(&ctx, href).unwrap();
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].summary, "Document the ics format");
    assert_eq!(
        imported[0].description,
        "An ics file starts with BEGIN:VTODO and ends with END:VTODO"
    );
}

// ==================== VJOURNAL Export/Import Tests ====================

#[test]
#[serial]
fn test_export_journal_task() {
    let mut task = Task::new("Garden journal", &HashMap::new(), None);
    task.is_journal = true;
    let tasks = vec![task];

    let ics = LocalStorage::to_ics_string(&tasks).unwrap();
    assert!(ics.contains("BEGIN:VJOURNAL"));
    assert!(ics.contains("SUMMARY:Garden journal"));
    assert_eq!(ics.matches("BEGIN:VJOURNAL").count(), 1);
    assert_eq!(ics.matches("BEGIN:VTODO").count(), 0);
}

#[test]
#[serial]
fn test_export_mixed_vtodo_and_vjournal() {
    let mut todo = Task::new("Water plants", &HashMap::new(), None);
    todo.is_journal = false;
    let mut journal = Task::new("Garden notes", &HashMap::new(), None);
    journal.is_journal = true;
    let tasks = vec![todo, journal];

    let ics = LocalStorage::to_ics_string(&tasks).unwrap();
    assert_eq!(ics.matches("BEGIN:VTODO").count(), 1);
    assert_eq!(ics.matches("BEGIN:VJOURNAL").count(), 1);
}

#[test]
#[serial]
fn test_import_vjournal() {
    let ctx = TestContext::new();
    let href = "local://vjournal-import-test";

    let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Cfait//Export//EN\r\nBEGIN:VJOURNAL\r\nUID:journal-test-uid\r\nSUMMARY:Reading log\r\nDESCRIPTION:Finished chapter 3\r\nEND:VJOURNAL\r\nEND:VCALENDAR";

    let result = LocalStorage::import_from_ics(&ctx, href, ics);
    assert!(result.is_ok());
    assert_eq!(result.unwrap(), 1);

    let imported = LocalStorage::load_for_href(&ctx, href).unwrap();
    assert_eq!(imported.len(), 1);
    assert!(imported[0].is_journal);
    assert_eq!(imported[0].summary, "Reading log");
}

#[test]
#[serial]
fn test_roundtrip_vjournal() {
    let ctx = TestContext::new();
    let href = "local://vjournal-roundtrip-src";
    let import_href = "local://vjournal-roundtrip-dst";

    let mut original = Task::new("Cooking notes", &HashMap::new(), None);
    original.is_journal = true;
    original.description = "Tried a new risotto recipe".to_string();
    original.due = Some(DateType::AllDay(
        chrono::NaiveDate::from_ymd_opt(2026, 9, 11).unwrap(),
    ));

    LocalStorage::save_for_href(&ctx, href, &[original.clone()]).unwrap();

    let tasks = LocalStorage::load_for_href(&ctx, href).unwrap();
    let ics = LocalStorage::to_ics_string(&tasks).unwrap();
    assert!(ics.contains("BEGIN:VJOURNAL"));

    let result = LocalStorage::import_from_ics(&ctx, import_href, &ics);
    assert!(result.is_ok());

    let imported = &LocalStorage::load_for_href(&ctx, import_href).unwrap()[0];
    assert!(imported.is_journal);
    assert_eq!(imported.summary, original.summary);
    assert_eq!(imported.description, original.description);
}

#[test]
#[serial]
fn test_roundtrip_mixed_vtodo_vjournal() {
    let ctx = TestContext::new();
    let href = "local://mixed-roundtrip-src";
    let import_href = "local://mixed-roundtrip-dst";

    let todo = Task::new("Prune tomato plants", &HashMap::new(), None);
    let mut journal = Task::new("Garden diary", &HashMap::new(), None);
    journal.is_journal = true;
    journal.description = "The tomatoes are ripening nicely".to_string();

    LocalStorage::save_for_href(&ctx, href, &[todo, journal]).unwrap();

    let tasks = LocalStorage::load_for_href(&ctx, href).unwrap();
    assert_eq!(tasks.len(), 2);
    let ics = LocalStorage::to_ics_string(&tasks).unwrap();

    let result = LocalStorage::import_from_ics(&ctx, import_href, &ics);
    assert!(result.is_ok());
    assert_eq!(result.unwrap(), 2);

    let imported = LocalStorage::load_for_href(&ctx, import_href).unwrap();
    assert_eq!(imported.len(), 2);
    let journals: Vec<_> = imported.iter().filter(|t| t.is_journal).collect();
    let todos: Vec<_> = imported.iter().filter(|t| !t.is_journal).collect();
    assert_eq!(journals.len(), 1);
    assert_eq!(todos.len(), 1);
    assert_eq!(journals[0].summary, "Garden diary");
    assert_eq!(todos[0].summary, "Prune tomato plants");
}

#[test]
#[serial]
fn test_roundtrip_simple_task() {
    let ctx = TestContext::new();
    let href = "local://roundtrip-calendar-1";

    // 1. Create task
    let original = Task::new("Roundtrip Task", &HashMap::new(), None);
    LocalStorage::save_for_href(&ctx, href, std::slice::from_ref(&original)).unwrap();

    // 2. Export
    let tasks = LocalStorage::load_for_href(&ctx, href).unwrap();
    let ics = LocalStorage::to_ics_string(&tasks).unwrap();

    // 3. Import to new calendar
    let import_href = "local://roundtrip-import-1";
    let result = LocalStorage::import_from_ics(&ctx, import_href, &ics);
    assert!(result.is_ok());
    assert_eq!(result.unwrap(), 1);

    // 4. Verify
    let imported_tasks = LocalStorage::load_for_href(&ctx, import_href).unwrap();
    assert_eq!(imported_tasks.len(), 1);
    assert_eq!(imported_tasks[0].summary, original.summary);
    assert_eq!(imported_tasks[0].calendar_href, import_href);
}

#[test]
#[serial]
fn test_roundtrip_multiple_tasks() {
    let ctx = TestContext::new();
    let href = "local://roundtrip-calendar-2";

    let task1 = Task::new("First Task", &HashMap::new(), None);
    let task2 = Task::new("Second Task", &HashMap::new(), None);
    let task3 = Task::new("Third Task", &HashMap::new(), None);
    LocalStorage::save_for_href(&ctx, href, &[task1, task2, task3]).unwrap();

    let tasks = LocalStorage::load_for_href(&ctx, href).unwrap();
    assert_eq!(tasks.len(), 3);
    let ics = LocalStorage::to_ics_string(&tasks).unwrap();

    let import_href = "local://roundtrip-import-2";
    let result = LocalStorage::import_from_ics(&ctx, import_href, &ics);
    assert!(result.is_ok());
    assert_eq!(result.unwrap(), 3);

    let imported_tasks = LocalStorage::load_for_href(&ctx, import_href).unwrap();
    assert_eq!(imported_tasks.len(), 3);
}

#[test]
#[serial]
fn test_priority_clamp_export_and_import() {
    let ctx = TestContext::new();

    let mut task = Task::new("Prio Export Task", &HashMap::new(), None);
    task.priority = 15;
    let tasks = vec![task];
    let ics = LocalStorage::to_ics_string(&tasks).unwrap();
    assert!(ics.contains("PRIORITY:9"));

    let ics_in = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Cfait//Export//EN\r\nBEGIN:VTODO\r\nUID:uid-prio\r\nSUMMARY:Prio Import\r\nPRIORITY:15\r\nEND:VTODO\r\nEND:VCALENDAR";
    let import_href = "local://prio-import";
    let res = LocalStorage::import_from_ics(&ctx, import_href, ics_in);
    assert!(res.is_ok());

    let imported = LocalStorage::load_for_href(&ctx, import_href).unwrap();
    assert_eq!(imported[0].priority, 9);
}

#[test]
#[serial]
fn test_roundtrip_task_with_all_fields() {
    let ctx = TestContext::new();
    let href = "local://roundtrip-calendar-3";

    let mut original = Task::new("Complex Task", &HashMap::new(), None);
    original.description = "This is a detailed description".to_string();
    original.priority = 2;
    original.due = Some(DateType::Specific(
        Utc.with_ymd_and_hms(2026, 6, 1, 10, 0, 0).unwrap(),
    ));
    original.alarms.push(Alarm::new_relative(30));
    original.rrule = Some("FREQ=DAILY;COUNT=10".to_string());

    LocalStorage::save_for_href(&ctx, href, &[original.clone()]).unwrap();

    let tasks = LocalStorage::load_for_href(&ctx, href).unwrap();
    let ics = LocalStorage::to_ics_string(&tasks).unwrap();

    let import_href = "local://roundtrip-import-3";
    LocalStorage::import_from_ics(&ctx, import_href, &ics).unwrap();

    let imported = &LocalStorage::load_for_href(&ctx, import_href).unwrap()[0];
    assert_eq!(imported.summary, original.summary);
    assert_eq!(imported.description, original.description);
    assert_eq!(imported.priority, original.priority);
    assert!(imported.due.is_some());
    assert_eq!(imported.rrule, original.rrule);
    assert!(!imported.alarms.is_empty());
}

#[test]
#[serial]
fn test_roundtrip_preserves_completed_status() {
    let ctx = TestContext::new();
    let href = "local://roundtrip-calendar-4";

    let mut original = Task::new("Done Task", &HashMap::new(), None);
    original.status = TaskStatus::Completed;
    original.percent_complete = Some(100);

    LocalStorage::save_for_href(&ctx, href, &[original.clone()]).unwrap();

    let tasks = LocalStorage::load_for_href(&ctx, href).unwrap();
    let ics = LocalStorage::to_ics_string(&tasks).unwrap();

    let import_href = "local://roundtrip-import-4";
    LocalStorage::import_from_ics(&ctx, import_href, &ics).unwrap();

    let imported = &LocalStorage::load_for_href(&ctx, import_href).unwrap()[0];
    assert!(imported.status.is_done());
    assert_eq!(imported.percent_complete, Some(100));
}

#[test]
#[serial]
fn test_roundtrip_allday_date() {
    let ctx = TestContext::new();
    let href = "local://roundtrip-calendar-5";

    let mut original = Task::new("All Day Task", &HashMap::new(), None);
    original.due = Some(DateType::AllDay(
        chrono::NaiveDate::from_ymd_opt(2026, 7, 4).unwrap(),
    ));

    LocalStorage::save_for_href(&ctx, href, &[original.clone()]).unwrap();

    let tasks = LocalStorage::load_for_href(&ctx, href).unwrap();
    let ics = LocalStorage::to_ics_string(&tasks).unwrap();

    assert!(ics.contains("DUE;VALUE=DATE:20260704"));

    let import_href = "local://roundtrip-import-5";
    LocalStorage::import_from_ics(&ctx, import_href, &ics).unwrap();

    let imported = &LocalStorage::load_for_href(&ctx, import_href).unwrap()[0];
    match imported.due {
        Some(DateType::AllDay(date)) => {
            assert_eq!(date.year(), 2026);
            assert_eq!(date.month(), 7);
            assert_eq!(date.day(), 4);
        }
        _ => panic!("Expected AllDay date type"),
    }
}

#[test]
#[serial]
fn test_full_chain_create_export_import() {
    let ctx = TestContext::new();
    let original_href = "local://my-personal-tasks";
    let backup_href = "local://backup-calendar";

    let mut shopping = Task::new("Buy groceries", &HashMap::new(), None);
    shopping.priority = 3;

    let mut meeting = Task::new("Team meeting", &HashMap::new(), None);
    meeting.due = Some(DateType::Specific(
        Utc.with_ymd_and_hms(2026, 2, 20, 15, 0, 0).unwrap(),
    ));
    meeting.alarms.push(Alarm::new_relative(15));

    let mut workout = Task::new("Gym session", &HashMap::new(), None);
    workout.rrule = Some("FREQ=WEEKLY;BYDAY=MO,WE,FR".to_string());

    let all_tasks = vec![shopping, meeting, workout];
    LocalStorage::save_for_href(&ctx, original_href, &all_tasks).unwrap();

    let saved_tasks = LocalStorage::load_for_href(&ctx, original_href).unwrap();
    let exported_ics = LocalStorage::to_ics_string(&saved_tasks).unwrap();

    let import_result = LocalStorage::import_from_ics(&ctx, backup_href, &exported_ics);
    assert!(import_result.is_ok());

    let restored_tasks = LocalStorage::load_for_href(&ctx, backup_href).unwrap();
    assert_eq!(restored_tasks.len(), 3);
}

#[test]
#[serial]
fn test_export_then_merge_import() {
    let ctx = TestContext::new();
    let calendar_a = "local://calendar-a";
    let calendar_b = "local://calendar-b";

    let task_a1 = Task::new("Task A1", &HashMap::new(), None);
    let task_a2 = Task::new("Task A2", &HashMap::new(), None);
    LocalStorage::save_for_href(&ctx, calendar_a, &[task_a1, task_a2]).unwrap();

    let task_b1 = Task::new("Task B1", &HashMap::new(), None);
    LocalStorage::save_for_href(&ctx, calendar_b, &[task_b1]).unwrap();

    let tasks_a = LocalStorage::load_for_href(&ctx, calendar_a).unwrap();
    let ics_a = LocalStorage::to_ics_string(&tasks_a).unwrap();

    LocalStorage::import_from_ics(&ctx, calendar_b, &ics_a).unwrap();

    let tasks_b = LocalStorage::load_for_href(&ctx, calendar_b).unwrap();
    assert_eq!(tasks_b.len(), 3);
}

// ==================== Archived Flag ICS Roundtrip Tests ====================

#[test]
#[serial]
fn test_roundtrip_archived_vjournal_ics() {
    let ctx = TestContext::new();
    let href = "local://archived-vjournal-src";
    let import_href = "local://archived-vjournal-dst";

    let original = Task::new("Old notes is:page is:archived", &HashMap::new(), None);
    assert!(original.is_journal);
    assert!(original.archived);

    LocalStorage::save_for_href(&ctx, href, std::slice::from_ref(&original)).unwrap();
    let tasks = LocalStorage::load_for_href(&ctx, href).unwrap();
    let ics = LocalStorage::to_ics_string(&tasks).unwrap();
    assert!(ics.contains("BEGIN:VJOURNAL"));
    assert!(ics.contains("X-CFAIT-ARCHIVED:TRUE"));

    let result = LocalStorage::import_from_ics(&ctx, import_href, &ics);
    assert!(result.is_ok());

    let imported = &LocalStorage::load_for_href(&ctx, import_href).unwrap()[0];
    assert!(imported.is_journal);
    assert!(!imported.dtstart.is_some());
    assert!(imported.archived);
    assert_eq!(imported.summary, original.summary);
}

#[test]
#[serial]
fn test_vjournal_never_carries_note_kind_ics() {
    let ctx = TestContext::new();
    let href = "local://note-vjournal-src";
    let import_href = "local://note-vjournal-dst";

    // A page whose note flag was force-set (legacy dirty data) serializes
    // without X-CFAIT-KIND: a VJOURNAL is never a note.
    let mut original = Task::new("Garden path ideas is:page", &HashMap::new(), None);
    assert!(original.is_journal && !original.is_note);
    original.is_note = true; // legacy data
    LocalStorage::save_for_href(&ctx, href, std::slice::from_ref(&original)).unwrap();
    let tasks = LocalStorage::load_for_href(&ctx, href).unwrap();
    assert!(!tasks[0].is_note, "VJOURNAL parse must drop the note flag");
    let ics = LocalStorage::to_ics_string(&tasks).unwrap();
    assert!(ics.contains("BEGIN:VJOURNAL"));
    assert!(!ics.contains("X-CFAIT-KIND"));

    // A VJOURNAL carrying a stray X-CFAIT-KIND:NOTE still parses to a
    // non-note page.
    let dirty = ics.replace("BEGIN:VJOURNAL", "BEGIN:VJOURNAL\r\nX-CFAIT-KIND:NOTE");
    let result = LocalStorage::import_from_ics(&ctx, import_href, &dirty);
    assert!(result.is_ok());
    let imported = &LocalStorage::load_for_href(&ctx, import_href).unwrap()[0];
    assert!(imported.is_journal);
    assert!(!imported.is_note);
}

#[test]
#[serial]
fn test_roundtrip_archived_vtodo_ics() {
    let ctx = TestContext::new();
    let href = "local://archived-vtodo-src";
    let import_href = "local://archived-vtodo-dst";

    // The flag is page-focused, but a regular task carrying it must not lose
    // it on a round trip.
    let original = Task::new("Old task is:archived", &HashMap::new(), None);
    assert!(!original.is_journal);
    assert!(original.archived);

    LocalStorage::save_for_href(&ctx, href, std::slice::from_ref(&original)).unwrap();
    let tasks = LocalStorage::load_for_href(&ctx, href).unwrap();
    let ics = LocalStorage::to_ics_string(&tasks).unwrap();
    assert!(ics.contains("BEGIN:VTODO"));
    assert!(ics.contains("X-CFAIT-ARCHIVED:TRUE"));

    let result = LocalStorage::import_from_ics(&ctx, import_href, &ics);
    assert!(result.is_ok());

    let imported = &LocalStorage::load_for_href(&ctx, import_href).unwrap()[0];
    assert!(!imported.is_journal);
    assert!(imported.archived);
}

#[test]
#[serial]
fn test_unarchived_page_omits_ics_property() {
    let mut page = Task::new("Fresh notes is:page", &HashMap::new(), None);
    page.archived = false;
    let ics = LocalStorage::to_ics_string(&[page]).unwrap();
    assert!(!ics.contains("X-CFAIT-ARCHIVED"));
}
