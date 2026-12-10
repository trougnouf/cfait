// SPDX-License-Identifier: GPL-3.0-or-later
//! Tests for store behavior.
use cfait::config::{Config, PausedSortBehavior, SortPreset};
use cfait::context::TestContext;
use cfait::model::{AppIntent, DateType, Task, TaskStatus};
use cfait::store::{FilterOptions, TaskStore};
use chrono::{NaiveDate, NaiveTime, Utc};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

fn make_store() -> TaskStore {
    let ctx = Arc::new(TestContext::new());
    TaskStore::new(ctx)
}

#[test]
fn test_filter_by_tag() {
    let mut store = make_store();

    let mut t1 = Task::new("Work Task #work", &HashMap::new(), None);
    t1.uid = "1".to_string();
    t1.calendar_href = "cal1".to_string();

    let mut t2 = Task::new("Home Task #home", &HashMap::new(), None);
    t2.uid = "2".to_string();
    t2.calendar_href = "cal1".to_string();

    store.add_task(t1);
    store.add_task(t2);

    let mut cats = HashSet::new();
    cats.insert("work".to_string());
    let empty_set = HashSet::new();

    let filter_res = store.filter(FilterOptions {
        active_cal_href: None,
        hidden_calendars: &empty_set,
        calendars: &[],
        selected_categories: &cats,
        selected_locations: &empty_set,
        match_all_categories: false,
        search_term: "",
        hide_completed_global: false,
        hide_fully_completed_tags: false,
        hide_aliases_in_sidebar: false,
        cutoff_date: None,
        min_duration: None,
        max_duration: None,
        include_unset_duration: true,
        urgent_days: 1,
        urgent_prio: 1,
        default_priority: 5,
        start_grace_period_days: 1,
        sort_standard_by_priority: false,
        sort_preset: SortPreset::default(),
        expanded_done_groups: &empty_set,
        expanded_tags: &empty_set,
        expanded_locations: &empty_set,

        max_done_roots: usize::MAX,
        max_done_subtasks: usize::MAX,
        tag_aliases: &HashMap::new(),
        search_collapsed_tasks: &HashSet::new(),
        focused_task_uid: None,
        paused_sort_behavior: PausedSortBehavior::default(),
        sort_tiebreak_recent: false,
        default_reminder_time: NaiveTime::from_hms_opt(8, 0, 0).unwrap(),
    });
    let results = filter_res.items;

    assert_eq!(results.len(), 1);
    if let cfait::store::TaskListItem::Task(task) = &results[0] {
        assert_eq!(task.summary, "Work Task");
    } else {
        panic!("Expected Task variant");
    }
}

#[test]
fn test_filter_hierarchical_tags() {
    let mut store = make_store();

    let mut t1 = Task::new("Backend #dev:backend", &HashMap::new(), None);
    t1.uid = "1".to_string();
    t1.calendar_href = "cal1".to_string();
    store.add_task(t1);

    let mut cats = HashSet::new();
    cats.insert("dev".to_string());
    let empty_set = HashSet::new();

    let filter_res = store.filter(FilterOptions {
        active_cal_href: None,
        hidden_calendars: &empty_set,
        calendars: &[],
        selected_categories: &cats,
        selected_locations: &empty_set,
        match_all_categories: false,
        search_term: "",
        hide_completed_global: false,
        hide_fully_completed_tags: false,
        hide_aliases_in_sidebar: false,
        cutoff_date: None,
        min_duration: None,
        max_duration: None,
        include_unset_duration: true,
        urgent_days: 1,
        urgent_prio: 1,
        default_priority: 5,
        start_grace_period_days: 1,
        sort_standard_by_priority: false,
        sort_preset: SortPreset::default(),
        expanded_done_groups: &empty_set,
        expanded_tags: &empty_set,
        expanded_locations: &empty_set,

        max_done_roots: usize::MAX,
        max_done_subtasks: usize::MAX,
        tag_aliases: &HashMap::new(),
        search_collapsed_tasks: &HashSet::new(),
        focused_task_uid: None,
        paused_sort_behavior: PausedSortBehavior::default(),
        sort_tiebreak_recent: false,
        default_reminder_time: NaiveTime::from_hms_opt(8, 0, 0).unwrap(),
    });
    let results = filter_res.items;

    assert_eq!(results.len(), 1);
    if let cfait::store::TaskListItem::Task(task) = &results[0] {
        assert_eq!(task.summary, "Backend");
    } else {
        panic!("Expected Task variant");
    }
}

/// Tag/location aggregates are rendered as a flat list indented by depth, so a
/// parent key must sort immediately before its descendants. A raw string sort
/// would place "work2" between "work" and "work:project" ('2' < ':'), visually
/// nesting the "work:project" subtag under the "work2" sibling.
#[test]
fn test_tag_aggregates_sort_segment_wise_so_subtags_stay_under_their_parent() {
    let mut store = make_store();

    for (i, tag) in ["work", "work2", "work:project", "work2:x"]
        .iter()
        .enumerate()
    {
        let mut t = Task::new(&format!("Task {i} #{tag}"), &HashMap::new(), None);
        t.uid = format!("{i}");
        t.calendar_href = "cal1".to_string();
        store.add_task(t);
    }

    let empty_set = HashSet::new();
    let mut expanded_tags = HashSet::new();
    expanded_tags.insert("work".to_string());
    expanded_tags.insert("work2".to_string());
    let filter_res = store.filter(FilterOptions {
        active_cal_href: None,
        hidden_calendars: &empty_set,
        calendars: &[],
        selected_categories: &empty_set,
        selected_locations: &empty_set,
        match_all_categories: false,
        search_term: "",
        hide_completed_global: false,
        hide_fully_completed_tags: false,
        hide_aliases_in_sidebar: false,
        cutoff_date: None,
        min_duration: None,
        max_duration: None,
        include_unset_duration: true,
        urgent_days: 1,
        urgent_prio: 1,
        default_priority: 5,
        start_grace_period_days: 1,
        sort_standard_by_priority: false,
        sort_preset: SortPreset::default(),
        expanded_done_groups: &empty_set,
        expanded_tags: &expanded_tags,
        expanded_locations: &empty_set,
        max_done_roots: usize::MAX,
        max_done_subtasks: usize::MAX,
        tag_aliases: &HashMap::new(),
        search_collapsed_tasks: &HashSet::new(),
        focused_task_uid: None,
        paused_sort_behavior: PausedSortBehavior::default(),
        sort_tiebreak_recent: false,
        default_reminder_time: NaiveTime::from_hms_opt(8, 0, 0).unwrap(),
    });

    let order: Vec<(&str, u32, bool)> = filter_res
        .categories
        .iter()
        .map(|c| (c.full_key.as_str(), c.depth, c.has_children))
        .collect();
    assert_eq!(
        order,
        vec![
            ("work", 0, true),
            ("work:project", 1, false),
            ("work2", 0, true),
            ("work2:x", 1, false),
        ]
    );
}

