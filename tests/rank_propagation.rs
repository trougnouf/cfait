// SPDX-License-Identifier: GPL-3.0-or-later
//! Tests for rank propagation.
use cfait::config::{PausedSortBehavior, SortPreset};
use cfait::context::TestContext;
use cfait::model::Task;
use cfait::store::{FilterOptions, TaskStore};
use chrono::NaiveTime;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

fn make_task(summary: &str, _calendar_href: &str) -> Task {
    let aliases: HashMap<String, Vec<String>> = HashMap::new();
    Task::new(summary, &aliases, None)
}

#[test]
fn parent_inherits_child_priority_and_sorts_before_sibling() {
    let ctx = Arc::new(TestContext::new());
    let mut store = TaskStore::new(ctx);
    let cal = "local://default";

    let mut parent = make_task("Parent", cal);
    parent.uid = "p1".to_string();
    parent.calendar_href = cal.to_string();
    parent.priority = 0;

    let mut child = make_task("Child", cal);
    child.uid = "c1".to_string();
    child.calendar_href = cal.to_string();
    child.priority = 1;
    child.parent_uid = Some(parent.uid.clone());

    let mut sibling = make_task("Sibling", cal);
    sibling.uid = "s1".to_string();
    sibling.calendar_href = cal.to_string();
    sibling.priority = 5;

    store.insert(
        cal.to_string(),
        vec![parent.clone(), child.clone(), sibling.clone()],
    );

    let hidden_calendars: HashSet<String> = HashSet::new();
    let selected_categories: HashSet<String> = HashSet::new();
    let selected_locations: HashSet<String> = HashSet::new();

    let opts = FilterOptions {
        active_cal_href: None,
        hidden_calendars: &hidden_calendars,
        calendars: &[],
        selected_categories: &selected_categories,
        selected_locations: &selected_locations,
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
        expanded_done_groups: &HashSet::new(),
        expanded_tags: &HashSet::new(),
        expanded_locations: &HashSet::new(),

        max_done_roots: usize::MAX,
        max_done_subtasks: usize::MAX,
        tag_aliases: &HashMap::new(),
        search_collapsed_tasks: &HashSet::new(),
        focused_task_uid: None,
        paused_sort_behavior: PausedSortBehavior::default(),
        sort_tiebreak_recent: false,
        default_reminder_time: NaiveTime::from_hms_opt(8, 0, 0).unwrap(),
    };

    let result = store.filter(opts).items;

    let p_idx = result
        .iter()
        .position(|t| {
            if let cfait::store::TaskListItem::Task(task) = t {
                task.uid == "p1"
            } else {
                false
            }
        })
        .unwrap();
    let s_idx = result
        .iter()
        .position(|t| {
            if let cfait::store::TaskListItem::Task(task) = t {
                task.uid == "s1"
            } else {
                false
            }
        })
        .unwrap();

    assert!(p_idx < s_idx);
}