#[test]
fn test_hide_hidden_calendars() {
    let mut store = make_store();

    let mut t1 = Task::new("Cal 1 Task", &HashMap::new(), None);
    t1.uid = "1".to_string();
    t1.calendar_href = "cal1".to_string();

    let mut t2 = Task::new("Cal 2 Task", &HashMap::new(), None);
    t2.uid = "2".to_string();
    t2.calendar_href = "cal2".to_string();

    store.add_task(t1);
    store.add_task(t2);

    let mut hidden = HashSet::new();
    hidden.insert("cal2".to_string());
    let empty_set = HashSet::new();

    let filter_res = store.filter(FilterOptions {
        active_cal_href: None,
        hidden_calendars: &hidden,
        calendars: &[],
        selected_categories: &empty_set,
        selected_locations: &empty_set,
        match_all_categories: false,
        search_term: "",
        hide_completed_global: false,
        hide_fully_completed_tags: false,
        hide_aliases_in_sidebar: false,
        cutoff_date: None,
        min_duration: None,
        max_duration: None,
        include_unset_duration: true,
        urgent_days: 1,
        urgent_prio: 1,
        default_priority: 5,
        start_grace_period_days: 1,
        sort_standard_by_priority: false,
        sort_preset: SortPreset::default(),
        expanded_done_groups: &empty_set,
        expanded_tags: &empty_set,
        expanded_locations: &empty_set,

        max_done_roots: usize::MAX,
        max_done_subtasks: usize::MAX,
        tag_aliases: &HashMap::new(),
        search_collapsed_tasks: &HashSet::new(),
        focused_task_uid: None,
        paused_sort_behavior: PausedSortBehavior::default(),
        sort_tiebreak_recent: false,
        default_reminder_time: NaiveTime::from_hms_opt(8, 0, 0).unwrap(),
    });
    let results = filter_res.items;

    assert_eq!(results.len(), 1);
    if let cfait::store::TaskListItem::Task(task) = &results[0] {
        assert_eq!(task.summary, "Cal 1 Task");
    } else {
        panic!("Expected Task variant");
    }
}

#[test]
fn test_toggle_task_shift_advances_from_today() {
    let mut store = make_store();

    // Create a task that was originally due 10 days ago, recurring weekly.
    let mut t = Task::new("Overdue Weekly", &HashMap::new(), None);
    t.uid = "shift_test".to_string();
    t.calendar_href = "cal1".to_string();

    let now = chrono::Utc::now();
    let ten_days_ago = now - chrono::Duration::days(10);

    t.dtstart = Some(cfait::model::DateType::Specific(ten_days_ago));
    t.due = Some(cfait::model::DateType::Specific(ten_days_ago));
    t.rrule = Some("FREQ=WEEKLY".to_string());
    t.status = TaskStatus::NeedsAction;

    store.add_task(t);

    // Call toggle_task_shift (which simulates pressing Shift+Space in the UI)
    let res = store.toggle_task_shift("shift_test");
    assert!(res.is_some());
    let (history, secondary, _children) = res.unwrap();

    // Primary history should be completed
    assert_eq!(history.status, TaskStatus::Completed);

    // Secondary should be advanced to exactly ONE WEEK from TODAY.
    let advanced = secondary.expect("Expected advanced task");

    let next_due = match advanced.due.unwrap() {
        cfait::model::DateType::Specific(dt) => dt,
        _ => panic!("Expected specific date"),
    };

    let diff = next_due - now;
    assert!(
        diff.num_days() >= 6 && diff.num_days() <= 7,
        "Task should be shifted to next week from today"
    );
}

#[test]
fn test_set_status_cancelled_advances_recurring_task() {
    let mut store = make_store();

    let mut t = Task::new("Daily Task", &HashMap::new(), None);
    t.uid = "recurring-1".to_string();
    t.calendar_href = "cal1".to_string();
    let original_due = chrono::Utc::now() - chrono::Duration::days(1);
    t.due = Some(cfait::model::DateType::Specific(original_due));
    t.rrule = Some("FREQ=DAILY".to_string());
    t.status = TaskStatus::NeedsAction;

    store.add_task(t);

    let updated = store.set_status("recurring-1", TaskStatus::Cancelled, false);
    assert!(updated.is_some());

    let (history, secondary, _children) = updated.unwrap();
    let recycled_task = secondary.expect("Recurring task should recycle into a secondary task");

    // The recycled task should be the next instance, ready for action.
    assert_eq!(recycled_task.status, TaskStatus::NeedsAction);
    // It should have accumulated the EXDATE from the cancellation.
    assert_eq!(recycled_task.exdates.len(), 1);
    assert_eq!(
        recycled_task.exdates[0],
        cfait::model::DateType::Specific(original_due)
    );

    // The history item should be a snapshot of the cancelled occurrence.
    assert_eq!(history.status, TaskStatus::Cancelled);
    assert!(history.rrule.is_none());
}

#[test]
fn test_set_status_cancelled_non_recurring_task() {
    let mut store = make_store();

    let mut t = Task::new("One-time Task", &HashMap::new(), None);
    t.uid = "one-time-1".to_string();
    t.calendar_href = "cal1".to_string();
    t.status = TaskStatus::NeedsAction;

    store.add_task(t);

    let updated = store.set_status("one-time-1", TaskStatus::Cancelled, false);
    assert!(updated.is_some());

    let (task, _secondary, _children) = updated.unwrap();
    assert_eq!(task.status, TaskStatus::Cancelled);
    assert!(task.rrule.is_none());
}

#[test]
fn test_toggle_status_cancelled_back_to_needs_action() {
    let mut store = make_store();

    let mut t = Task::new("Task", &HashMap::new(), None);
    t.uid = "toggle-1".to_string();
    t.calendar_href = "cal1".to_string();
    t.status = TaskStatus::NeedsAction;

    store.add_task(t);

    let updated = store.set_status("toggle-1", TaskStatus::Cancelled, false);
    assert!(updated.is_some());
    // FIX: Check status on the primary task from the tuple
    let (primary, _sec, _children) = updated.unwrap();
    assert_eq!(primary.status, TaskStatus::Cancelled);

    let updated = store.set_status("toggle-1", TaskStatus::Cancelled, false);
    assert!(updated.is_some());
    // FIX: Check status on the primary task from the tuple
    let (primary, _sec, _children) = updated.unwrap();
    assert_eq!(primary.status, TaskStatus::NeedsAction);
}

#[test]
fn test_taskstore_clear_and_remove() {
    let ctx = Arc::new(TestContext::new());
    let mut store = TaskStore::new(ctx);

    let mut task = Task::new("Test", &HashMap::new(), None);
    task.uid = "123".to_string();
    task.calendar_href = "cal1".to_string();
    store.add_task(task);

    assert!(store.has_any_tasks());
    store.remove("cal1");
    assert!(!store.has_any_tasks());

    let mut task2 = Task::new("Test2", &HashMap::new(), None);
    task2.uid = "456".to_string();
    task2.calendar_href = "cal1".to_string();
    store.add_task(task2);

    assert!(store.has_any_tasks());
    store.clear();
    assert!(!store.has_any_tasks());
}

#[test]
fn test_get_descendant_uids() {
    let ctx = Arc::new(TestContext::new());
    let mut store = TaskStore::new(ctx);

    let mut parent = Task::new("Parent", &HashMap::new(), None);
    parent.uid = "p1".to_string();
    store.add_task(parent);

    let mut child = Task::new("Child", &HashMap::new(), None);
    child.uid = "c1".to_string();
    child.parent_uid = Some("p1".to_string());
    store.add_task(child);

    let mut grandchild = Task::new("Grandchild", &HashMap::new(), None);
    grandchild.uid = "g1".to_string();
    grandchild.parent_uid = Some("c1".to_string());
    store.add_task(grandchild);

    let descendants = store.get_descendant_uids("p1");
    assert_eq!(descendants.len(), 2);
    assert!(descendants.contains(&"c1".to_string()));
    assert!(descendants.contains(&"g1".to_string()));
}

#[test]
fn test_task_time_tracking_intents() {
    let ctx = Arc::new(TestContext::new());
    let mut store = TaskStore::new(ctx);
    let config = cfait::config::Config::default();

    let mut task = Task::new("Test", &HashMap::new(), None);
    task.uid = "123".to_string();
    store.add_task(task);

    // Start
    let intent_start = cfait::model::AppIntent::StartTask {
        uid: "123".to_string(),
    };
    store.apply_task_intent(&intent_start, &config);
    let t = store.get_task_ref("123").unwrap();
    assert_eq!(t.status, TaskStatus::InProcess);
    assert!(t.last_started_at.is_some());

    // Pause
    let intent_pause = cfait::model::AppIntent::PauseTask {
        uid: "123".to_string(),
    };
    store.apply_task_intent(&intent_pause, &config);
    let t2 = store.get_task_ref("123").unwrap();
    assert_eq!(t2.status, TaskStatus::NeedsAction);
    assert!(t2.last_started_at.is_none());

    // Start again
    store.apply_task_intent(&intent_start, &config);

    // Stop
    let intent_stop = cfait::model::AppIntent::StopTask {
        uid: "123".to_string(),
    };
    store.apply_task_intent(&intent_stop, &config);
    let t3 = store.get_task_ref("123").unwrap();
    assert_eq!(t3.status, TaskStatus::NeedsAction);
    assert!(t3.last_started_at.is_none());
}

#[test]
fn test_apply_task_intent_comprehensive() {
    let ctx = Arc::new(TestContext::new());
    let mut store = TaskStore::new(ctx);
    let config = cfait::config::Config {
        trash_retention_days: 0,
        ..Default::default()
    };

    let mut t1 = Task::new("T1", &HashMap::new(), None);
    t1.uid = "1".to_string();
    t1.calendar_href = "cal1".to_string();
    store.add_task(t1);

    let mut t2 = Task::new("T2", &HashMap::new(), None);
    t2.uid = "2".to_string();
    t2.calendar_href = "cal1".to_string();
    store.add_task(t2);

    // MakeChild
    store.apply_task_intent(
        &cfait::model::AppIntent::MakeChild {
            uid: "2".to_string(),
            parent_uid: "1".to_string(),
        },
        &config,
    );
    assert_eq!(
        store.get_task_ref("2").unwrap().parent_uid,
        Some("1".to_string())
    );

    // RemoveParent
    store.apply_task_intent(
        &cfait::model::AppIntent::RemoveParent {
            uid: "2".to_string(),
        },
        &config,
    );
    assert_eq!(store.get_task_ref("2").unwrap().parent_uid, None);

    // AddDependency
    store.apply_task_intent(
        &cfait::model::AppIntent::AddDependency {
            uid: "1".to_string(),
            blocker_uid: "2".to_string(),
        },
        &config,
    );
    assert!(
        store
            .get_task_ref("1")
            .unwrap()
            .dependencies
            .contains(&"2".to_string())
    );

    // RemoveDependency
    store.apply_task_intent(
        &cfait::model::AppIntent::RemoveDependency {
            uid: "1".to_string(),
            blocker_uid: "2".to_string(),
        },
        &config,
    );
    assert!(
        !store
            .get_task_ref("1")
            .unwrap()
            .dependencies
            .contains(&"2".to_string())
    );

    // AddRelatedTo
    store.apply_task_intent(
        &cfait::model::AppIntent::AddRelatedTo {
            uid: "1".to_string(),
            related_uid: "2".to_string(),
        },
        &config,
    );
    assert!(
        store
            .get_task_ref("1")
            .unwrap()
            .related_to
            .contains(&"2".to_string())
    );

    // RemoveRelatedTo
    store.apply_task_intent(
        &cfait::model::AppIntent::RemoveRelatedTo {
            uid: "1".to_string(),
            related_uid: "2".to_string(),
        },
        &config,
    );
    assert!(
        !store
            .get_task_ref("1")
            .unwrap()
            .related_to
            .contains(&"2".to_string())
    );

    // ChangePriority
    store.apply_task_intent(
        &cfait::model::AppIntent::ChangePriority {
            uid: "1".to_string(),
            delta: 1,
        },
        &config,
    );

    // Make task 2 a child of task 1 again so ToggleTreeCollapse works
    store.apply_task_intent(
        &cfait::model::AppIntent::MakeChild {
            uid: "2".to_string(),
            parent_uid: "1".to_string(),
        },
        &config,
    );

    // ToggleTreeCollapse (only works on parent tasks)
    store.apply_task_intent(
        &cfait::model::AppIntent::ToggleTreeCollapse {
            uid: "1".to_string(),
        },
        &config,
    );
    assert!(store.get_task_ref("1").unwrap().collapsed);

    // MoveTask
    store.apply_task_intent(
        &cfait::model::AppIntent::MoveTask {
            uid: "1".to_string(),
            target_href: "cal2".to_string(),
        },
        &config,
    );
    assert_eq!(store.get_task_ref("1").unwrap().calendar_href, "cal2");

    // CancelTask
    store.apply_task_intent(
        &cfait::model::AppIntent::CancelTask {
            uid: "2".to_string(),
        },
        &config,
    );
    assert_eq!(
        store.get_task_ref("2").unwrap().status,
        TaskStatus::Cancelled
    );

    // DuplicateTaskTree
    store.apply_task_intent(
        &cfait::model::AppIntent::DuplicateTaskTree {
            uid: "1".to_string(),
        },
        &config,
    );

    // DeleteTask
    store.apply_task_intent(
        &cfait::model::AppIntent::DeleteTask {
            uid: "1".to_string(),
        },
        &config,
    );
    assert!(store.get_task_ref("1").is_none());

    // DeleteTaskTree
    let mut t3 = Task::new("T3", &HashMap::new(), None);
    t3.uid = "3".to_string();
    store.add_task(t3);
    store.apply_task_intent(
        &cfait::model::AppIntent::DeleteTaskTree {
            uid: "3".to_string(),
        },
        &config,
    );
    assert!(store.get_task_ref("3").is_none());
}