#[test]
fn compare_two_parents_inherited_priorities_determine_order() {
    let ctx = Arc::new(TestContext::new());
    let mut store = TaskStore::new(ctx);
    let cal = "local://default";

    let mut pa = make_task("Parent A", cal);
    pa.uid = "pa".to_string();
    pa.calendar_href = cal.to_string();
    pa.priority = 0;

    let mut ca = make_task("Child A", cal);
    ca.uid = "ca".to_string();
    ca.calendar_href = cal.to_string();
    ca.priority = 1;
    ca.parent_uid = Some(pa.uid.clone());

    let mut pb = make_task("Parent B", cal);
    pb.uid = "pb".to_string();
    pb.calendar_href = cal.to_string();
    pb.priority = 0;

    let mut cb = make_task("Child B", cal);
    cb.uid = "cb".to_string();
    cb.calendar_href = cal.to_string();
    cb.priority = 3;
    cb.parent_uid = Some(pb.uid.clone());

    store.insert(
        cal.to_string(),
        vec![pa.clone(), ca.clone(), pb.clone(), cb.clone()],
    );

    let hidden_calendars: HashSet<String> = HashSet::new();
    let selected_categories: HashSet<String> = HashSet::new();
    let selected_locations: HashSet<String> = HashSet::new();

    let opts = FilterOptions {
        active_cal_href: None,
        hidden_calendars: &hidden_calendars,
        calendars: &[],
        selected_categories: &selected_categories,
        selected_locations: &selected_locations,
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
        expanded_done_groups: &HashSet::new(),
        expanded_tags: &HashSet::new(),
        expanded_locations: &HashSet::new(),

        max_done_roots: usize::MAX,
        max_done_subtasks: usize::MAX,
        tag_aliases: &HashMap::new(),
        search_collapsed_tasks: &HashSet::new(),
        focused_task_uid: None,
        paused_sort_behavior: PausedSortBehavior::default(),
        sort_tiebreak_recent: false,
        default_reminder_time: NaiveTime::from_hms_opt(8, 0, 0).unwrap(),
    };

    let result = store.filter(opts).items;

    let pa_idx = result
        .iter()
        .position(|t| {
            if let cfait::store::TaskListItem::Task(task) = t {
                task.uid == "pa"
            } else {
                false
            }
        })
        .unwrap();
    let pb_idx = result
        .iter()
        .position(|t| {
            if let cfait::store::TaskListItem::Task(task) = t {
                task.uid == "pb"
            } else {
                false
            }
        })
        .unwrap();

    assert!(pa_idx < pb_idx);
}

#[test]
fn parent_inherits_started_child_over_unset_sibling() {
    let ctx = Arc::new(TestContext::new());
    let mut store = TaskStore::new(ctx);
    let cal = "local://default";

    let mut parent = make_task("Parent Started", cal);
    parent.uid = "p_started".to_string();
    parent.calendar_href = cal.to_string();
    parent.priority = 0;

    let mut child = make_task("Child Started", cal);
    child.uid = "c_started".to_string();
    child.calendar_href = cal.to_string();
    child.priority = 0;
    child.parent_uid = Some(parent.uid.clone());
    child.status = cfait::model::TaskStatus::InProcess;

    let mut sibling = make_task("Sibling Unset", cal);
    sibling.uid = "s_unset".to_string();
    sibling.calendar_href = cal.to_string();
    sibling.priority = 0;

    store.insert(
        cal.to_string(),
        vec![parent.clone(), child.clone(), sibling.clone()],
    );

    let hidden_calendars: HashSet<String> = HashSet::new();
    let selected_categories: HashSet<String> = HashSet::new();
    let selected_locations: HashSet<String> = HashSet::new();

    let opts = FilterOptions {
        active_cal_href: None,
        hidden_calendars: &hidden_calendars,
        calendars: &[],
        selected_categories: &selected_categories,
        selected_locations: &selected_locations,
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
        expanded_done_groups: &HashSet::new(),
        expanded_tags: &HashSet::new(),
        expanded_locations: &HashSet::new(),

        max_done_roots: usize::MAX,
        max_done_subtasks: usize::MAX,
        tag_aliases: &HashMap::new(),
        search_collapsed_tasks: &HashSet::new(),
        focused_task_uid: None,
        paused_sort_behavior: PausedSortBehavior::default(),
        sort_tiebreak_recent: false,
        default_reminder_time: NaiveTime::from_hms_opt(8, 0, 0).unwrap(),
    };

    let result = store.filter(opts).items;

    let p_idx = result
        .iter()
        .position(|t| {
            if let cfait::store::TaskListItem::Task(task) = t {
                task.uid == "p_started"
            } else {
                false
            }
        })
        .unwrap();
    let s_idx = result
        .iter()
        .position(|t| {
            if let cfait::store::TaskListItem::Task(task) = t {
                task.uid == "s_unset"
            } else {
                false
            }
        })
        .unwrap();

    assert!(p_idx < s_idx);
}