#[test]
fn test_delete_task_tree_removes_descendants() {
    let mut store = make_store();
    let config = cfait::config::Config {
        trash_retention_days: 0,
        ..Default::default()
    };

    let mut parent = Task::new("Parent", &HashMap::new(), None);
    parent.uid = "parent".to_string();
    parent.calendar_href = "cal1".to_string();

    let mut child = Task::new("Child", &HashMap::new(), None);
    child.uid = "child".to_string();
    child.calendar_href = "cal1".to_string();
    child.parent_uid = Some("parent".to_string());

    let mut grandchild = Task::new("Grandchild", &HashMap::new(), None);
    grandchild.uid = "grandchild".to_string();
    grandchild.calendar_href = "cal1".to_string();
    grandchild.parent_uid = Some("child".to_string());

    store.add_task(parent);
    store.add_task(child);
    store.add_task(grandchild);

    assert!(store.children_index.contains_key("parent"));
    assert!(store.children_index.contains_key("child"));

    store.apply_task_intent(
        &cfait::model::AppIntent::DeleteTaskTree {
            uid: "parent".to_string(),
        },
        &config,
    );

    assert!(store.get_task_ref("parent").is_none());
    assert!(store.get_task_ref("child").is_none());
    assert!(store.get_task_ref("grandchild").is_none());
}

#[test]
fn test_extract_markdown_tasks_full() {
    let input = "Root description.\n\n- [ ] Subtask 1\n  Details for subtask 1\n* [x] Subtask 2\n1. [ ] Numbered 1\n2. [ ] Numbered 2\n";
    let (root_desc, tasks) =
        cfait::model::extract_markdown_tasks(input, false, &mut std::collections::HashMap::new());

    assert_eq!(root_desc.lines().next().unwrap(), "Root description.");
    assert_eq!(tasks.len(), 4);

    // Each extracted task leaves a shadow line in the parent description,
    // pinning where it renders back.
    for (i, t) in tasks.iter().enumerate() {
        assert!(
            root_desc
                .lines()
                .any(|l| l.contains(&format!("<!-- uid:{} -->", t.uid))),
            "shadow line for extracted task {i} missing: {root_desc}"
        );
    }

    assert_eq!(tasks[0].raw_text, "Subtask 1");
    assert_eq!(tasks[0].status, cfait::model::TaskStatus::NeedsAction);
    assert_eq!(tasks[0].description, "Details for subtask 1");

    assert_eq!(tasks[1].raw_text, "Subtask 2");
    assert_eq!(tasks[1].status, cfait::model::TaskStatus::Completed);
    assert_eq!(tasks[1].description, "");

    assert_eq!(tasks[2].raw_text, "Numbered 1");
    assert_eq!(tasks[3].raw_text, "Numbered 2");

    assert_eq!(tasks[3].dependencies.len(), 1);
}

#[test]
fn test_extract_numbered_chains_reset_block_on_number_decrease() {
    // Two independent chains (B depends on A, D depends on C) serialized back to
    // back must not be merged into one block: D must not inherit a dependency on A.
    let input = "1. [ ] A\n2. [ ] B\n1. [ ] C\n2. [ ] D\n";
    let (_, tasks) =
        cfait::model::extract_markdown_tasks(input, false, &mut std::collections::HashMap::new());
    assert_eq!(tasks.len(), 4);

    let deps_of = |text: &str| -> Vec<String> {
        tasks
            .iter()
            .find(|t| t.raw_text == text)
            .map(|t| t.dependencies.clone())
            .unwrap_or_default()
    };

    assert!(deps_of("A").is_empty());
    assert_eq!(deps_of("B").len(), 1);
    assert!(!deps_of("B").contains(&tasks[2].uid)); // B must not depend on C
    assert!(deps_of("C").is_empty());
    assert_eq!(deps_of("D").len(), 1);
    assert!(deps_of("D").contains(&tasks[2].uid)); // D depends on C
    assert!(!deps_of("D").contains(&tasks[0].uid)); // D must not depend on A
}

#[test]
fn test_extract_numbered_parallel_siblings_share_block() {
    // B and C both depend on A: the serializer keeps them at the same number,
    // so they must stay in one block and both resolve to A.
    let input = "1. [ ] A\n2. [ ] B\n2. [ ] C\n";
    let (_, tasks) =
        cfait::model::extract_markdown_tasks(input, false, &mut std::collections::HashMap::new());
    assert_eq!(tasks.len(), 3);

    assert_eq!(tasks[1].dependencies, vec![tasks[0].uid.clone()]);
    assert_eq!(tasks[2].dependencies, vec![tasks[0].uid.clone()]);
}

#[test]
fn test_extract_numbered_dependent_resolves_to_last_parallel_sibling() {
    // B and C share a number (parallel siblings in the serializer's output).
    // D, which follows C, must pick up only C as its numbered dependency —
    // pulling in B as well would corrupt the tree on round-trip.
    let input = "1. [ ] B\n1. [ ] C\n2. [ ] D\n";
    let (_, tasks) =
        cfait::model::extract_markdown_tasks(input, false, &mut std::collections::HashMap::new());
    assert_eq!(tasks.len(), 3);
    assert!(tasks[0].dependencies.is_empty());
    assert!(tasks[1].dependencies.is_empty());
    assert_eq!(tasks[2].dependencies, vec![tasks[1].uid.clone()]);
}

#[test]
fn test_extract_numbered_sequential_chain() {
    let input = "1. [ ] A\n2. [ ] B\n3. [ ] C\n";
    let (_, tasks) =
        cfait::model::extract_markdown_tasks(input, false, &mut std::collections::HashMap::new());
    assert_eq!(tasks.len(), 3);

    assert!(tasks[0].dependencies.is_empty());
    assert_eq!(tasks[1].dependencies, vec![tasks[0].uid.clone()]);
    assert_eq!(tasks[2].dependencies, vec![tasks[1].uid.clone()]);
}

#[test]
fn test_task_display_logic() {
    let mut task = Task::new("Test", &HashMap::new(), None);

    assert_eq!(task.checkbox_symbol(), "[ ]");
    assert!(!task.is_paused());
    assert_eq!(task.format_duration_short(None), "");

    task.status = TaskStatus::InProcess;
    assert_eq!(task.checkbox_symbol(), "[▶]");

    task.status = TaskStatus::Completed;
    assert_eq!(task.checkbox_symbol(), "[✔]");

    task.status = TaskStatus::Cancelled;
    assert_eq!(task.checkbox_symbol(), "[✘]");

    task.status = TaskStatus::NeedsAction;
    task.time_spent_seconds = 3600;
    assert!(task.is_paused());
    assert_eq!(task.checkbox_symbol(), "[‖]");
    assert!(task.format_duration_short(None).contains("1h"));
}

#[test]
fn test_color_utils_hex_parsing() {
    let floats = cfait::color_utils::parse_hex_to_floats("#FF0000").unwrap();
    assert_eq!(floats, (1.0, 0.0, 0.0));

    let u8s = cfait::color_utils::parse_hex_to_u8("00FF00").unwrap();
    assert_eq!(u8s, (0, 255, 0));

    assert!(cfait::color_utils::parse_hex_to_floats("invalid").is_none());

    let color = cfait::color_utils::generate_tag_color("test_tag", true);
    assert!(color.0 >= 0.0 && color.0 <= 1.0);
    assert!(color.1 >= 0.0 && color.1 <= 1.0);
    assert!(color.2 >= 0.0 && color.2 <= 1.0);

    let _dark = cfait::color_utils::is_dark(color.0, color.1, color.2);
}