/// Regression test for the pinned-note report in
/// https://github.com/trougnouf/cfait/issues/133
/// A pinned note with subtasks must stay at the top of the list: child rank
/// propagation must not override the pinned rank 0.
#[test]
fn pinned_note_with_subtasks_keeps_rank0() {
    let ctx = Arc::new(TestContext::new());
    let mut store = TaskStore::new(ctx);
    let cal = "local://default";

    let mut pinned_note = make_task("Shopping list is:note is:pinned", cal);
    pinned_note.uid = "pn".to_string();
    pinned_note.calendar_href = cal.to_string();

    let mut child = make_task("Buy oat milk", cal);
    child.uid = "c1".to_string();
    child.calendar_href = cal.to_string();
    child.parent_uid = Some(pinned_note.uid.clone());

    let mut plain = make_task("Water the tomatoes", cal);
    plain.uid = "t1".to_string();
    plain.calendar_href = cal.to_string();

    store.insert(cal.to_string(), vec![pinned_note, child, plain]);

    let hidden_calendars: HashSet<String> = HashSet::new();
    let selected_categories: HashSet<String> = HashSet::new();
    let selected_locations: HashSet<String> = HashSet::new();
    let done_groups: HashSet<String> = HashSet::new();
    let tags: HashSet<String> = HashSet::new();
    let locations: HashSet<String> = HashSet::new();
    let tag_aliases: HashMap<String, Vec<String>> = HashMap::new();
    let collapsed: HashSet<String> = HashSet::new();

    let make_opts = || FilterOptions {
        active_cal_href: None,
        hidden_calendars: &hidden_calendars,
        calendars: &[],
        selected_categories: &selected_categories,
        selected_locations: &selected_locations,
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
        expanded_done_groups: &done_groups,
        expanded_tags: &tags,
        expanded_locations: &locations,
        max_done_roots: usize::MAX,
        max_done_subtasks: usize::MAX,
        tag_aliases: &tag_aliases,
        search_collapsed_tasks: &collapsed,
        focused_task_uid: None,
        paused_sort_behavior: PausedSortBehavior::default(),
        sort_tiebreak_recent: false,
        default_reminder_time: NaiveTime::from_hms_opt(8, 0, 0).unwrap(),
    };

    let result = store.filter(make_opts()).items;

    let pos = |uid: &str| {
        result
            .iter()
            .position(|t| matches!(t, cfait::store::TaskListItem::Task(task) if task.uid == uid))
    };

    let pn_idx = pos("pn").expect("a pinned note with subtasks must stay visible");
    let t1_idx = pos("t1").expect("the plain task must be visible");
    assert!(
        pn_idx < t1_idx,
        "a pinned note with subtasks must sort above plain tasks"
    );
    match &result[pn_idx] {
        cfait::store::TaskListItem::Task(task) => {
            assert_eq!(
                task.sort_rank, 0,
                "pinning must keep rank 0 despite subtasks"
            )
        }
        _ => unreachable!(),
    }

    // Control: an unpinned note with an actionable subtask still inherits
    // the child's rank and sorts below the plain task (note tie-break).
    let ctx = Arc::new(TestContext::new());
    let mut store = TaskStore::new(ctx);
    let mut note = make_task("Ideas is:note", cal);
    note.uid = "n1".to_string();
    note.calendar_href = cal.to_string();
    let mut child = make_task("Plant the bonsai", cal);
    child.uid = "c2".to_string();
    child.calendar_href = cal.to_string();
    child.parent_uid = Some(note.uid.clone());
    let mut plain = make_task("Water the tomatoes", cal);
    plain.uid = "t2".to_string();
    plain.calendar_href = cal.to_string();
    store.insert(cal.to_string(), vec![note, child, plain]);

    let result = store.filter(make_opts()).items;
    let pos = |uid: &str| {
        result
            .iter()
            .position(|t| matches!(t, cfait::store::TaskListItem::Task(task) if task.uid == uid))
    };
    let n_idx = pos("n1").expect("a note with subtasks must stay visible");
    let t_idx = pos("t2").unwrap();
    assert!(
        n_idx > t_idx,
        "an unpinned note must still sort below the plain task (child rank, note tie-break)"
    );
}