#[test]
fn test_session_state_intents() {
    let mut session = cfait::model::SessionState::default();

    session.apply_session_intent(&cfait::model::AppIntent::SetSearchTerm {
        term: "test".to_string(),
    });
    assert_eq!(session.search_term, "test");

    session.apply_session_intent(&cfait::model::AppIntent::ToggleTagFilter {
        tag: "work".to_string(),
    });
    assert!(session.selected_categories.contains(&"work".to_string()));

    session.apply_session_intent(&cfait::model::AppIntent::ToggleTagFilter {
        tag: "work".to_string(),
    });
    assert!(!session.selected_categories.contains(&"work".to_string()));

    session.apply_session_intent(&cfait::model::AppIntent::ToggleLocationFilter {
        location: "home".to_string(),
    });
    assert!(session.selected_locations.contains(&"home".to_string()));

    session.apply_session_intent(&cfait::model::AppIntent::ToggleMatchAllCategories);
    assert!(session.match_all_categories);

    session.apply_session_intent(&cfait::model::AppIntent::ClearFilters);
    assert!(session.search_term.is_empty());
    assert!(session.selected_categories.is_empty());
    assert!(session.selected_locations.is_empty());

    session.apply_session_intent(&cfait::model::AppIntent::ToggleDoneGroup {
        key: "group".to_string(),
    });
    assert!(session.expanded_done_groups.contains(&"group".to_string()));
}

#[test]
fn test_alarm_index_empty_and_default() {
    let ctx = Arc::new(TestContext::new());
    let idx = cfait::alarm_index::AlarmIndex::load(ctx.as_ref());
    assert!(idx.is_empty());
    assert_eq!(idx.len(), 0);

    let next = idx.get_next_alarm_timestamp();
    assert!(next.is_none());

    idx.save(ctx.as_ref()).unwrap();

    let idx2 = cfait::alarm_index::AlarmIndex::load(ctx.as_ref());
    assert!(idx2.is_empty());
}

#[test]
fn test_config_errors_and_save() {
    let ctx = Arc::new(TestContext::new());

    let err = cfait::config::Config::load(ctx.as_ref()).unwrap_err();
    assert!(cfait::config::Config::is_missing_config_error(&err));

    let config = cfait::config::Config {
        url: "http://example.com".to_string(),
        ..Default::default()
    };

    config.save_with_credentials(ctx.as_ref()).unwrap();

    let loaded = cfait::config::Config::load(ctx.as_ref()).unwrap();
    assert_eq!(loaded.url, "http://example.com");

    let loaded_cred = cfait::config::Config::load_with_credentials(ctx.as_ref()).unwrap();
    assert_eq!(loaded_cred.url, "http://example.com");

    assert_eq!(
        cfait::config::LogLevel::Debug.to_level_filter(),
        log::LevelFilter::Debug
    );

    assert!(!cfait::config::TaskAction::OpenUrl.label().is_empty());
}

#[test]
fn test_system_logging_and_keyring() {
    let ctx = Arc::new(TestContext::new());

    cfait::system::init_logging(
        ctx.as_ref(),
        false,
        Some(cfait::config::LogLevel::Debug.to_level_filter()),
    );
    cfait::system::set_log_level(log::LevelFilter::Trace);

    cfait::system::init_keyring();
}

#[tokio::test]
async fn test_companion_events_batching() {
    let ctx = Arc::new(TestContext::new());
    let mut server = mockito::Server::new_async().await;
    let url = server.url();

    let client = cfait::client::RustyClient::new(ctx.clone(), &url, "u", "p", true, None).unwrap();

    let mut task1 = Task::new("T1", &HashMap::new(), None);
    task1.uid = "t1".to_string();
    task1.calendar_href = format!("{}/cal/", url);
    task1.href = format!("{}/cal/t1.ics", url);

    // First call to delete_all_companion_events should find no events
    let _mock_report_empty = server
        .mock("REPORT", "/cal/")
        .with_status(207)
        .with_body(r#"<d:multistatus xmlns:d="DAV:"></d:multistatus>"#)
        .create_async()
        .await;

    let count = client
        .delete_all_companion_events(&task1.calendar_href)
        .await
        .unwrap();
    assert_eq!(count, 0);

    // Second call to sync_multiple_companion_events should find 3 legacy events
    let _mock_report_legacy = server
        .mock("REPORT", "/cal/")
        .with_status(207)
        .with_body(r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/cal/evt-t1-reminder.ics</d:href><d:propstat><d:prop><d:getetag>"abc123"</d:getetag></d:prop></d:propstat></d:response><d:response><d:href>/cal/evt-t1-deadline.ics</d:href><d:propstat><d:prop><d:getetag>"abc123"</d:getetag></d:prop></d:propstat></d:response><d:response><d:href>/cal/evt-t1-session.ics</d:href><d:propstat><d:prop><d:getetag>"abc123"</d:getetag></d:prop></d:propstat></d:response></d:multistatus>"#)
        .create_async()
        .await;

    let count = client
        .sync_multiple_companion_events(&[task1], true, false)
        .await
        .unwrap();
    assert_eq!(count, 3); // 3 deletion futures for legacy suffixes
}

#[test]
fn test_undo_delete_tree_preserves_referencing_task() {
    let mut store = make_store();
    let config = cfait::config::Config {
        trash_retention_days: 14,
        ..Default::default()
    };

    // "Peel the potatoes" depends on "Water the tomatoes"; deleting the
    // latter must not eat the former when the delete is undone.
    let mut blocked = Task::new("Water the tomatoes", &HashMap::new(), None);
    blocked.uid = "blocked".to_string();
    blocked.calendar_href = "cal1".to_string();

    let mut blocker = Task::new("Peel the potatoes", &HashMap::new(), None);
    blocker.uid = "blocker".to_string();
    blocker.calendar_href = "cal1".to_string();
    blocker.dependencies = vec!["blocked".to_string()];

    store.add_task(blocked);
    store.add_task(blocker);

    let (_forward, reverse, _desc, _primary) = store.apply_task_intent(
        &cfait::model::AppIntent::DeleteTaskTree {
            uid: "blocked".to_string(),
        },
        &config,
    );

    assert!(
        store.get_task_ref("blocked").is_some(),
        "blocked should be in trash"
    );
    assert!(
        store.get_task_ref("blocker").is_some(),
        "blocker should still exist"
    );
    assert!(
        store
            .get_task_ref("blocker")
            .unwrap()
            .dependencies
            .is_empty(),
        "blocker's dependency should be cleaned up"
    );

    store.apply_actions(&reverse);

    assert!(
        store.get_task_ref("blocked").is_some(),
        "blocked should be restored"
    );
    assert!(
        store.get_task_ref("blocker").is_some(),
        "blocker was never deleted and must survive the undo"
    );
    assert_eq!(
        store.get_task_ref("blocker").unwrap().dependencies,
        vec!["blocked".to_string()],
        "blocker's dependency should be restored by undo"
    );
}

#[test]
fn test_undo_delete_tasks_batch_preserves_referencing_tasks() {
    let mut store = make_store();
    let config = cfait::config::Config {
        trash_retention_days: 14,
        ..Default::default()
    };

    let mut a = Task::new("Water the tomatoes", &HashMap::new(), None);
    a.uid = "a".to_string();
    a.calendar_href = "cal1".to_string();

    let mut c = Task::new("Sketch the greenhouse", &HashMap::new(), None);
    c.uid = "c".to_string();
    c.calendar_href = "cal1".to_string();

    // "Plan the herb bed" depends on a and is related to c; deleting a and c
    // in one batch must not eat it when the delete is undone.
    let mut b = Task::new("Plan the herb bed", &HashMap::new(), None);
    b.uid = "b".to_string();
    b.calendar_href = "cal1".to_string();
    b.dependencies = vec!["a".to_string()];
    b.related_to = vec!["c".to_string()];

    store.add_task(a);
    store.add_task(c);
    store.add_task(b);

    let (_forward, reverse, _desc, _primary) = store.apply_task_intent(
        &cfait::model::AppIntent::DeleteTasks {
            uids: vec!["a".to_string(), "c".to_string()],
        },
        &config,
    );

    assert!(store.get_task_ref("a").is_some(), "a should be in trash");
    assert!(store.get_task_ref("c").is_some(), "c should be in trash");
    assert!(store.get_task_ref("b").is_some(), "b should still exist");

    store.apply_actions(&reverse);

    assert!(store.get_task_ref("a").is_some(), "a should be restored");
    assert!(store.get_task_ref("c").is_some(), "c should be restored");
    assert!(
        store.get_task_ref("b").is_some(),
        "b was never deleted and must survive the undo"
    );
    assert_eq!(
        store.get_task_ref("b").unwrap().dependencies,
        vec!["a".to_string()],
        "b's dependency should be restored"
    );
    assert_eq!(
        store.get_task_ref("b").unwrap().related_to,
        vec!["c".to_string()],
        "b's relation should be restored"
    );
}

#[test]
fn test_insert_many_matches_sequential_inserts() {
    // Two calendars with related tasks. `insert_many` must produce the exact
    // same store state (including all relation indices) as calling `insert`
    // once per calendar.
    let mut t1 = Task::new("Water the tomatoes", &HashMap::new(), None);
    t1.uid = "t1".to_string();
    t1.calendar_href = "cal1".to_string();

    let mut t2 = Task::new("Deadhead the roses", &HashMap::new(), None);
    t2.uid = "t2".to_string();
    t2.calendar_href = "cal1".to_string();
    t2.parent_uid = Some("t1".to_string());

    let mut t3 = Task::new("Bake sourdough", &HashMap::new(), None);
    t3.uid = "t3".to_string();
    t3.calendar_href = "cal2".to_string();
    t3.dependencies = vec!["t1".to_string()];
    t3.related_to = vec!["t2".to_string()];

    let mut a = make_store();
    a.insert("cal1".to_string(), vec![t1.clone(), t2.clone()]);
    a.insert("cal2".to_string(), vec![t3.clone()]);

    let mut b = make_store();
    b.insert_many(vec![
        ("cal1".to_string(), vec![t1.clone(), t2.clone()]),
        ("cal2".to_string(), vec![t3.clone()]),
    ]);

    assert_eq!(a.calendars, b.calendars);
    assert_eq!(a.index, b.index);
    assert_eq!(a.related_from_index, b.related_from_index);
    assert_eq!(a.blocking_index, b.blocking_index);
    assert_eq!(a.children_index, b.children_index);
}

#[test]
fn test_insert_many_empty_is_noop() {
    let mut store = make_store();
    let mut t1 = Task::new("Read a chapter", &HashMap::new(), None);
    t1.uid = "t1".to_string();
    t1.calendar_href = "cal1".to_string();
    store.insert("cal1".to_string(), vec![t1.clone()]);

    store.insert_many(vec![]);

    assert!(store.get_task_ref("t1").is_some());
    assert_eq!(store.calendars.len(), 1);
}

#[test]
fn test_undo_start_task_preserves_ancestors() {
    let mut store = make_store();
    let config = cfait::config::Config::default();

    // A two-level tree: grandparent -> parent -> child.
    let mut gp = Task::new("Water the roses", &HashMap::new(), None);
    gp.uid = "gp".to_string();
    gp.calendar_href = "cal1".to_string();
    store.add_task(gp);

    let mut p = Task::new("Prune the hedges", &HashMap::new(), None);
    p.uid = "p".to_string();
    p.calendar_href = "cal1".to_string();
    p.parent_uid = Some("gp".to_string());
    store.add_task(p);

    let mut c = Task::new("Weed the bed", &HashMap::new(), None);
    c.uid = "c".to_string();
    c.calendar_href = "cal1".to_string();
    c.parent_uid = Some("p".to_string());
    store.add_task(c);

    // Starting the timer on the leaf propagates InProcess up the ancestor chain.
    let (_, reverse, _, _) = store.apply_task_intent(
        &cfait::model::AppIntent::StartTask {
            uid: "c".to_string(),
        },
        &config,
    );
    assert_eq!(
        store.get_task_ref("c").unwrap().status,
        TaskStatus::InProcess
    );
    assert_eq!(
        store.get_task_ref("p").unwrap().status,
        TaskStatus::InProcess
    );
    assert_eq!(
        store.get_task_ref("gp").unwrap().status,
        TaskStatus::InProcess
    );

    // Undo must restore all three, not hard-delete the ancestors.
    store.apply_actions(&reverse);
    assert_eq!(
        store.get_task_ref("c").unwrap().status,
        TaskStatus::NeedsAction
    );
    assert!(store.get_task_ref("c").unwrap().last_started_at.is_none());
    assert!(
        store.get_task_ref("p").is_some(),
        "parent must survive undo"
    );
    assert_eq!(
        store.get_task_ref("p").unwrap().status,
        TaskStatus::NeedsAction
    );
    assert!(
        store.get_task_ref("gp").is_some(),
        "grandparent must survive undo"
    );
    assert_eq!(
        store.get_task_ref("gp").unwrap().status,
        TaskStatus::NeedsAction
    );
}

#[test]
fn test_undo_delete_task_preserves_children() {
    let mut store = make_store();
    // retention 0 => hard delete, no trash copy, so the reverse path is exercised
    let config = cfait::config::Config {
        trash_retention_days: 0,
        ..Default::default()
    };

    let mut p = Task::new("Plan the garden", &HashMap::new(), None);
    p.uid = "p".to_string();
    p.calendar_href = "cal1".to_string();
    store.add_task(p);

    let mut c1 = Task::new("Sow the carrots", &HashMap::new(), None);
    c1.uid = "c1".to_string();
    c1.calendar_href = "cal1".to_string();
    c1.parent_uid = Some("p".to_string());
    store.add_task(c1);

    let mut c2 = Task::new("Sow the beans", &HashMap::new(), None);
    c2.uid = "c2".to_string();
    c2.calendar_href = "cal1".to_string();
    c2.parent_uid = Some("p".to_string());
    store.add_task(c2);

    // Deleting the parent promotes its children to the root.
    let (_, reverse, _, _) = store.apply_task_intent(
        &cfait::model::AppIntent::DeleteTask {
            uid: "p".to_string(),
        },
        &config,
    );
    assert!(
        store.get_task_ref("p").is_none(),
        "parent should be deleted"
    );
    assert_eq!(
        store.get_task_ref("c1").unwrap().parent_uid,
        None,
        "c1 should be promoted to root"
    );
    assert_eq!(
        store.get_task_ref("c2").unwrap().parent_uid,
        None,
        "c2 should be promoted to root"
    );

    // Undo must restore the parent AND re-parent the children (not delete them).
    store.apply_actions(&reverse);
    assert!(store.get_task_ref("p").is_some(), "parent must be restored");
    assert_eq!(
        store.get_task_ref("c1").unwrap().parent_uid,
        Some("p".to_string()),
        "c1 must be re-parented, not deleted"
    );
    assert_eq!(
        store.get_task_ref("c2").unwrap().parent_uid,
        Some("p".to_string()),
        "c2 must be re-parented, not deleted"
    );
}

#[test]
fn test_sidebar_has_children_with_interleaved_sibling() {
    let mut store = make_store();

    // "garden" has a child "garden:flowers", but the sibling "garden-bed"
    // sorts between them ('-' 0x2D < ':' 0x3A), which defeats a
    // next-key-only check for children.
    let mut t1 = Task::new("Water the garden #garden", &HashMap::new(), None);
    t1.uid = "1".to_string();
    t1.calendar_href = "cal1".to_string();
    store.add_task(t1);

    let mut t2 = Task::new("Deadhead the roses #garden:flowers", &HashMap::new(), None);
    t2.uid = "2".to_string();
    t2.calendar_href = "cal1".to_string();
    store.add_task(t2);

    let mut t3 = Task::new("Mow the lawn #garden-bed", &HashMap::new(), None);
    t3.uid = "3".to_string();
    t3.calendar_href = "cal1".to_string();
    store.add_task(t3);

    let empty_set = HashSet::new();
    let mut expanded = HashSet::new();
    expanded.insert("garden".to_string());
    let filter_res = store.filter(FilterOptions {
        active_cal_href: None,
        hidden_calendars: &empty_set,
        calendars: &[],
        selected_categories: &empty_set,
        selected_locations: &empty_set,
        match_all_categories: false,
        search_term: "",
        hide_completed_global: false,
        hide_fully_completed_tags: false,
        hide_aliases_in_sidebar: false,
        cutoff_date: None,
        min_duration: None,
        max_duration: None,
        include_unset_duration: true,
        urgent_days: 1,
        urgent_prio: 1,
        default_priority: 5,
        start_grace_period_days: 1,
        sort_standard_by_priority: false,
        sort_preset: SortPreset::default(),
        expanded_done_groups: &empty_set,
        expanded_tags: &expanded,
        expanded_locations: &empty_set,
        max_done_roots: usize::MAX,
        max_done_subtasks: usize::MAX,
        tag_aliases: &HashMap::new(),
        search_collapsed_tasks: &HashSet::new(),
        focused_task_uid: None,
        paused_sort_behavior: PausedSortBehavior::default(),
        sort_tiebreak_recent: false,
        default_reminder_time: NaiveTime::from_hms_opt(8, 0, 0).unwrap(),
    });

    let by_key = |key: &str| {
        filter_res
            .categories
            .iter()
            .find(|c| c.full_key == key)
            .unwrap_or_else(|| panic!("missing category {key}"))
    };

    assert!(
        by_key("garden").has_children,
        "garden must report has_children despite the interleaved sibling"
    );
    assert!(!by_key("garden:flowers").has_children);
    assert!(!by_key("garden-bed").has_children);
}

#[test]
fn test_complete_tree_on_recurring_root_keeps_children_completed() {
    let mut store = make_store();

    let mut parent = Task::new("Water the ferns", &HashMap::new(), None);
    parent.uid = "parent".to_string();
    parent.calendar_href = "cal1".to_string();
    parent.rrule = Some("FREQ=DAILY".to_string());
    parent.dtstart = Some(DateType::AllDay(
        NaiveDate::from_ymd_opt(2026, 9, 27).unwrap(),
    ));

    let mut child = Task::new("Repot the basil", &HashMap::new(), None);
    child.uid = "child".to_string();
    child.calendar_href = "cal1".to_string();
    child.parent_uid = Some("parent".to_string());

    store.add_task(parent);
    store.add_task(child);

    store.apply_task_intent(
        &AppIntent::CompleteTree {
            uid: "parent".to_string(),
        },
        &Config::default(),
    );

    // The recurring root advances to its next instance...
    let root = store.get_task_ref("parent").expect("recurring root");
    assert_eq!(root.status, TaskStatus::NeedsAction);
    // ...and the child must stay completed, not be reset by the root's recycle.
    let child = store.get_task_ref("child").expect("child");
    assert_eq!(
        child.status,
        TaskStatus::Completed,
        "child should stay completed after completing a recurring root's tree"
    );
}

#[test]
fn test_history_snapshot_survives_parent_recurrence_reset() {
    let mut store = make_store();

    let mut parent = Task::new("Water the ferns", &HashMap::new(), None);
    parent.uid = "parent".to_string();
    parent.calendar_href = "cal1".to_string();
    parent.rrule = Some("FREQ=DAILY".to_string());
    parent.dtstart = Some(DateType::AllDay(
        NaiveDate::from_ymd_opt(2026, 9, 27).unwrap(),
    ));

    let mut child = Task::new("Repot the basil", &HashMap::new(), None);
    child.uid = "child".to_string();
    child.calendar_href = "cal1".to_string();
    child.parent_uid = Some("parent".to_string());
    child.rrule = Some("FREQ=DAILY".to_string());
    child.dtstart = Some(DateType::AllDay(
        NaiveDate::from_ymd_opt(2026, 9, 27).unwrap(),
    ));

    store.add_task(parent);
    store.add_task(child);

    // Completing the recurring child leaves a history snapshot under the parent.
    let (history, secondary, _reset) = store.toggle_task("child").expect("toggle child");
    assert!(
        secondary.is_some(),
        "recurring child should advance to a next instance"
    );
    let history_uid = history.uid.clone();
    assert!(
        history
            .unmapped_properties
            .iter()
            .any(|p| p.key == "X-CFAIT-HISTORY-OF"),
        "history snapshot must be marked"
    );

    // Completing the recurring parent must not corrupt the child's history record.
    store.toggle_task("parent").expect("toggle parent");

    let snapshot = store.get_task_ref(&history_uid).expect("history snapshot");
    assert_eq!(
        snapshot.status,
        TaskStatus::Completed,
        "history snapshot must not be reset to NeedsAction"
    );
    assert!(
        snapshot
            .unmapped_properties
            .iter()
            .any(|p| p.key == "COMPLETED"),
        "history snapshot must keep its COMPLETED property"
    );
}

#[test]
fn test_tree_sync_preserves_paused_percent() {
    let mut store = make_store();

    let mut root = Task::new("Garden plan", &HashMap::new(), None);
    root.uid = "root-1".to_string();
    root.calendar_href = "cal1".to_string();
    store.add_task(root);

    let mut sub = Task::new("Water the tomatoes", &HashMap::new(), None);
    sub.uid = "sub-1".to_string();
    sub.calendar_href = "cal1".to_string();
    sub.parent_uid = Some("root-1".to_string());
    sub.percent_complete = Some(50);
    let original_sequence = sub.sequence;
    store.add_task(sub);

    // Round-trip the canonical serialization (what the tree editor shows):
    // a paused task carries both the `[/]` checkbox and a `done:50%` suffix.
    let markdown = cfait::model::extractor::serialize_task_tree(&store, "root-1", &[], false);
    assert!(
        markdown.contains("[/]"),
        "paused task must serialize with the pause checkbox"
    );

    let options = cfait::store::SyncTreeOptions {
        aliases: &HashMap::new(),
        default_reminder_time: None,
        trash_retention_days: 30,
        calendars: &[],
    };

    let (actions, warnings, _mints) = store
        .sync_tree_from_markdown("root-1", &markdown, &options, false, true)
        .expect("tree sync should succeed");
    assert!(warnings.is_empty());

    let updated = store.get_task_ref("sub-1").expect("subtask should exist");
    assert_eq!(
        updated.percent_complete,
        Some(50),
        "pause state must survive a tree save"
    );
    assert_eq!(updated.status, TaskStatus::NeedsAction);
    assert_eq!(
        updated.sequence, original_sequence,
        "an unchanged paused task must not be re-saved"
    );
    assert!(
        actions.is_empty(),
        "a VTODO stores prose-only descriptions: the child's shadow line must not be recorded: {actions:?}"
    );
    assert!(
        store
            .get_task_ref("root-1")
            .expect("root should exist")
            .description
            .is_empty(),
        "the root's stored description must stay prose-only (no shadow line)"
    );

    // The round-trip is action-free.
    let markdown2 = cfait::model::extractor::serialize_task_tree(&store, "root-1", &[], false);
    let (actions2, warnings2, _mints2) = store
        .sync_tree_from_markdown("root-1", &markdown2, &options, false, true)
        .expect("tree sync should succeed");
    assert!(warnings2.is_empty());
    assert!(
        actions2.is_empty(),
        "no journal actions expected for an unchanged tree: {actions2:?}"
    );
}

#[test]
fn test_tree_sync_uncheck_reopens_completed_task() {
    let mut store = make_store();

    let mut root = Task::new("Garden plan", &HashMap::new(), None);
    root.uid = "root-1".to_string();
    root.calendar_href = "cal1".to_string();
    store.add_task(root);

    let mut sub = Task::new("Plant the basil", &HashMap::new(), None);
    sub.uid = "sub-1".to_string();
    sub.calendar_href = "cal1".to_string();
    sub.parent_uid = Some("root-1".to_string());
    sub.status = TaskStatus::Completed;
    sub.set_completion_date(Some(Utc::now()));
    store.add_task(sub);

    // The tree editor renders a completed task as a checked box.
    let markdown = cfait::model::extractor::serialize_task_tree(&store, "root-1", &[], false);
    assert!(
        markdown.contains("[x]"),
        "completed task must serialize as checked"
    );

    // Unchecking the box asks to reopen the task.
    let unchecked = markdown.replace("[x]", "[ ]");

    let options = cfait::store::SyncTreeOptions {
        aliases: &HashMap::new(),
        default_reminder_time: None,
        trash_retention_days: 30,
        calendars: &[],
    };

    let (_actions, warnings, _mints) = store
        .sync_tree_from_markdown("root-1", &unchecked, &options, false, true)
        .expect("tree sync should succeed");
    assert!(warnings.is_empty());

    let updated = store.get_task_ref("sub-1").expect("subtask should exist");
    assert_eq!(
        updated.status,
        TaskStatus::NeedsAction,
        "unchecking a completed task in the tree editor must reopen it"
    );
    assert!(
        updated.completion_date().is_none(),
        "reopened task must not keep its completion date"
    );
    assert!(
        updated.percent_complete.is_none(),
        "reopened task must not keep a completion percentage"
    );
}

#[test]
fn test_serialize_tree_plain_omits_uids_and_relations() {
    let mut store = make_store();

    let mut root = Task::new("Garden plan", &HashMap::new(), None);
    root.uid = "root-1".to_string();
    root.calendar_href = "cal1".to_string();
    store.add_task(root);

    let mut sub_a = Task::new("Water the tomatoes", &HashMap::new(), None);
    sub_a.uid = "sub-a".to_string();
    sub_a.calendar_href = "cal1".to_string();
    sub_a.parent_uid = Some("root-1".to_string());
    store.add_task(sub_a);

    let mut sub_b = Task::new("Deadhead the roses", &HashMap::new(), None);
    sub_b.uid = "sub-b".to_string();
    sub_b.calendar_href = "cal1".to_string();
    sub_b.parent_uid = Some("root-1".to_string());
    sub_b.dependencies = vec!["sub-a".to_string()];
    store.add_task(sub_b);

    let full = cfait::model::extractor::serialize_task_tree(&store, "root-1", &[], false);
    assert!(
        full.contains("<!-- uid:root-1 -->"),
        "canonical form keeps UID comments"
    );
    assert!(
        full.contains("dep:sub-a"),
        "canonical form keeps dependency tags"
    );

    let plain = cfait::model::extractor::serialize_task_tree_plain(&store, "root-1", &[], false);
    assert!(
        !plain.contains("uid:"),
        "plain form must not contain UID comments"
    );
    assert!(
        !plain.contains("dep:"),
        "plain form must not contain dependency tags"
    );
    assert!(
        !plain.contains("rel:"),
        "plain form must not contain relation tags"
    );
    assert!(
        plain.contains("[ ] Garden plan"),
        "plain form keeps the root task"
    );
    assert!(
        plain.contains("Water the tomatoes"),
        "plain form keeps child tasks"
    );
    assert!(
        plain.contains("Deadhead the roses"),
        "plain form keeps dependent tasks"
    );
    assert!(
        plain.lines().all(|l| l == l.trim_end()),
        "plain lines must not carry trailing spaces"
    );
}

#[test]
fn test_toggle_archive_intent() {
    let mut store = make_store();
    let config = Config::default();

    let mut page = Task::new("Old notes is:page", &HashMap::new(), None);
    page.uid = "page-1".to_string();
    store.add_task(page);
    let seq_before = store.get_task_ref("page-1").unwrap().sequence;

    // Toggle on: the flag flips, the sequence bumps, and the reverse action
    // restores the previous state (undo support).
    let (forward, reverse, desc, _) = store.apply_task_intent(
        &AppIntent::ToggleArchive {
            uid: "page-1".to_string(),
        },
        &config,
    );
    assert_eq!(forward.len(), 1);
    assert!(!desc.is_empty());
    let t = store.get_task_ref("page-1").unwrap();
    assert!(t.archived);
    assert_eq!(t.sequence, seq_before + 1);

    store.apply_actions(&reverse);
    let t = store.get_task_ref("page-1").unwrap();
    assert!(!t.archived, "reverse action must unarchive");
    assert_eq!(t.sequence, seq_before);

    // Toggle again: archived with a bumped sequence.
    store.apply_task_intent(
        &AppIntent::ToggleArchive {
            uid: "page-1".to_string(),
        },
        &config,
    );
    let t = store.get_task_ref("page-1").unwrap();
    assert!(t.archived);
    assert_eq!(t.sequence, seq_before + 1);
}
