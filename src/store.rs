// SPDX-License-Identifier: GPL-3.0-or-later
/*
File: cfait/src/store.rs

Optimized in-memory store for tasks.

Overview & Rationale:
- The TaskStore is the single-process in-memory representation of all task data
  grouped by calendar (calendar_href -> HashMap<uid, Task>).
- Performance goals:
  * O(1) lookup by UID (index: uid -> calendar_href)
  * Minimal cloning: filter pipeline operates over &Task references and only clones
    the final, visible tasks returned to UI layers.
  * Relation indices (related_from_index, blocking_index) are maintained to allow
    efficient reverse-lookup for "related to" and "blocked by" queries without
    scanning the whole dataset repeatedly.

Behavioral notes (important):
- Blocking semantics:
  * `is_blocked` on a Task represents an explicit block (e.g. tag `blocked` or
    an unresolved dependency).
  * `is_implicitly_blocked` is a transient flag that indicates inherited block
    status coming from an ancestor in the parent hierarchy. Both are used to
    decide "is:ready" semantics and ranking, but UI badges generally use only
    the explicit `is_blocked`.
- Hierarchy and virtual rows:
  * The model supports injecting small "virtual" tasks (Expand/Collapse rows)
    used by UI layers to truncate large groups of completed subtasks while still
    providing a way to expand them. These virtual tasks are created during the
    `organize_hierarchy` stage and are not persisted.
- Storage interactions:
  * The store keeps an index for fast lookups; persistent save/load is handled
    by higher-level modules (LocalStorage / Cache). Store provides convenient
    methods that ensure relation indices are rebuilt when data mutates.

API guarantees:
- Methods that mutate the internal maps update the relation indices so callers
  can rely on the reverse-maps (get_tasks_related_to / get_tasks_blocking).
- get_task_ref / get_task_mut provide direct map-backed access and will auto-fix
  inconsistent index state by removing dangling index entries.

Implementation notes:
- The file favors clarity of the logic in filter/propagation/hierarchy routines.
- Filtering is done in multiple passes:
  1. Build a reference iterator of candidate tasks from allowed calendars.
  2. Apply predicate filters on &Task references to avoid cloning.
  3. Optionally expand the set to include parent/child context when search term
     requires it.
  4. Clone only the final set of tasks to produce the FilterResult (where
     transient attributes are computed).
*/

use crate::config::Config;
use crate::context::AppContext;
use crate::journal::Action as JournalAction;
use crate::model::{AppIntent, DateType, RecurrenceEngine, Task, TaskStatus};
use chrono::{DateTime, NaiveTime, Utc};
use fastrand;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub const UNCATEGORIZED_ID: &str = ":::uncategorized:::";

/// Enum representing items in the task list - either real tasks or UI control elements
#[derive(Debug, Clone)]
pub enum TaskListItem {
    Task(Box<crate::model::Task>),
    ExpandGroup(String, usize),   // parent_uid, depth
    CollapseGroup(String, usize), // parent_uid, depth
}

#[derive(Debug, Clone, PartialEq)]
pub struct AggregateItem {
    pub full_key: String,
    pub display_name: String,
    pub count: u32,
    pub depth: u32,
    pub has_children: bool,
    pub is_expanded: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct JournalPageItem {
    pub key: String,
    pub title: String,
    pub depth: usize,
    pub has_children: bool,
    pub is_expanded: bool,
    pub is_task: bool,
    /// Dimmed context row naming the regular task a page is parented to;
    /// never navigable, purely a signpost in the journal tree.
    pub is_context: bool,
    pub calendar_href: String,
}

/// Merged ancestor trie of the pages parented to regular tasks: task refs,
/// edges (ancestor uid -> descendant uid), topmost roots, and the pages
/// attached to each node (their direct parent).
struct JournalContextTree<'a> {
    refs: HashMap<&'a str, &'a Task>,
    edges: HashMap<&'a str, Vec<&'a str>>,
    roots: HashMap<&'a str, &'a Task>,
    pages: HashMap<&'a str, Vec<&'a Task>>,
}

/// One partition of the journal page tree (the active Pages section or the
/// Archive section): plain root pages, the parent -> children map between
/// pages, and the merged ancestor trie of task-parented pages.
struct JournalPageTree<'a> {
    roots: Vec<&'a Task>,
    children: HashMap<&'a str, Vec<&'a Task>>,
    context: JournalContextTree<'a>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DependencyWarning {
    NotFound {
        raw: String,
    },
    Ambiguous {
        raw: String,
        source_task_uid: String,
        relation_type: String,                     // "dep" or "rel"
        candidates: Vec<(String, String, String)>, // (uid, summary, calendar href)
    },
    InvalidParent {
        raw: String,
        // (uid, summary, calendar href) of the matches when the reference
        // was ambiguous; empty for not-found and cyclic references.
        candidates: Vec<(String, String, String)>,
    },
}

impl std::fmt::Display for DependencyWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DependencyWarning::NotFound { raw } => write!(f, "Task reference '{}' not found.", raw),
            DependencyWarning::Ambiguous {
                raw, candidates, ..
            } => {
                write!(f, "{}", format_ambiguous(raw, candidates))
            }
            DependencyWarning::InvalidParent { raw, candidates } => {
                if candidates.is_empty() {
                    write!(
                        f,
                        "Invalid parent reference '{}': no unique matching task, or it would create a cycle. The reference was kept as-is.",
                        raw
                    )
                } else {
                    write!(f, "{}", format_ambiguous(raw, candidates))
                }
            }
        }
    }
}

/// Shared wording for ambiguity across relation types, listing the candidate
/// summaries with their collection hrefs and how to disambiguate.
fn format_ambiguous(raw: &str, candidates: &[(String, String, String)]) -> String {
    let summaries: Vec<String> = candidates
        .iter()
        .take(3)
        .map(|(_, s, href)| format!("'{}' ({})", s, href))
        .collect();
    let mut matches_str = summaries.join(", ");
    if candidates.len() > 3 {
        matches_str.push_str(", ...");
    }
    format!(
        "Ambiguous reference '{}'. Matches: {}. Disambiguate with a short UID \
         (e.g. parent:abc12345) or make one of the collections invisible.",
        raw, matches_str
    )
}

/// Outcome of a failed reference resolution. Matching on the variant is
/// locale-stable, unlike string-matching the localized message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencyRefError {
    /// The reference was empty.
    Empty,
    /// No task matches the reference.
    NotFound { reference: String },
    /// Multiple tasks match the reference; the caller must not guess.
    Ambiguous {
        reference: String,
        /// Summaries of the matching tasks (all of them, for display).
        matches: Vec<String>,
    },
}

impl std::fmt::Display for DependencyRefError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DependencyRefError::Empty => {
                write!(
                    f,
                    "{}",
                    rust_i18n::t!("error_task_not_found_for_dep", reference = "")
                )
            }
            DependencyRefError::NotFound { reference } => write!(
                f,
                "{}",
                rust_i18n::t!("error_task_not_found_for_dep", reference = reference)
            ),
            DependencyRefError::Ambiguous { reference, matches } => {
                let summaries: Vec<String> =
                    matches.iter().take(3).map(|s| format!("'{}'", s)).collect();
                let mut matches_str = summaries.join(", ");
                if matches.len() >= 3 {
                    matches_str.push_str(", ...");
                }
                write!(
                    f,
                    "{}",
                    rust_i18n::t!(
                        "error_ambiguous_dep",
                        reference = reference,
                        matches = matches_str
                    )
                )
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DayContext {
    pub date: chrono::NaiveDate,
    pub due_tasks: Vec<crate::model::Task>,
    pub started_tasks: Vec<crate::model::Task>,
    pub ongoing_tasks: Vec<crate::model::Task>,
    pub completed_tasks: Vec<crate::model::Task>,
    pub session_tasks: Vec<(crate::model::Task, u32)>, // task, duration_mins on this day
    pub total_tracked_mins: u32,
}

/// Result container returned by the `filter` pipeline.
pub struct FilterResult {
    pub items: Vec<TaskListItem>,
    pub categories: Vec<AggregateItem>,
    pub locations: Vec<AggregateItem>,
    pub journal_pages: Vec<JournalPageItem>,
}

/// Context structure used during hierarchy organization
struct HierarchyContext<'a> {
    children_map: &'a HashMap<String, Vec<Task>>,
    result: &'a mut Vec<TaskListItem>,
    visited_keys: &'a mut HashSet<(String, String)>,
    expanded_groups: &'a HashSet<String>,
    search_active: bool,
    max_done_subtasks: usize,
    search_collapsed_tasks: &'a HashSet<String>,
    focused_task_uid: Option<&'a str>,
}

pub struct HierarchyOptions<'a> {
    pub default_priority: u8,
    pub sort_standard_by_priority: bool,
    pub expanded_groups: &'a HashSet<String>,
    pub max_done_roots: usize,
    pub max_done_subtasks: usize,
    pub search_active: bool,
    pub sort_preset: crate::config::SortPreset,
    pub search_collapsed_tasks: &'a HashSet<String>,
    pub focused_task_uid: Option<&'a str>,
    pub paused_sort_behavior: crate::config::PausedSortBehavior,
    pub sort_tiebreak_recent: bool,
}

/// Organize tasks into a hierarchy with proper parent/child relationships and inject
/// expand/collapse control items for large groups of completed tasks.
/// This function handles:
/// - Building parent->children mapping
/// - Sorting tasks by canonical comparator
/// - Managing indentation depth
/// - Injecting ExpandGroup/CollapseGroup items for truncated completed task groups
pub fn organize_hierarchy(
    mut tasks: Vec<Task>,
    options: HierarchyOptions<'_>,
) -> Vec<TaskListItem> {
    let present_uids: HashSet<String> = tasks.iter().map(|t| t.uid.clone()).collect();
    let mut children_map: HashMap<String, Vec<Task>> = HashMap::new();
    let mut roots: Vec<Task> = Vec::new();

    // Sort by the canonical comparator before building hierarchy
    tasks.sort_by(|a, b| {
        a.compare_for_sort(
            b,
            options.default_priority,
            options.sort_standard_by_priority,
            options.sort_preset,
            options.paused_sort_behavior,
            options.sort_tiebreak_recent,
        )
    });

    // Parents with manual sorting order their children by sort_position instead of
    // the canonical comparator.
    let manual_parents: HashSet<String> = tasks
        .iter()
        .filter(|t| t.manual_sort)
        .map(|t| t.uid.clone())
        .collect();

    for mut task in tasks {
        let is_orphan = match &task.parent_uid {
            Some(p_uid) => !present_uids.contains(p_uid),
            None => true,
        };

        if is_orphan {
            if task.parent_uid.is_some() {
                task.depth = 0; // orphaned child promoted to root
            }
            roots.push(task);
        } else {
            let p_uid = task.parent_uid.as_ref().unwrap().clone();
            children_map.entry(p_uid).or_default().push(task);
        }
    }

    fn topological_sort(list: &mut Vec<Task>) {
        let n = list.len();
        if n <= 1 {
            return;
        }

        let mut uid_to_idx: HashMap<&str, usize> = HashMap::with_capacity(n);
        for (i, t) in list.iter().enumerate() {
            uid_to_idx.insert(t.uid.as_str(), i);
        }

        let mut needs_sort = false;
        let mut in_degree = vec![0usize; n];
        let mut graph = vec![Vec::new(); n];

        for (i, t) in list.iter().enumerate() {
            for dep in &t.dependencies {
                if let Some(&dep_idx) = uid_to_idx.get(dep.as_str()) {
                    in_degree[i] += 1;
                    graph[dep_idx].push(i);
                    needs_sort = true;
                }
            }
        }

        if !needs_sort {
            return;
        }

        let mut result = Vec::with_capacity(n);

        // Kahn's algorithm using a min-heap keyed by index. The input list is already
        // sorted by rank/priority, so "lowest index" encodes that order; always
        // emitting the smallest available index preserves the original selection
        // priority while reducing the sort from O(V^2) to O((V+E) log V).
        let mut zero_in_degree: std::collections::BinaryHeap<std::cmp::Reverse<usize>> = (0..n)
            .filter(|&i| in_degree[i] == 0)
            .map(std::cmp::Reverse)
            .collect();

        while let Some(std::cmp::Reverse(i)) = zero_in_degree.pop() {
            result.push(i);
            for &dependent in &graph[i] {
                in_degree[dependent] -= 1;
                if in_degree[dependent] == 0 {
                    zero_in_degree.push(std::cmp::Reverse(dependent));
                }
            }
        }

        // If there's a cycle, some nodes weren't added. Add them in index order to not lose data.
        if result.len() < n {
            for (i, &deg) in in_degree.iter().enumerate() {
                if deg > 0 {
                    result.push(i);
                }
            }
        }

        let mut old_list = std::mem::take(list);
        let mut opt_list: Vec<Option<Task>> = old_list.drain(..).map(Some).collect();
        for &idx in &result {
            list.push(opt_list[idx].take().unwrap());
        }
    }

    topological_sort(&mut roots);
    for (p_uid, list) in children_map.iter_mut() {
        if manual_parents.contains(p_uid) {
            // Manual order first; Kahn's algorithm then enforces dependencies on top.
            list.sort_by(|a, b| a.compare_manual_sort(b));
        }
        topological_sort(list);
    }

    let mut result = Vec::new();
    let mut visited_keys = HashSet::new();

    let effective_max_done_roots = if options.search_active {
        usize::MAX
    } else {
        options.max_done_roots
    };
    let effective_max_done_subtasks = if options.search_active {
        usize::MAX
    } else {
        options.max_done_subtasks
    };

    let mut context = HierarchyContext {
        children_map: &children_map,
        result: &mut result,
        visited_keys: &mut visited_keys,
        expanded_groups: options.expanded_groups,
        search_active: options.search_active,
        max_done_subtasks: effective_max_done_subtasks,
        search_collapsed_tasks: options.search_collapsed_tasks,
        focused_task_uid: options.focused_task_uid,
    };

    fn mark_tree_as_visited(task: &Task, context: &mut HierarchyContext) {
        let visit_key = (task.uid.clone(), task.calendar_href.clone());
        if !context.visited_keys.insert(visit_key) {
            return;
        }
        let mut stack = vec![task.uid.clone()];
        while let Some(current) = stack.pop() {
            if let Some(children) = context.children_map.get(&current) {
                for child in children {
                    let v_key = (child.uid.clone(), child.calendar_href.clone());
                    if context.visited_keys.insert(v_key) {
                        stack.push(child.uid.clone());
                    }
                }
            }
        }
    }

    /// Process a group of tasks (either root level or children of a parent)
    /// and handle truncation of completed tasks with expand/collapse controls
    fn process_group(
        raw_group: Vec<Task>,
        parent_uid: String,
        limit: usize,
        is_root: bool,
        context: &mut HierarchyContext,
        depth: usize,
    ) {
        // Partition into active and done to allow truncation of the done-group
        let (active, done): (Vec<Task>, Vec<Task>) =
            raw_group.into_iter().partition(|t| !t.status.is_done());

        // Append active tasks always
        for task in active {
            append_task_and_children(&task, context, depth);
        }

        if done.is_empty() {
            return;
        }

        let effective_key = if is_root {
            "".to_string()
        } else {
            parent_uid.clone()
        };
        let is_expanded = context.expanded_groups.contains(&effective_key);

        if is_expanded {
            for task in done {
                append_task_and_children(&task, context, depth);
            }
            context
                .result
                .push(TaskListItem::CollapseGroup(effective_key.clone(), depth));
        } else if done.len() > limit {
            let count_to_show = limit.saturating_sub(1);
            let mut iter = done.into_iter();

            for _ in 0..count_to_show {
                if let Some(task) = iter.next() {
                    append_task_and_children(&task, context, depth);
                }
            }
            context
                .result
                .push(TaskListItem::ExpandGroup(effective_key.clone(), depth));

            for task in iter {
                mark_tree_as_visited(&task, context);
            }
        } else {
            for task in done {
                append_task_and_children(&task, context, depth);
            }
        }
    }

    /// Recursively append a task and its children, handling depth and visited tracking
    fn append_task_and_children(task: &Task, context: &mut HierarchyContext, depth: usize) {
        let visit_key = (task.uid.clone(), task.calendar_href.clone());
        if context.visited_keys.contains(&visit_key) {
            return;
        }
        context.visited_keys.insert(visit_key.clone());

        let is_focused_root = context.focused_task_uid == Some(task.uid.as_str());
        let force_expand = (context.search_active
            && !context.search_collapsed_tasks.contains(&task.uid))
            || is_focused_root;
        let effectively_collapsed = task.collapsed && !force_expand;

        let mut t = task.clone();
        t.depth = depth;

        // --- THE FIX ---
        // Only show the tree icon if children survived the current filters
        t.has_visible_subtasks = context.children_map.contains_key(&task.uid);
        t.collapsed = effectively_collapsed; // UI will see the effective state!
        // ---------------

        context.result.push(TaskListItem::Task(Box::new(t)));

        if effectively_collapsed {
            if let Some(children) = context.children_map.get(&task.uid) {
                for child in children {
                    mark_tree_as_visited(child, context);
                }
            }
            return;
        }

        if let Some(children) = context.children_map.get(&task.uid) {
            let (active, done): (Vec<&Task>, Vec<&Task>) =
                children.iter().partition(|t| !t.status.is_done());

            for child in active {
                append_task_and_children(child, context, depth + 1);
            }

            if !done.is_empty() {
                let is_expanded = context.expanded_groups.contains(&task.uid);
                if is_expanded {
                    for child in done {
                        append_task_and_children(child, context, depth + 1);
                    }
                    context
                        .result
                        .push(TaskListItem::CollapseGroup(task.uid.clone(), depth + 1));
                } else if done.len() > context.max_done_subtasks {
                    let show = context.max_done_subtasks.saturating_sub(1);
                    let mut iter = done.into_iter();
                    for _ in 0..show {
                        if let Some(c) = iter.next() {
                            append_task_and_children(c, context, depth + 1);
                        }
                    }
                    context
                        .result
                        .push(TaskListItem::ExpandGroup(task.uid.clone(), depth + 1));

                    for c in iter {
                        mark_tree_as_visited(c, context);
                    }
                } else {
                    for child in done {
                        append_task_and_children(child, context, depth + 1);
                    }
                }
            }
        }
    }

    process_group(
        roots,
        "".to_string(),
        effective_max_done_roots,
        true,
        &mut context,
        0,
    );

    // Catch any tasks that were missed due to cyclical parent_uid relationships
    let mut unvisited = Vec::new();
    for children in context.children_map.values() {
        for child in children {
            let visit_key = (child.uid.clone(), child.calendar_href.clone());
            if !context.visited_keys.contains(&visit_key) {
                unvisited.push(child.clone());
            }
        }
    }

    if !unvisited.is_empty() {
        unvisited.sort_by(|a, b| {
            a.compare_for_sort(
                b,
                options.default_priority,
                options.sort_standard_by_priority,
                options.sort_preset,
                options.paused_sort_behavior,
                options.sort_tiebreak_recent,
            )
        });
        process_group(
            unvisited,
            "".to_string(),
            effective_max_done_roots,
            true,
            &mut context,
            0,
        );
    }

    result
}

/// Select an index from `tasks` at random weighted by priority.
/// - Tasks with priority 0 use the provided `default_priority`.
/// - Lower numeric priority indicates higher importance; we invert to produce
///   weights where priority 1 -> weight 9, priority 9 -> weight 1.
/// - Filters for "is:ready" criteria:
///   * Must be actionable (not a note or journal page)
///   * Must not be done (Completed/Cancelled)
///   * Must not be explicitly OR implicitly blocked
///   * Must not have a future start date
///
/// Returns `None` for an empty slice or if no tasks qualify.
pub fn select_weighted_random_index(tasks: &[Task], default_priority: u8) -> Option<usize> {
    if tasks.is_empty() {
        return None;
    }

    let weights: Vec<u32> = tasks
        .iter()
        .map(|t| {
            // 1. Must be actionable (notes and journal pages are not tasks)
            if t.is_note_like() {
                return 0;
            }

            // 2. Must be active (not done/cancelled)
            if t.status.is_done() {
                return 0;
            }

            // 3. Must not be blocked (explicit or inherited)
            if t.is_blocked || t.is_implicitly_blocked {
                return 0;
            }

            // 4. Must not start in the future (is:ready logic)
            if t.is_future_start || t.is_implicitly_future {
                return 0;
            }

            // Invert priority so 1 is high weight (range 1..=9 -> weight 9..=1)
            let p = if t.priority == 0 {
                default_priority
            } else {
                t.priority
            };
            (10u32).saturating_sub(p as u32)
        })
        .collect();

    let total_weight: u32 = weights.iter().sum();
    if total_weight == 0 {
        return None;
    }

    let mut rng = fastrand::Rng::new();
    let mut choice = rng.u32(0..total_weight);

    for (i, w) in weights.iter().enumerate() {
        if *w == 0 {
            continue;
        }
        if choice < *w {
            return Some(i);
        }
        choice -= *w;
    }

    None
}

#[derive(Debug, Clone)]
pub struct TaskStore {
    /// calendars: calendar_href -> (uid -> Task)
    pub calendars: HashMap<String, HashMap<String, Task>>,
    /// index: uid -> calendar_href (fast lookup for operations that only know a UID)
    pub index: HashMap<String, String>,
    /// Reverse lookup for related_to: target_uid -> Vec<source_uid>
    pub related_from_index: HashMap<String, Vec<String>>,
    /// Reverse lookup for dependencies: dep_uid -> Vec<task_uid_that_depend_on_dep>
    pub blocking_index: HashMap<String, Vec<String>>,
    /// Reverse lookup for parent_uid: parent_uid -> Vec<child_uid>
    pub children_index: HashMap<String, Vec<String>>,
    /// AppContext used for persistence operations (if store needs to save).
    pub ctx: Arc<dyn AppContext>,
}

/// Options to parameterize a filter operation. Using a struct keeps the signature
/// manageable as the filter logic supports many toggles.
pub struct FilterOptions<'a> {
    pub active_cal_href: Option<&'a str>,
    pub hidden_calendars: &'a HashSet<String>,
    /// Known collections, so search can match `col:` filters by name.
    pub calendars: &'a [crate::model::CalendarListEntry],
    pub selected_categories: &'a HashSet<String>,
    pub selected_locations: &'a HashSet<String>,
    pub match_all_categories: bool,
    pub search_term: &'a str,
    pub hide_completed_global: bool,
    pub hide_fully_completed_tags: bool,
    pub hide_aliases_in_sidebar: bool,
    pub cutoff_date: Option<DateTime<Utc>>,
    pub min_duration: Option<u32>,
    pub max_duration: Option<u32>,
    pub include_unset_duration: bool,
    pub urgent_days: u32,
    pub urgent_prio: u8,
    pub default_priority: u8,
    pub start_grace_period_days: u32,
    pub sort_standard_by_priority: bool,
    pub sort_preset: crate::config::SortPreset,
    pub expanded_done_groups: &'a HashSet<String>,
    pub expanded_tags: &'a HashSet<String>,
    pub expanded_locations: &'a HashSet<String>,
    pub max_done_roots: usize,
    pub max_done_subtasks: usize,
    pub tag_aliases: &'a HashMap<String, Vec<String>>,
    pub search_collapsed_tasks: &'a HashSet<String>,
    pub focused_task_uid: Option<&'a str>,
    pub paused_sort_behavior: crate::config::PausedSortBehavior,
    pub sort_tiebreak_recent: bool,
    pub default_reminder_time: chrono::NaiveTime,
}

/// Options for synchronizing a tree from markdown.
pub struct SyncTreeOptions<'a> {
    pub aliases: &'a std::collections::HashMap<String, Vec<String>>,
    pub default_reminder_time: Option<chrono::NaiveTime>,
    pub trash_retention_days: u32,
    pub calendars: &'a [crate::model::CalendarListEntry],
}

/// The result of a tree sync: the actions to apply, the dependency
/// warnings, and the `(line_idx, uid)` pairs for lines that carried no
/// `<!-- uid -->` tag and were therefore minted by this sync (see
/// `sync_tree_from_markdown`).
pub type SyncTreeResult = (
    Vec<crate::journal::Action>,
    Vec<DependencyWarning>,
    Vec<(usize, String)>,
);

/// Check if [s, e) is fully covered by the union of merged intervals.
fn session_fully_covered(s: i64, e: i64, intervals: &[(i64, i64)]) -> bool {
    let mut covered = 0i64;
    for (is, ie) in intervals {
        let ov_start = (*is).max(s);
        let ov_end = (*ie).min(e);
        if ov_end > ov_start {
            covered += ov_end - ov_start;
        }
    }
    covered >= (e - s).max(0)
}

/// Sorts intervals by start and merges overlapping or touching ones.
fn merge_intervals(intervals: Vec<(i64, i64)>) -> Vec<(i64, i64)> {
    let mut sorted = intervals;
    sorted.sort_unstable_by_key(|(s, _)| *s);
    let mut merged: Vec<(i64, i64)> = Vec::with_capacity(sorted.len());
    for (s, e) in sorted {
        if let Some(last) = merged.last_mut()
            && s <= last.1
        {
            last.1 = last.1.max(e);
        } else {
            merged.push((s, e));
        }
    }
    merged
}

/// Raw per-task data collected during a single store scan for goal scoring.
/// Sessions are unclipped; each period evaluation clips them on the fly, so
/// one scan can serve the current progress plus the whole history.
struct ClaimedTaskData {
    sessions: Vec<(i64, i64)>,
    last_started_at: Option<i64>,
    completion_ts: Option<i64>,
    time_spent_seconds: u64,
    estimated_duration: Option<u32>,
    descendant_intervals: Vec<(i64, i64)>,
}

/// The target of a line that is exactly a `[[wiki link]]`: the inner text
/// before a `|` alias, trimmed. `None` for anything else — a line carrying
/// tokens beyond the link, a nested bracket, an empty target, a hierarchy
/// path (`[[Project:Phase]]`) or a relative sub-item (`[[+Child]]`). Those
/// forms name a location to create, not an existing task to bind to.
fn wiki_link_target(raw_text: &str) -> Option<&str> {
    let inner = raw_text.trim().strip_prefix("[[")?.strip_suffix("]]")?;
    if inner.contains("[[") || inner.contains("]]") {
        return None;
    }
    let target = inner.split('|').next()?.trim();
    if target.is_empty() || target.starts_with('+') || target.contains(':') {
        return None;
    }
    Some(target)
}

impl TaskStore {
    /// Construct a new TaskStore with an AppContext reference for persistence.
    pub fn new(ctx: Arc<dyn AppContext>) -> Self {
        Self {
            calendars: HashMap::new(),
            index: HashMap::new(),
            related_from_index: HashMap::new(),
            blocking_index: HashMap::new(),
            children_index: HashMap::new(),
            ctx,
        }
    }

    /// Whether the store contains any tasks (fast O(1) via index map).
    /// This is used to differentiate between a truly-empty app vs filters hiding items.
    pub fn has_any_tasks(&self) -> bool {
        !self.index.is_empty()
    }

    pub fn has_tasks_blocking(&self, uid: &str) -> bool {
        self.blocking_index
            .get(uid)
            .map(|l| !l.is_empty())
            .unwrap_or(false)
    }

    pub fn has_tasks_related_to(&self, uid: &str) -> bool {
        self.related_from_index
            .get(uid)
            .map(|l| !l.is_empty())
            .unwrap_or(false)
    }

    // --- INCREMENTAL INDEX HELPERS ---
    fn remove_task_from_indices(&mut self, task: &Task) {
        for r in &task.related_to {
            if let Some(sources) = self.related_from_index.get_mut(r) {
                sources.retain(|u| u != &task.uid);
                if sources.is_empty() {
                    self.related_from_index.remove(r);
                }
            }
        }
        for dep in &task.dependencies {
            if let Some(list) = self.blocking_index.get_mut(dep) {
                list.retain(|u| u != &task.uid);
                if list.is_empty() {
                    self.blocking_index.remove(dep);
                }
            }
        }
        if let Some(p) = &task.parent_uid
            && let Some(list) = self.children_index.get_mut(p)
        {
            list.retain(|u| u != &task.uid);
            if list.is_empty() {
                self.children_index.remove(p);
            }
        }
    }

    fn add_task_to_indices(
        &mut self,
        uid: &str,
        related_to: &[String],
        dependencies: &[String],
        parent_uid: Option<&str>,
    ) {
        for r in related_to {
            self.related_from_index
                .entry(r.clone())
                .or_default()
                .push(uid.to_string());
        }
        for dep in dependencies {
            self.blocking_index
                .entry(dep.clone())
                .or_default()
                .push(uid.to_string());
        }
        if let Some(p) = parent_uid {
            self.children_index
                .entry(p.to_string())
                .or_default()
                .push(uid.to_string());
        }
    }
    // --------------------------------

    /// Replace or insert an entire calendar's tasks.
    /// This sets up the internal uid index and rebuilds relation indices for correctness.
    pub fn insert(&mut self, calendar_href: String, tasks: Vec<Task>) {
        self.insert_one(calendar_href, tasks);
        self.rebuild_relation_index();
    }

    /// Replace or insert an entire set of calendars' tasks, rebuilding the
    /// relation indices only once at the end instead of once per calendar.
    pub fn insert_many(&mut self, results: Vec<(String, Vec<Task>)>) {
        if results.is_empty() {
            return;
        }
        for (href, tasks) in results {
            self.insert_one(href, tasks);
        }
        self.rebuild_relation_index();
    }

    /// Insert one calendar's tasks without rebuilding the relation indices.
    /// Used by `insert` and `insert_many`; the caller is responsible for the
    /// final `rebuild_relation_index` call.
    fn insert_one(&mut self, calendar_href: String, tasks: Vec<Task>) {
        let tag_aliases = Config::tag_aliases(self.ctx.as_ref());
        let media_policy = crate::model::media::MediaPolicy::from_ctx(self.ctx.as_ref());
        let mut new_map = HashMap::new();
        let mut uids_to_add = Vec::new();

        for mut task in tasks {
            crate::model::media::apply_media_policy(&mut task, &media_policy);
            task.extract_transient_metadata(&tag_aliases);
            let uid = task.uid.clone();

            // Protect against stale reads wiping out recent local mutations
            if let Some(existing_map) = self.calendars.get(&calendar_href)
                && let Some(existing_task) = existing_map.get(&uid)
                && existing_task.sequence > task.sequence
            {
                task = existing_task.clone();
            }

            if let Some(existing_href) = self.index.get(&uid)
                && existing_href != &calendar_href
            {
                // Duplicate UID across calendars found!
                // Determine which one wins deterministically.
                if let Some(existing_task) =
                    self.calendars.get(existing_href).and_then(|m| m.get(&uid))
                {
                    let keep_existing = if crate::storage::is_system_calendar(existing_href) {
                        false
                    } else if crate::storage::is_system_calendar(&calendar_href) {
                        true
                    } else if existing_task.sequence != task.sequence {
                        existing_task.sequence > task.sequence
                    } else {
                        // Tie-break with href string comparison to ensure consistency across platforms
                        existing_href > &calendar_href
                    };

                    if keep_existing {
                        // Skip inserting this task into the new map
                        continue;
                    } else {
                        // The new task wins. Remove from old calendar.
                        let old_href_clone = existing_href.clone();
                        if let Some(old_map) = self.calendars.get_mut(&old_href_clone)
                            && let Some(old_task) = old_map.remove(&uid)
                        {
                            self.remove_task_from_indices(&old_task);
                        }
                    }
                }
            }

            new_map.insert(uid.clone(), task);
            uids_to_add.push(uid);
        }

        // --- ADDED: Automatic cleanup for legacy history tasks mistakenly parsed as children ---
        let mut fixes = Vec::new();
        for task in new_map.values() {
            // A task is a history snapshot if:
            // 1. It is completed and not recurring itself.
            // 2. Its parent is a recurring task.
            // 3. EITHER its CREATED timestamp OR its summary matches the parent's.
            if task.status.is_done()
                && task.rrule.is_none()
                && let Some(p_uid) = &task.parent_uid
                && let Some(parent) = new_map.get(p_uid)
                && parent.rrule.is_some()
            {
                let mut is_history_snapshot = task
                    .unmapped_properties
                    .iter()
                    .any(|p| p.key == "X-CFAIT-HISTORY-OF");

                if !is_history_snapshot {
                    // Heuristic 1 (most reliable): Check for matching CREATED timestamp.
                    let task_created = task.unmapped_properties.iter().find(|p| p.key == "CREATED");
                    let parent_created = parent
                        .unmapped_properties
                        .iter()
                        .find(|p| p.key == "CREATED");

                    if let (Some(tc), Some(pc)) = (task_created, parent_created)
                        && tc.value == pc.value
                    {
                        is_history_snapshot = true;
                    }

                    // Heuristic 2 (fallback): Check for matching summary.
                    if !is_history_snapshot && parent.summary == task.summary {
                        is_history_snapshot = true;
                    }
                }

                if is_history_snapshot {
                    fixes.push(task.uid.clone());
                }
            }
        }

        for uid in fixes {
            if let Some(task) = new_map.get_mut(&uid) {
                // Take the parent_uid...
                let p_uid = task.parent_uid.take().unwrap();
                // ...and correctly move it to the related_to list.
                if !task.related_to.contains(&p_uid) {
                    task.related_to.push(p_uid);
                }
            }
        }
        // --- END ADDED ---

        // Cleanup index for tasks that were in this calendar but are now gone
        if let Some(old_map) = self.calendars.get(&calendar_href) {
            for uid in old_map.keys() {
                if !new_map.contains_key(uid) && self.index.get(uid) == Some(&calendar_href) {
                    self.index.remove(uid);
                }
            }
        }

        // Insert new indices
        for uid in uids_to_add {
            self.index.insert(uid, calendar_href.clone());
        }

        self.calendars.insert(calendar_href, new_map);
    }

    /// Add a single task into the store. If it already exists, it will be overwritten
    /// in the calendar map and indices are rebuilt to reflect the new relationships.
    pub fn add_task(&mut self, mut task: Task) {
        let tag_aliases = Config::tag_aliases(self.ctx.as_ref());
        let media_policy = crate::model::media::MediaPolicy::from_ctx(self.ctx.as_ref());
        crate::model::media::apply_media_policy(&mut task, &media_policy);
        task.extract_transient_metadata(&tag_aliases);
        let href = task.calendar_href.clone();
        let uid = task.uid.clone();
        let related_to = task.related_to.clone();
        let dependencies = task.dependencies.clone();
        let parent_uid = task.parent_uid.clone();
        self.index.insert(uid.clone(), href.clone());

        if let Some(old) = self
            .calendars
            .entry(href)
            .or_default()
            .insert(uid.clone(), task)
        {
            self.remove_task_from_indices(&old);
        }

        self.add_task_to_indices(&uid, &related_to, &dependencies, parent_uid.as_deref());
    }

    /// Walk from `uid` up through parents, collecting ancestor UIDs (excluding `uid` itself).
    /// Stops on cycle or missing parent. Returns owned strings for callers that need to
    /// retain them beyond the borrow (e.g. pushing into a queue). For hot-path ancestor
    /// checks (filter loops), prefer an inline `&str` walk instead to avoid allocations.
    pub fn collect_ancestor_uids(&self, uid: &str) -> Vec<String> {
        let mut result = Vec::new();
        let mut curr = uid;
        let mut visited = HashSet::new();
        while let Some(p_uid) = self
            .get_task_ref(curr)
            .and_then(|t| t.parent_uid.as_deref())
        {
            if !visited.insert(p_uid) {
                break;
            }
            result.push(p_uid.to_string());
            curr = p_uid;
        }
        result
    }

    fn is_descendant_of(&self, descendant_uid: &str, ancestor_uid: &str) -> bool {
        let mut curr = descendant_uid;
        let mut visited = HashSet::new();
        while let Some(p_uid) = self
            .get_task_ref(curr)
            .and_then(|t| t.parent_uid.as_deref())
        {
            if p_uid == ancestor_uid {
                return true;
            }
            if !visited.insert(p_uid) {
                break;
            }
            curr = p_uid;
        }
        false
    }

    fn task_matches_path(
        &self,
        task: &Task,
        path_segments: &[String],
        is_relative: bool,
        context_uid: Option<&str>,
    ) -> bool {
        let target_summary =
            crate::model::parser::strip_quotes(path_segments.last().unwrap()).to_lowercase();
        let task_summary = task.summary.to_lowercase();

        if !task_summary.contains(&target_summary) {
            return false;
        }

        if is_relative {
            if let Some(ctx_uid) = context_uid {
                if !self.is_descendant_of(&task.uid, ctx_uid) {
                    return false;
                }
            } else {
                return false;
            }
        }

        if path_segments.len() <= 1 {
            return true;
        }

        let mut current_task = task;
        let mut segment_idx = path_segments.len().saturating_sub(2);
        let mut visited = std::collections::HashSet::new();

        while segment_idx < path_segments.len() {
            if let Some(p_uid) = &current_task.parent_uid {
                if !visited.insert(p_uid.clone()) {
                    return false;
                }
                if let Some(p_task) = self.get_task_ref(p_uid) {
                    let expected_summary =
                        crate::model::parser::strip_quotes(&path_segments[segment_idx])
                            .to_lowercase();
                    if crate::model::matcher::contains_ignore_case(
                        &p_task.summary,
                        &expected_summary,
                    ) {
                        if segment_idx == 0 {
                            break;
                        }
                        segment_idx -= 1;
                    }
                    current_task = p_task;
                } else {
                    return false;
                }
            } else {
                return false;
            }
        }

        true
    }

    pub fn resolve_dependency_ref(
        &self,
        reference: &str,
        context_uid: Option<&str>,
    ) -> Result<String, DependencyRefError> {
        self.resolve_dependency_ref_scoped(reference, context_uid, None)
    }

    /// Same as [`resolve_dependency_ref`], but fuzzy references (summaries,
    /// hierarchical paths, UID prefixes) only match tasks in the given
    /// collection hrefs, mirroring what autocomplete suggests. Exact known
    /// UIDs still resolve regardless of visibility.
    pub fn resolve_dependency_ref_scoped(
        &self,
        reference: &str,
        context_uid: Option<&str>,
        visible_hrefs: Option<&[String]>,
    ) -> Result<String, DependencyRefError> {
        // A calendar is matchable when it is not a system calendar and,
        // when a visibility scope is given, listed in it.
        let in_scope = |href: &str, is_system: bool| match visible_hrefs {
            Some(visible) => !is_system && visible.iter().any(|h| h == href),
            None => !is_system,
        };
        let clean_ref = reference
            .trim_start_matches("[[")
            .trim_end_matches("]]")
            .trim();

        let is_relative = clean_ref.starts_with('+');
        let path_str = if is_relative {
            clean_ref[1..].trim()
        } else {
            clean_ref
        };

        let path_segments = crate::model::parser::split_path_respecting_quotes(path_str);
        if path_segments.is_empty() {
            return Err(DependencyRefError::Empty);
        }

        if path_segments.len() == 1 {
            let single_ref = crate::model::parser::strip_quotes(&path_segments[0]);
            if self.index.contains_key(&single_ref) {
                return Ok(single_ref);
            }
        }

        // A short UID prefix is the most specific form of reference: the app
        // itself serializes dep:/rel: as 8-char UID prefixes, while a quoted
        // summary can legitimately contain that same UID text verbatim (e.g.
        // a pasted task line kept as-is). UID-prefix matches therefore take
        // priority over fuzzy summary matches, so a unique UID prefix is
        // never turned into an ambiguous reference.
        let mut matches = Vec::new();

        if path_segments.len() == 1 {
            let single_ref = crate::model::parser::strip_quotes(&path_segments[0]);
            for (href, map) in &self.calendars {
                let is_system = crate::storage::is_system_calendar(href);
                if !in_scope(href, is_system) {
                    continue;
                }
                for (uid, task) in map {
                    if uid.starts_with(&single_ref) {
                        matches.push(task.clone());
                    }
                }
            }
        }

        if matches.is_empty() {
            for (href, map) in &self.calendars {
                let is_system = crate::storage::is_system_calendar(href);

                for task in map.values() {
                    if in_scope(href, is_system)
                        && self.task_matches_path(task, &path_segments, is_relative, context_uid)
                    {
                        matches.push(task.clone());
                    }
                }
            }
        }

        // Fallback: if path splitting on ':' produced multiple segments but found
        // no hierarchical match, the ':' may be part of the task summary itself
        // (quotes were stripped before reaching us). Retry treating the full
        // string as a single segment.
        let mut fell_back = false;
        if matches.is_empty() && path_segments.len() > 1 {
            fell_back = true;
            let single = crate::model::parser::strip_quotes(path_str);
            for (href, map) in &self.calendars {
                let is_system = crate::storage::is_system_calendar(href);
                for (uid, task) in map {
                    if in_scope(href, is_system)
                        && (uid.starts_with(&single)
                            || crate::model::matcher::contains_ignore_case(&task.summary, &single))
                    {
                        matches.push(task.clone());
                    }
                }
            }
        }

        matches.sort_by_key(|t| t.uid.clone());
        matches.dedup_by(|a, b| a.uid == b.uid);

        if matches.len() == 1 {
            return Ok(matches[0].uid.clone());
        }

        if matches.len() > 1 {
            let target_summary = if fell_back {
                crate::model::parser::strip_quotes(path_str).to_lowercase()
            } else {
                crate::model::parser::strip_quotes(path_segments.last().unwrap()).to_lowercase()
            };
            let exact_matches: Vec<_> = matches
                .iter()
                .filter(|t| t.summary.to_lowercase() == target_summary)
                .collect();
            if exact_matches.len() == 1 {
                return Ok(exact_matches[0].uid.clone());
            }

            let match_summaries: Vec<String> = matches.iter().map(|t| t.summary.clone()).collect();
            return Err(DependencyRefError::Ambiguous {
                reference: clean_ref.to_string(),
                matches: match_summaries,
            });
        }

        Err(DependencyRefError::NotFound {
            reference: clean_ref.to_string(),
        })
    }

    /// Walk a wiki-link path, creating missing pages along the way.
    /// Caller should have already tried `resolve_dependency_ref` for the fast
    /// path (existing resolution) and ambiguous-error handling.
    /// Returns (final_uid, create_actions). If the path is empty, final_uid is empty.
    pub fn walk_or_create_wiki_path(
        &mut self,
        clean_title: &str,
        context_uid: Option<&str>,
        context_is_journal: bool,
        tag_aliases: &HashMap<String, Vec<String>>,
        def_time: Option<chrono::NaiveTime>,
        fallback_href: Option<String>,
    ) -> (String, Vec<crate::journal::Action>) {
        let is_relative = clean_title.starts_with('+');
        let path_str = if is_relative {
            clean_title[1..].trim()
        } else {
            clean_title
        };
        let path_segments = crate::model::parser::split_path_respecting_quotes(path_str);
        if path_segments.is_empty() {
            return (String::new(), Vec::new());
        }

        let mut current_parent_uid: Option<String> = if is_relative {
            context_uid.map(|s| s.to_string())
        } else {
            None
        };
        let mut final_uid = String::new();
        let mut actions = Vec::new();

        for (i, segment) in path_segments.iter().enumerate() {
            let seg_clean = crate::model::parser::strip_quotes(segment);

            let mut found_uid: Option<String> = None;
            'search: for (href, map) in &self.calendars {
                if crate::storage::is_system_calendar(href) {
                    continue;
                }
                for (uid, t) in map {
                    if t.parent_uid == current_parent_uid
                        && t.summary.eq_ignore_ascii_case(&seg_clean)
                    {
                        found_uid = Some(uid.clone());
                        break 'search;
                    }
                }
            }

            if let Some(uid) = found_uid {
                current_parent_uid = Some(uid.clone());
                if i == path_segments.len() - 1 {
                    final_uid = uid;
                }
            } else {
                let mut new_task = crate::model::Task::new(&seg_clean, tag_aliases, def_time);
                if context_is_journal {
                    // A wiki page is a standard journal page; it only becomes a
                    // note when explicitly tagged with `is:note`.
                    new_task.is_journal = true;
                }
                new_task.parent_uid = current_parent_uid.clone();

                let target_href = if let Some(p_uid) = &current_parent_uid {
                    self.get_task_ref(p_uid).map(|t| t.calendar_href.clone())
                } else {
                    None
                }
                .or_else(|| fallback_href.clone())
                .unwrap_or_else(|| crate::storage::LOCAL_CALENDAR_HREF.to_string());
                new_task.calendar_href = target_href;

                let uid = new_task.uid.clone();
                self.add_task(new_task.clone());
                actions.push(crate::journal::Action::Create(new_task));

                current_parent_uid = Some(uid.clone());
                if i == path_segments.len() - 1 {
                    final_uid = uid;
                }
            }
        }

        (final_uid, actions)
    }

    /// Candidate tasks for a `dep:`/`rel:`/`parent:` reference, as
    /// (uid, summary, calendar href) tuples, best matches first. Used to
    /// build ambiguity warnings; pass a visibility scope to get the same
    /// candidate set the scoped resolver would accept.
    pub fn get_dependency_candidates(
        &self,
        reference: &str,
        context_uid: Option<&str>,
        visible_hrefs: Option<&[String]>,
    ) -> Vec<(String, String, String)> {
        let clean_ref = reference
            .trim_start_matches("[[")
            .trim_end_matches("]]")
            .trim();

        let is_relative = clean_ref.starts_with('+');
        let path_str = if is_relative {
            clean_ref[1..].trim()
        } else {
            clean_ref
        };

        let path_segments = crate::model::parser::split_path_respecting_quotes(path_str);
        if path_segments.is_empty() {
            return Vec::new();
        }

        // Mirror the resolver: UID-prefix matches take priority over fuzzy
        // summary matches, so a quoted summary containing UID text verbatim
        // does not surface as an extra candidate.
        let mut matches = Vec::new();

        let in_scope = |href: &str, is_system: bool| match visible_hrefs {
            Some(visible) => !is_system && visible.iter().any(|h| h == href),
            None => !is_system,
        };

        if path_segments.len() == 1 {
            let single_ref = crate::model::parser::strip_quotes(&path_segments[0]);
            for (href, map) in &self.calendars {
                let is_system = crate::storage::is_system_calendar(href);
                if !in_scope(href, is_system) {
                    continue;
                }
                for (uid, task) in map {
                    if uid.starts_with(&single_ref) {
                        matches.push((uid.clone(), task.summary.clone(), href.clone()));
                    }
                }
            }
        }

        if matches.is_empty() {
            for (href, map) in &self.calendars {
                let is_system = crate::storage::is_system_calendar(href);
                for (uid, task) in map {
                    if in_scope(href, is_system)
                        && self.task_matches_path(task, &path_segments, is_relative, context_uid)
                    {
                        matches.push((uid.clone(), task.summary.clone(), href.clone()));
                    }
                }
            }
        }

        let target_summary =
            crate::model::parser::strip_quotes(path_segments.last().unwrap()).to_lowercase();
        // Precompute the lowercase summary and the starts-with flag once per candidate,
        // instead of calling .to_lowercase() on every comparator invocation during sort.
        let mut keyed: Vec<(String, String, String, bool)> = matches
            .into_iter()
            .map(|(uid, summary, href)| {
                let starts =
                    crate::model::matcher::starts_with_ignore_case(&summary, &target_summary);
                (uid, summary, href, starts)
            })
            .collect();
        keyed.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| a.1.cmp(&b.1)));
        let mut matches: Vec<(String, String, String)> = keyed
            .into_iter()
            .map(|(uid, summary, href, _)| (uid, summary, href))
            .collect();
        matches.dedup_by(|a, b| a.0 == b.0);
        matches
    }

    /// Resolve a list of human-readable dependency/relation references into UIDs,
    /// emitting warnings for ambiguous or unresolved references and auto-healing
    /// references that point into the trash/recovery calendars.
    fn resolve_ref_list(
        &self,
        refs: &[String],
        context_uid: &str,
        rel_type: &str,
        visible_hrefs: Option<&[String]>,
        warnings: &mut Vec<DependencyWarning>,
    ) -> Vec<String> {
        let mut resolved = Vec::new();
        for r in refs {
            let uid = if r.len() == 36 && uuid::Uuid::parse_str(r).is_ok() {
                r.clone()
            } else {
                match self.resolve_dependency_ref_scoped(r, Some(context_uid), visible_hrefs) {
                    Ok(resolved_uid) => resolved_uid,
                    Err(_) => {
                        let candidates =
                            self.get_dependency_candidates(r, Some(context_uid), visible_hrefs);
                        if candidates.len() > 1 {
                            warnings.push(DependencyWarning::Ambiguous {
                                raw: r.clone(),
                                source_task_uid: context_uid.to_string(),
                                relation_type: rel_type.to_string(),
                                candidates,
                            });
                        } else {
                            warnings.push(DependencyWarning::NotFound { raw: r.clone() });
                        }
                        r.clone()
                    }
                }
            };

            // Auto-heal: strip references that point to trashed/recovered tasks
            if let Some(t) = self.get_task_ref(&uid)
                && crate::storage::is_system_calendar(&t.calendar_href)
            {
                continue;
            }

            resolved.push(uid);
        }
        resolved.sort();
        resolved.dedup();
        resolved
    }

    pub fn resolve_dependencies(&self, task: &mut Task) -> Vec<DependencyWarning> {
        self.resolve_dependencies_impl(task, None)
    }

    /// Like [`resolve_dependencies`], but fuzzy references only resolve within
    /// the given collection hrefs, matching what the autocomplete offered.
    pub fn resolve_dependencies_scoped(
        &self,
        task: &mut Task,
        visible_hrefs: &[String],
    ) -> Vec<DependencyWarning> {
        self.resolve_dependencies_impl(task, Some(visible_hrefs))
    }

    fn resolve_dependencies_impl(
        &self,
        task: &mut Task,
        visible_hrefs: Option<&[String]>,
    ) -> Vec<DependencyWarning> {
        let mut warnings = Vec::new();
        task.dependencies = self.resolve_ref_list(
            &task.dependencies,
            &task.uid,
            "dep",
            visible_hrefs,
            &mut warnings,
        );
        task.related_to = self.resolve_ref_list(
            &task.related_to,
            &task.uid,
            "rel",
            visible_hrefs,
            &mut warnings,
        );

        // Resolve a raw `parent:` reference (summary, short UID or wiki path)
        // into a real parent UID. Values that already are known task UIDs —
        // including full UUIDs of parents absent from this store — pass
        // untouched so remote-only parents survive. Like dep:/rel:, a
        // reference that cannot be resolved is kept as-is with a warning
        // instead of destroying data; references that would create a cycle
        // or a self-parenting are likewise left unresolved.
        if let Some(raw) = task.parent_uid.clone()
            && !self.index.contains_key(&raw)
            && !(raw.len() == 36 && uuid::Uuid::parse_str(&raw).is_ok())
        {
            let resolved = self.resolve_dependency_ref_scoped(&raw, Some(&task.uid), visible_hrefs);
            let valid = resolved
                .as_ref()
                .ok()
                .filter(|p_uid| **p_uid != task.uid && !self.is_descendant_of(p_uid, &task.uid))
                .cloned();
            match valid {
                Some(p_uid) => task.parent_uid = Some(p_uid),
                None => {
                    // An Ok-but-rejected resolution is a cycle; only an Err
                    // leaves candidate matches worth reporting.
                    let candidates = if resolved.is_ok() {
                        Vec::new()
                    } else {
                        self.get_dependency_candidates(&raw, Some(&task.uid), visible_hrefs)
                    };
                    warnings.push(DependencyWarning::InvalidParent { raw, candidates });
                }
            }
        }
        warnings
    }

    /// Update an existing task or insert it if missing. This method attempts to handle
    /// moves between calendars by checking the uid index and adjusting maps accordingly.
    pub fn update_or_add_task(&mut self, mut task: Task) {
        let tag_aliases = Config::tag_aliases(self.ctx.as_ref());
        task.extract_transient_metadata(&tag_aliases);
        let href = task.calendar_href.clone();
        let uid = task.uid.clone();
        let related_to = task.related_to.clone();
        let dependencies = task.dependencies.clone();
        let parent_uid = task.parent_uid.clone();
        if let Some(existing_href) = self.index.get(&uid) {
            if existing_href == &href {
                if let Some(map) = self.calendars.get_mut(&href) {
                    if let Some(old) = map.insert(uid.clone(), task) {
                        self.remove_task_from_indices(&old);
                    }
                } else {
                    self.calendars
                        .entry(href.clone())
                        .or_default()
                        .insert(uid.clone(), task);
                }
            } else {
                // Task was moved between calendars: remove from old map and insert in new
                let existing_href_clone = existing_href.clone();
                if let Some(map) = self.calendars.get_mut(&existing_href_clone)
                    && let Some(old) = map.remove(&uid)
                {
                    self.remove_task_from_indices(&old);
                }
                self.index.insert(uid.clone(), href.clone());
                self.calendars
                    .entry(href.clone())
                    .or_default()
                    .insert(uid.clone(), task);
            }
        } else {
            // New task
            self.index.insert(uid.clone(), href.clone());
            self.calendars
                .entry(href.clone())
                .or_default()
                .insert(uid.clone(), task);
        }
        self.add_task_to_indices(&uid, &related_to, &dependencies, parent_uid.as_deref());
    }

    /// Remove all tasks and indices from the store.
    pub fn clear(&mut self) {
        self.calendars.clear();
        self.index.clear();
        self.related_from_index.clear();
        self.blocking_index.clear();
        self.children_index.clear();
    }

    /// Remove an entire calendar from the store and drop related index entries.
    pub fn remove(&mut self, calendar_href: &str) {
        if let Some(tasks_map) = self.calendars.remove(calendar_href) {
            for uid in tasks_map.keys() {
                self.index.remove(uid);
            }
        }
        self.rebuild_relation_index();
    }

    /// Get a mutable reference to a task together with its calendar href.
    /// Returns None if the uid is not present or index is inconsistent (auto-fix).
    pub fn get_task_mut(&mut self, uid: &str) -> Option<(&mut Task, String)> {
        let href = self.index.get(uid)?.clone();
        if let Some(map) = self.calendars.get_mut(&href)
            && let Some(task) = map.get_mut(uid)
        {
            return Some((task, href));
        }
        // Index pointed to a non-existent entry; clean it up.
        self.index.remove(uid);
        None
    }

    /// Immutable reference by uid (O(1)).
    pub fn get_task_ref(&self, uid: &str) -> Option<&Task> {
        let href = self.index.get(uid)?;
        self.calendars.get(href).and_then(|map| map.get(uid))
    }

    /// O(1) delete a task and return (task, calendar_href) on success.
    /// Relation indices are rebuilt afterwards.
    pub fn delete_task(&mut self, uid: &str) -> Option<(Task, String)> {
        let href = self.index.get(uid)?.clone();
        if let Some(map) = self.calendars.get_mut(&href)
            && let Some(task) = map.remove(uid)
        {
            self.index.remove(uid);
            self.remove_task_from_indices(&task);
            return Some((task, href));
        }
        None
    }

    /// Evaluates retention settings and safely moves a task to the local trash.
    /// Returns (OriginalDeletedTask, Option<NewTrashedTask>).
    pub fn soft_delete_task(
        &mut self,
        uid: &str,
        retention_days: u32,
    ) -> Option<(Task, Option<Task>)> {
        let is_already_trash = self
            .get_task_ref(uid)
            .map(|t| t.calendar_href == crate::storage::LOCAL_TRASH_HREF)
            .unwrap_or(false);
        if retention_days == 0 || is_already_trash {
            let (deleted, _) = self.delete_task(uid)?;
            Some((deleted, None))
        } else {
            self.calendars
                .entry(crate::storage::LOCAL_TRASH_HREF.to_string())
                .or_default();
            let (orig, mut updated) =
                self.move_task(uid, crate::storage::LOCAL_TRASH_HREF.to_string())?;
            let now_str = chrono::Utc::now().to_rfc3339();
            updated
                .unmapped_properties
                .retain(|p| p.key != "X-TRASHED-DATE" && p.key != "X-TRASHED-FROM");
            updated.unmapped_properties.push(crate::model::RawProperty {
                key: "X-TRASHED-DATE".to_string(),
                value: now_str,
                params: vec![],
            });
            updated.unmapped_properties.push(crate::model::RawProperty {
                key: "X-TRASHED-FROM".to_string(),
                value: orig.calendar_href.clone(),
                params: vec![],
            });
            self.update_or_add_task(updated.clone());
            Some((orig, Some(updated)))
        }
    }

    /// Extends soft_delete_task recursively to the entire sub-tree.
    pub fn soft_delete_task_tree(
        &mut self,
        root_uid: &str,
        retention_days: u32,
    ) -> Vec<(Task, Option<Task>)> {
        let mut uids = self.get_descendant_uids(root_uid);
        uids.push(root_uid.to_string());
        let mut results = Vec::new();
        for uid in uids {
            if let Some(res) = self.soft_delete_task(&uid, retention_days) {
                results.push(res);
            }
        }
        results
    }

    /// Moves a trashed task and its trash-resident sub-tree back out of the
    /// local trash, re-attaching every task to the calendar it was deleted
    /// from. `parent_uid` links are left untouched, so the sub-tree lands
    /// exactly where it was in the hierarchy. Returns one (original, updated,
    /// target_href) triple per restored task, in ancestor-first order.
    pub fn restore_task_tree(
        &mut self,
        root_uid: &str,
        config: &Config,
    ) -> Vec<(Task, Task, String)> {
        let trash_href = crate::storage::LOCAL_TRASH_HREF;
        if self
            .get_task_ref(root_uid)
            .map(|t| t.calendar_href != trash_href)
            .unwrap_or(true)
        {
            return Vec::new();
        }

        let mut uids = self.get_descendant_uids(root_uid);
        uids.push(root_uid.to_string());

        let mut moves = Vec::new();
        for uid in uids {
            let Some(t) = self.get_task_ref(&uid) else {
                continue;
            };
            if t.calendar_href != trash_href {
                continue;
            }
            let target = self.restore_target_href(&uid, config);
            let Some((orig, mut updated)) = self.move_task(&uid, target.clone()) else {
                continue;
            };
            updated
                .unmapped_properties
                .retain(|p| p.key != "X-TRASHED-DATE" && p.key != "X-TRASHED-FROM");
            self.update_or_add_task(updated.clone());
            moves.push((orig, updated, target));
        }
        moves
    }

    /// Picks the calendar a trashed task returns to: the origin recorded at
    /// delete time, then the parent's calendar (for tasks trashed before
    /// origins were recorded), then the default calendar, then the local one.
    fn restore_target_href(&self, uid: &str, config: &Config) -> String {
        let is_valid_target = |href: &str| {
            !crate::storage::is_system_calendar(href) && self.calendars.contains_key(href)
        };
        if let Some(t) = self.get_task_ref(uid)
            && let Some(prop) = t
                .unmapped_properties
                .iter()
                .find(|p| p.key == "X-TRASHED-FROM")
            && is_valid_target(&prop.value)
        {
            return prop.value.clone();
        }
        if let Some(t) = self.get_task_ref(uid)
            && let Some(parent_uid) = &t.parent_uid
            && let Some(parent) = self.get_task_ref(parent_uid)
            && is_valid_target(&parent.calendar_href)
        {
            return parent.calendar_href.clone();
        }
        if let Some(default) = &config.default_calendar
            && is_valid_target(default)
        {
            return default.clone();
        }
        crate::storage::LOCAL_CALENDAR_HREF.to_string()
    }

    /// Toggle convenience: Completed <-> NeedsAction (returns primary, optional secondary, reset children)
    pub fn toggle_task(&mut self, uid: &str) -> Option<(Task, Option<Task>, Vec<Task>)> {
        let current_status = self.get_task_ref(uid)?.status;
        let next_status = if current_status.is_done() {
            TaskStatus::NeedsAction
        } else {
            TaskStatus::Completed
        };
        self.set_status(uid, next_status, false)
    }

    /// Shift-Toggle convenience: Forces a relative completion shift
    pub fn toggle_task_shift(&mut self, uid: &str) -> Option<(Task, Option<Task>, Vec<Task>)> {
        let current_status = self.get_task_ref(uid)?.status;
        let next_status = if current_status.is_done() {
            TaskStatus::NeedsAction
        } else {
            TaskStatus::Completed
        };
        self.set_status(uid, next_status, true)
    }

    /// Set the status for a task. Special handling:
    /// - If the task is recurring and is being completed, `recycle` is invoked which may
    ///   return (history_snapshot, Some(next_instance)). Both are persisted to the store.
    /// - When recurring completion advances, descendants that were completed will be
    ///   reset to NeedsAction so the recurrence semantics remain coherent. The list of
    ///   reset children is returned for callers to persist/journal.
    pub fn set_status(
        &mut self,
        uid: &str,
        status: TaskStatus,
        shift_schedule: bool,
    ) -> Option<(Task, Option<Task>, Vec<Task>)> {
        let mut task_copy = self.get_task_ref(uid)?.clone();
        task_copy.sequence += 1;

        let is_permanent = task_copy.permanent;

        if is_permanent && status == TaskStatus::Completed {
            let mut duration_to_log = 0;
            if let Some(start_ts) = task_copy.last_started_at {
                let now = Utc::now().timestamp();
                if now > start_ts {
                    duration_to_log = (now - start_ts) as u64;
                }
                task_copy.last_started_at = None;
            } else {
                let config = Config::load(self.ctx.as_ref()).unwrap_or_default();
                let est = task_copy
                    .estimated_duration
                    .unwrap_or(config.default_duration_goal_mins);
                duration_to_log = (est as u64) * 60;
            }

            if duration_to_log > 0 {
                let end = Utc::now().timestamp();
                let start = end.saturating_sub(duration_to_log as i64);
                let session = crate::model::item::WorkSession { start, end };
                task_copy.add_session(session);
            }

            task_copy.status = TaskStatus::NeedsAction;
            task_copy.percent_complete = None;
            task_copy
                .unmapped_properties
                .retain(|p| p.key.to_uppercase() != "COMPLETED");

            self.update_or_add_task(task_copy.clone());
            return Some((task_copy, None, vec![]));
        }

        // If the task is recurring and we are completing it we may need to reset children
        let should_reset_children = task_copy.rrule.is_some() && status.is_done();

        // Model-level helper computes the primary (history or updated) and optional secondary
        let (primary, secondary) = task_copy.recycle(status, shift_schedule);

        // Save primary and secondary into the store (optimistic/instant UI update)
        self.update_or_add_task(primary.clone());

        if let Some(sec) = &secondary {
            self.update_or_add_task(sec.clone());
        }

        // Reset descendants if appropriate (recurrence completion path)
        let mut reset_children: Vec<Task> = Vec::new();

        if should_reset_children && secondary.is_some() {
            // Build adjacency (Parent -> [Children]) across all calendars
            let mut adjacency: HashMap<String, Vec<String>> = HashMap::new();
            for map in self.calendars.values() {
                for t in map.values() {
                    if let Some(p) = &t.parent_uid {
                        adjacency.entry(p.clone()).or_default().push(t.uid.clone());
                    }
                }
            }

            // BFS to discover all descendant UIDs
            let mut queue = vec![uid.to_string()];
            let mut descendants = HashSet::new();

            while let Some(parent) = queue.pop() {
                if let Some(children) = adjacency.get(&parent) {
                    for child_uid in children {
                        if descendants.insert(child_uid.clone()) {
                            queue.push(child_uid.clone());
                        }
                    }
                }
            }

            // Reset each done descendant to NeedsAction and persist. History
            // snapshots are completion records (X-CFAIT-HISTORY-OF), not live
            // tasks, so they must never be reset.
            for child_uid in descendants {
                if let Some((child, _)) = self.get_task_mut(&child_uid)
                    && child.status.is_done()
                    && !child
                        .unmapped_properties
                        .iter()
                        .any(|p| p.key == "X-CFAIT-HISTORY-OF")
                {
                    child.status = TaskStatus::NeedsAction;
                    child.percent_complete = None;
                    child
                        .unmapped_properties
                        .retain(|p| p.key.to_uppercase() != "COMPLETED");

                    let child_copy = child.clone();
                    self.update_or_add_task(child_copy.clone());
                    reset_children.push(child_copy);
                }
            }
        }

        Some((primary, secondary, reset_children))
    }

    /// End a recurring series: cap the RRULE at `UNTIL`=today and mark the
    /// master Completed in place. Unlike `set_status(Completed)`, this does
    /// NOT recycle — no history snapshot, no advance — because the user is
    /// done with the whole series, not with one occurrence. `UNTIL` is what
    /// other CalDAV clients understand, and marking the master done keeps it
    /// out of the active list instead of showing a stale overdue occurrence
    /// forever. Permanent tasks only get the UNTIL cap; they never complete.
    /// Returns the updated task, or None for non-recurring/already-done tasks.
    pub fn end_recurrence(&mut self, uid: &str) -> Option<Task> {
        let mut task = self.get_task_ref(uid)?.clone();
        if task.rrule.is_none() || task.status.is_done() {
            return None;
        }
        let today = chrono::Local::now().date_naive();
        if let Some(rr) = task.rrule.take() {
            task.rrule = Some(RecurrenceEngine::cap_rrule_until(&rr, today));
        }
        // Commit any running timer, as recycle() does before completing.
        if let Some(start_ts) = task.last_started_at {
            let now = Utc::now().timestamp();
            if now > start_ts {
                task.time_spent_seconds = task
                    .time_spent_seconds
                    .saturating_add((now - start_ts) as u64);
            }
            task.last_started_at = None;
        }
        if !task.permanent {
            task.percent_complete = Some(100);
            task.set_completion_date(Some(Utc::now()));
        }
        task.sequence += 1;
        self.update_or_add_task(task.clone());
        Some(task)
    }

    /// Mark a task InProcess and begin timing; bubble to parent tasks so the timer
    /// context is preserved. Returns the set of tasks that were updated.
    pub fn set_status_in_process(&mut self, uid: &str) -> Vec<Task> {
        let mut updated = Vec::new();
        let now = Utc::now().timestamp();
        let chain = std::iter::once(uid.to_string())
            .chain(self.collect_ancestor_uids(uid))
            .collect::<Vec<_>>();

        for current_uid in chain {
            if let Some((task, _)) = self.get_task_mut(&current_uid) {
                let mut changed = false;
                if task.status != TaskStatus::InProcess {
                    task.status = TaskStatus::InProcess;
                    changed = true;
                }
                if task.last_started_at.is_none() {
                    task.last_started_at = Some(now);
                    changed = true;
                }
                if changed {
                    task.sequence += 1;
                    updated.push(task.clone());
                }
            }
        }
        updated
    }

    /// Pause a task and all descendants (stop timing and record a session as appropriate).
    pub fn pause_task(&mut self, uid: &str) -> Vec<Task> {
        let mut updated = Vec::new();
        let now = Utc::now().timestamp();
        let mut all_uids = self.get_descendant_uids(uid);
        all_uids.insert(0, uid.to_string());

        for current_uid in all_uids {
            if let Some((task, _)) = self.get_task_mut(&current_uid) {
                let mut changed = false;
                if task.status == TaskStatus::InProcess {
                    task.status = TaskStatus::NeedsAction;
                    changed = true;
                }

                if let Some(start) = task.last_started_at {
                    if now > start {
                        let duration = (now - start) as u64;
                        task.time_spent_seconds = task.time_spent_seconds.saturating_add(duration);
                        if duration > 60 {
                            task.sessions
                                .push(crate::model::item::WorkSession { start, end: now });
                        }
                    }
                    task.last_started_at = None;
                    changed = true;
                }

                if changed {
                    task.sequence += 1;
                    updated.push(task.clone());
                }
            }
        }
        updated
    }

    /// Stop a running or paused task and its subtree; reset all time tracking data.
    pub fn stop_task(&mut self, uid: &str) -> Vec<Task> {
        let mut updated = Vec::new();
        let mut all_uids = self.get_descendant_uids(uid);
        all_uids.insert(0, uid.to_string());

        for current_uid in all_uids {
            if let Some((task, _)) = self.get_task_mut(&current_uid) {
                let mut changed = false;
                if task.status != TaskStatus::NeedsAction {
                    task.status = TaskStatus::NeedsAction;
                    changed = true;
                }
                if task.last_started_at.is_some() {
                    task.last_started_at = None;
                    changed = true;
                }
                if task.time_spent_seconds > 0 {
                    task.time_spent_seconds = 0;
                    changed = true;
                }
                if !task.sessions.is_empty() {
                    task.sessions.clear();
                    changed = true;
                }

                if changed {
                    task.sequence += 1;
                    updated.push(task.clone());
                }
            }
        }
        updated
    }

    /// Adjust priority by `delta` with sensible clamping. Delta semantics:
    /// positive -> increase importance (lower numeric), negative -> decrease importance.
    pub fn change_priority(&mut self, uid: &str, delta: i8, default_priority: u8) -> Option<Task> {
        if let Some((task, _)) = self.get_task_mut(uid) {
            // If priority is unset, use the default and then apply the delta in one atomic step.
            let mut p = task.priority as i16;
            if p == 0 {
                p = default_priority as i16;
            }

            if delta > 0 {
                p = (p - delta as i16).max(1);
            } else if delta < 0 {
                p = (p - delta as i16).min(9);
            }

            let new_p = p as u8;
            if task.priority == new_p {
                return None;
            }

            task.priority = new_p;
            task.sequence += 1;
            return Some(task.clone());
        }
        None
    }

    pub fn replace_dependency(
        &mut self,
        task_uid: &str,
        old_dep: &str,
        new_dep: String,
    ) -> Option<Task> {
        if let Some((task, _)) = self.get_task_mut(task_uid)
            && let Some(pos) = task.dependencies.iter().position(|d| d == old_dep)
        {
            task.dependencies[pos] = new_dep.clone();
            task.sequence += 1;
            let task_clone = task.clone();
            if let Some(list) = self.blocking_index.get_mut(old_dep) {
                list.retain(|u| u != task_uid);
            }
            self.blocking_index
                .entry(new_dep)
                .or_default()
                .push(task_uid.to_string());
            return Some(task_clone);
        }
        None
    }

    pub fn replace_relation(
        &mut self,
        task_uid: &str,
        old_rel: &str,
        new_rel: String,
    ) -> Option<Task> {
        if let Some((task, _)) = self.get_task_mut(task_uid)
            && let Some(pos) = task.related_to.iter().position(|r| r == old_rel)
        {
            task.related_to[pos] = new_rel.clone();
            task.sequence += 1;
            let task_clone = task.clone();
            if let Some(list) = self.related_from_index.get_mut(old_rel) {
                list.retain(|u| u != task_uid);
            }
            self.related_from_index
                .entry(new_rel)
                .or_default()
                .push(task_uid.to_string());
            return Some(task_clone);
        }
        None
    }

    /// Synchronizes a modified markdown tree back into the database.
    ///
    /// Returns `(actions, warnings, mints)`. A *mint* is a `(line_idx, uid)`
    /// pair for every input line that carried no `<!-- uid -->` tag and was
    /// therefore assigned a uid by this sync (fresh, or matched to an
    /// existing sibling by summary). Persistent editors use it to re-tag the
    /// buffer so the next save matches by uid instead of minting again.
    ///
    /// `tree_view` selects what the buffer is. A tree-view buffer (the tree
    /// editor, tree exports) is the whole tree — sub-page bodies expanded,
    /// unplaced sub-pages appended — so a line absent from it is an explicit
    /// deletion, exactly as before sub-pages collapsed. A document-view
    /// buffer (a journal page or task description editor) collapses sub-pages
    /// to single reference lines: a body-less sub-page line preserves the
    /// page's body, and sub-pages absent from the document are protected from
    /// the deletion pass.
    pub fn sync_tree_from_markdown(
        &mut self,
        root_uid: &str,
        markdown: &str,
        options: &SyncTreeOptions,
        is_journal: bool,
        tree_view: bool,
    ) -> Result<SyncTreeResult, String> {
        // Calendar guard: edit buffers carry a marker recording the calendar
        // system they were rendered under. If the setting changed since the
        // buffer was opened, refuse the save rather than misparsing its
        // dates under the new system. The marker is stripped either way so
        // it never persists into descriptions.
        let cleaned_markdown;
        let markdown: &str = {
            let cleaned = crate::model::calendar::check_markdown_buffer(markdown)?;
            cleaned_markdown = cleaned;
            cleaned_markdown.as_str()
        };
        let mut actions = Vec::new();
        let mut mints = Vec::new();
        let old_descendants = self.get_descendant_uids(root_uid);

        let root_calendar_href = if let Some(root) = self.get_task_ref(root_uid) {
            root.calendar_href.clone()
        } else {
            return Ok((actions, Vec::new(), mints));
        };

        let mut root_clone = self.get_task_ref(root_uid).unwrap().clone();
        // Uids pinned by a shadow line anywhere in the old tree. Removing a
        // pinned sub-page's reference line from the buffer is an explicit
        // deletion; a sub-page without a shadow was never part of this
        // document and must survive the save (see the deletion pass below).
        // Only a document-view buffer collapses sub-pages; a tree-view
        // buffer is the full tree, where absent always means deleted.
        let mut old_shadow_uids: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        if !tree_view {
            let mut shadow_sources = vec![root_clone.description.clone()];
            for d_uid in &old_descendants {
                if let Some(d) = self.get_task_ref(d_uid) {
                    shadow_sources.push(d.description.clone());
                }
            }
            for desc in shadow_sources {
                for line in desc.lines() {
                    if let Some((_, uid)) = crate::model::extractor::shadow_marker(line) {
                        old_shadow_uids.insert(uid.to_string());
                    }
                }
            }
        }
        let mut tree_media = std::collections::HashMap::new();
        tree_media.extend(root_clone.inline_media.clone());
        for d_uid in &old_descendants {
            if let Some(d) = self.get_task_ref(d_uid) {
                tree_media.extend(d.inline_media.clone());
            }
        }
        // A flat document (journal page or `is:flat`/`is:doc` task) is parsed
        // with journal rules: headers and plain list items stay prose.
        let flat_doc = is_journal || root_clone.flat;
        let (clean_desc, extracted) =
            crate::model::extractor::extract_markdown_tasks(markdown, flat_doc, &mut tree_media);

        let root_in_extracted = extracted
            .iter()
            .any(|ext| ext.parsed_existing_uid.as_deref() == Some(root_uid) || ext.uid == root_uid);

        let mut root_changed = false;
        if !root_in_extracted {
            // The journal root is serialized raw (no uid tag), so it never
            // appears in `extracted`. Only touch it when the description or
            // media actually changed, keeping no-op round-trips action-free
            // like the non-journal path. A plain task stores prose only:
            // the extracted shadow lines live on as child tasks, not as
            // text in the description. A flat document keeps its shadows.
            let stored_desc =
                crate::model::extractor::stored_description(&clean_desc, root_clone.is_flat_doc());
            root_changed =
                root_clone.description != stored_desc || root_clone.inline_media != tree_media;
            if root_changed {
                root_clone.description = stored_desc;
                crate::model::media::delete_dropped_spills(&root_clone.inline_media, &tree_media);
                root_clone.inline_media = tree_media;
                root_clone.sequence += 1;
            }
        }

        let mut active_uids = std::collections::HashSet::new();
        // For manual-sort parents, the buffer's line order is the new manual
        // order of that parent's children.
        let mut buffer_children: HashMap<String, Vec<String>> = HashMap::new();
        // Subtrees a document-view buffer intentionally omits: the collapsed
        // subtree of a sub-page present as a single reference line, and
        // unplaced sub-pages (parented outside this document). Neither may be
        // soft-deleted. A tree-view buffer is the full tree, so this stays
        // empty and absent always means deleted.
        let mut protected_uids: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        let mut tasks_to_update = Vec::new();
        let mut tasks_to_create = Vec::new();
        // Minted uid -> dedup-bound uid: the shadow lines written during
        // extraction carry the minted tag and must be rewritten to the task
        // the sync actually bound the line to.
        let mut rebound_uids: Vec<(String, String)> = Vec::new();

        let mut resolved_hrefs = HashMap::new();
        resolved_hrefs.insert(root_uid.to_string(), root_calendar_href.clone());

        let mut resolved_props: HashMap<String, (Vec<String>, Vec<String>, u8)> = HashMap::new();
        resolved_props.insert(
            root_uid.to_string(),
            (
                root_clone.categories.clone(),
                root_clone.locations.clone(),
                root_clone.priority,
            ),
        );

        for ext in extracted {
            let mut task_uid = ext.parsed_existing_uid.clone().unwrap_or(ext.uid.clone());

            // A sub-page re-pasted without a `<!-- uid -->` tag would otherwise mint a
            // fresh component on every save. Match an existing sibling by summary so
            // the round-trip is idempotent.
            if ext.parsed_existing_uid.is_none()
                && (ext.raw_text.contains("is:page")
                    || ext.raw_text.contains("is:journal")
                    || ext.raw_text.contains("is:flat")
                    || ext.raw_text.contains("is:doc"))
            {
                let parent = ext
                    .parent_uid
                    .clone()
                    .unwrap_or_else(|| root_uid.to_string());
                let probe = crate::model::Task::new(
                    &ext.raw_text,
                    options.aliases,
                    options.default_reminder_time,
                );
                if let Some(existing_uid) = self.find_child_uid_by_summary(&parent, &probe.summary)
                {
                    task_uid = existing_uid;
                    if task_uid != ext.uid {
                        rebound_uids.push((ext.uid.clone(), task_uid.clone()));
                    }
                }
            }

            // A `[[wiki link]]` line that names an existing task binds to it
            // instead of minting a duplicate: standard links search globally
            // ("jump to or create"), so the match is not limited to this
            // page's children. An unknown or ambiguous name falls through to
            // the create path below.
            if ext.parsed_existing_uid.is_none()
                && let Some(target) = wiki_link_target(&ext.raw_text)
                && let Some(existing_uid) = self.find_uid_by_summary(target)
            {
                task_uid = existing_uid;
                if task_uid != ext.uid {
                    rebound_uids.push((ext.uid.clone(), task_uid.clone()));
                }
            }

            // The line carried no uid tag, so this sync assigned it a uid. Report
            // it so a persistent editor can re-tag the line and keep matching by
            // uid on the next save.
            if ext.parsed_existing_uid.is_none() {
                mints.push((ext.line_idx, task_uid.clone()));
            }

            active_uids.insert(task_uid.clone());

            let p_uid_str = ext
                .parent_uid
                .clone()
                .unwrap_or_else(|| root_uid.to_string());
            if task_uid != root_uid {
                buffer_children
                    .entry(p_uid_str.clone())
                    .or_default()
                    .push(task_uid.clone());
            }
            let inherited_href = resolved_hrefs
                .get(&p_uid_str)
                .cloned()
                .unwrap_or_else(|| root_calendar_href.clone());

            let p_props = resolved_props.get(&p_uid_str).cloned();

            let parent_uid = if task_uid == root_uid {
                if let Some(t) = self.get_task_ref(&task_uid) {
                    t.parent_uid.clone()
                } else {
                    None
                }
            } else {
                Some(p_uid_str)
            };

            if let Some(existing) = self.get_task_ref(&task_uid) {
                let old_href = existing.calendar_href.clone();

                // Reconstruct the exact expected raw_text for the existing task:
                let mut expected_raw_text = existing.to_smart_string();
                // Mirror serialize_node: the leading dash is the list marker for
                // notes and journal pages, and the serializer strips it for both.
                if existing.is_note_like() {
                    if expected_raw_text.starts_with("- ") || expected_raw_text.starts_with("* ") {
                        expected_raw_text = expected_raw_text[2..].trim_start().to_string();
                    } else if expected_raw_text == "-" || expected_raw_text == "*" {
                        expected_raw_text = String::new();
                    }
                }
                if existing.calendar_href != root_calendar_href {
                    expected_raw_text.push_str(&format!(
                        " col:{}",
                        crate::model::parser::quote_value(&existing.calendar_href)
                    ));
                }
                let mut dep_str = String::new();
                let process_relations = |uids: &[String], prefix: &str, out: &mut String| {
                    for uid in uids {
                        if let Some(target_task) = self.get_task_ref(uid) {
                            if crate::storage::is_system_calendar(&target_task.calendar_href) {
                                continue;
                            }
                        } else {
                            continue;
                        }
                        let display_val = if uid.len() == 36 && uuid::Uuid::parse_str(uid).is_ok() {
                            &uid[..8]
                        } else {
                            uid
                        };
                        out.push_str(&format!(
                            " {}:{}",
                            prefix,
                            crate::model::parser::quote_value(display_val)
                        ));
                    }
                };
                process_relations(&existing.dependencies, "dep", &mut dep_str);
                process_relations(&existing.related_to, "rel", &mut dep_str);
                expected_raw_text.push_str(&dep_str);

                let mut clone = existing.clone();
                let mut actually_changed = false;

                // A pure `[[wiki link]]` reference line names this task and
                // carries no other tokens: it places the task in the document
                // without editing it. Re-parsing the line would reset every
                // field it does not carry (tags, dates, priority), wipe the
                // stored description, and bump the sequence on every save.
                // Keep the stored state untouched — the child owns its state;
                // the shadow only pins where it renders.
                let wiki_reference = ext.description.trim().is_empty()
                    && wiki_link_target(&ext.raw_text)
                        .is_some_and(|target| existing.summary.eq_ignore_ascii_case(target));

                if wiki_reference {
                    // stored deps/rels/target_collection untouched
                } else if expected_raw_text.trim() != ext.raw_text.trim() {
                    let preserved_alarms: Vec<_> = existing
                        .alarms
                        .iter()
                        .filter(|a| a.is_snooze() || a.acknowledged.is_some())
                        .cloned()
                        .collect();

                    clone.apply_smart_input(
                        &ext.raw_text,
                        options.aliases,
                        options.default_reminder_time,
                    );

                    clone.alarms.extend(preserved_alarms);

                    // The buffer serializes dep:/rel: tokens, so the line's
                    // own tokens are authoritative: replace instead of merge.
                    // apply_smart_input restores the saved relations when the
                    // input carries none (the single-line editor does not
                    // serialize them), which would resurrect a removed dep/rel
                    // on every save. ext.dependencies additionally carries the
                    // implicit numbered-list dependencies.
                    let dummy = crate::model::Task::new(
                        &ext.raw_text,
                        options.aliases,
                        options.default_reminder_time,
                    );
                    let mut new_deps = dummy.dependencies;
                    for dep in &ext.dependencies {
                        if !new_deps.contains(dep) {
                            new_deps.push(dep.clone());
                        }
                    }
                    clone.dependencies = new_deps;
                    clone.related_to = dummy.related_to;
                    actually_changed = true;
                } else {
                    let dummy = crate::model::Task::new(
                        &ext.raw_text,
                        options.aliases,
                        options.default_reminder_time,
                    );
                    let mut new_deps = dummy.dependencies;
                    for dep in &ext.dependencies {
                        if !new_deps.contains(dep) {
                            new_deps.push(dep.clone());
                        }
                    }
                    clone.dependencies = new_deps;
                    clone.related_to = dummy.related_to;
                    clone.target_collection = dummy.target_collection;
                }

                if wiki_reference {
                    // A pure reference line must not rewrite the body (see
                    // above). Unlike a collapsed sub-page, a plain task's
                    // subtree expands inline in the document, so no subtree
                    // protection is needed.
                    clone.description = existing.description.clone();
                    clone.inline_media = existing.inline_media.clone();
                } else if !tree_view && existing.is_journal && ext.description.trim().is_empty() {
                    // In a document-view buffer a sub-page serializes as a
                    // single reference line; its body is edited in its own
                    // editor. A body-less sub-page line must not wipe the
                    // page's document (or its inline media) — only a line
                    // carrying an indented block rewrites it — and its
                    // subtree is intentionally absent from the buffer, so
                    // exempt it from the deletion pass below. A tree-view
                    // buffer expands the body, so an empty one is a real
                    // edit, and deleting the child lines deletes the subtree.
                    clone.description = existing.description.clone();
                    clone.inline_media = existing.inline_media.clone();
                    protected_uids.extend(self.get_descendant_uids(&task_uid));
                } else {
                    // A plain task stores prose only; a flat document (journal
                    // page or `is:flat`/`is:doc` task) keeps its shadow lines
                    // (its description is the document).
                    clone.description = crate::model::extractor::stored_description(
                        &ext.description,
                        clone.is_flat_doc(),
                    );
                    clone.inline_media = ext.inline_media.clone();
                }
                if existing.is_journal {
                    // Journals are never notes: any `is:note` token in the
                    // line is a no-op, and legacy flags are cleaned here.
                    clone.is_note = false;
                } else if !wiki_reference {
                    clone.is_note = ext.is_note;
                }
                clone.parent_uid = parent_uid.clone();

                if wiki_reference {
                    // The typed checkbox of a freshly linked line is
                    // incidental: the child owns its state, so a reference
                    // must not reopen, pause, or complete the task it links.
                } else {
                    clone.apply_extracted_status(ext.status);
                    // Assign after the status side effects: the checkbox percent
                    // (e.g. `[/]` pause) is the user's explicit state and must not
                    // be clobbered by the NeedsAction cleanup above.
                    clone.percent_complete = ext.percent_complete;
                }

                let final_href = if let Some(target) = clone.target_collection.take() {
                    crate::model::resolve_collection(&target, options.calendars, &inherited_href)
                } else {
                    inherited_href.clone()
                };
                clone.calendar_href = final_href.clone();
                resolved_hrefs.insert(task_uid.clone(), final_href.clone());

                let mut test_existing = existing.clone();
                let mut test_clone = clone.clone();
                test_existing.sequence = 0;
                test_clone.sequence = 0;
                test_existing.etag = String::new();
                test_clone.etag = String::new();
                test_existing.href = String::new();
                test_clone.href = String::new();

                let _ = self.resolve_dependencies(&mut test_existing);
                let _ = self.resolve_dependencies(&mut test_clone);

                if test_existing.summary != test_clone.summary
                    || test_existing.description != test_clone.description
                    || test_existing.status != test_clone.status
                    || test_existing.priority != test_clone.priority
                    || test_existing.due != test_clone.due
                    || test_existing.dtstart != test_clone.dtstart
                    || test_existing.categories != test_clone.categories
                    || test_existing.locations != test_clone.locations
                    || test_existing.url != test_clone.url
                    || test_existing.geo != test_clone.geo
                    || test_existing.percent_complete != test_clone.percent_complete
                    || test_existing.is_note != test_clone.is_note
                    || test_existing.pinned != test_clone.pinned
                    || test_existing.flat != test_clone.flat
                    || test_existing.manual_block != test_clone.manual_block
                    || test_existing.permanent != test_clone.permanent
                    || test_existing.parent_uid != test_clone.parent_uid
                    || test_existing.dependencies != test_clone.dependencies
                    || test_existing.related_to != test_clone.related_to
                    || test_existing.calendar_href != test_clone.calendar_href
                    || actually_changed
                {
                    clone.sequence += 1;

                    if old_href != final_href {
                        actions.push(crate::journal::Action::Move(existing.clone(), final_href));
                    }
                    resolved_props.insert(
                        task_uid.clone(),
                        (
                            clone.categories.clone(),
                            clone.locations.clone(),
                            clone.priority,
                        ),
                    );
                    tasks_to_update.push(clone);
                } else {
                    resolved_props.insert(
                        task_uid.clone(),
                        (
                            existing.categories.clone(),
                            existing.locations.clone(),
                            existing.priority,
                        ),
                    );
                }
            } else {
                let mut new_task = crate::model::Task::new(
                    &ext.raw_text,
                    options.aliases,
                    options.default_reminder_time,
                );
                new_task.uid = task_uid.clone();
                // A plain task stores prose only; a flat document (journal
                // sub-page or `is:flat`/`is:doc` task) keeps its shadow lines
                // (its description is the document).
                new_task.description = crate::model::extractor::stored_description(
                    &ext.description,
                    new_task.is_flat_doc(),
                );
                new_task.inline_media = ext.inline_media;

                if let Some((p_cats, p_loc, p_prio)) = p_props {
                    new_task.inherit_properties(&p_cats, &p_loc, p_prio);
                }

                new_task.apply_extracted_status(ext.status);

                new_task.parent_uid = parent_uid;
                for dep in &ext.dependencies {
                    if !new_task.dependencies.contains(dep) {
                        new_task.dependencies.push(dep.clone());
                    }
                }

                let final_href = if let Some(target) = new_task.target_collection.take() {
                    crate::model::resolve_collection(&target, options.calendars, &inherited_href)
                } else {
                    inherited_href.clone()
                };
                new_task.calendar_href = final_href.clone();
                resolved_hrefs.insert(task_uid.clone(), final_href);

                // Journal components are never serialized with a checkbox and
                // are never notes, so `ext.is_note` is noise for them.
                if !new_task.is_journal {
                    new_task.is_note = ext.is_note;
                }
                new_task.percent_complete = ext.percent_complete;

                resolved_props.insert(
                    task_uid.clone(),
                    (
                        new_task.categories.clone(),
                        new_task.locations.clone(),
                        new_task.priority,
                    ),
                );

                tasks_to_create.push(new_task);
            }
        }

        // A sub-page absent from a document-view buffer is an explicit
        // deletion only when the old tree pinned it with a shadow line (the
        // user removed the link) or its parent is being deleted with it.
        // Unplaced sub-pages — parented through the Pages section, yank, or
        // `parent:` — were never part of this document: protect them and
        // their subtrees. A tree-view buffer is the full tree, so an absent
        // sub-page is an explicit deletion and nothing is protected here.
        // `old_descendants` is parent-before-child, so a parent's fate is
        // settled before its children are examined.
        if !tree_view {
            let old_descendants_set: std::collections::HashSet<&str> =
                old_descendants.iter().map(String::as_str).collect();
            for old_uid in &old_descendants {
                if active_uids.contains(old_uid) || protected_uids.contains(old_uid) {
                    continue;
                }
                let Some(old_task) = self.get_task_ref(old_uid) else {
                    continue;
                };
                if !old_task.is_journal {
                    continue;
                }
                let parent_deleted = old_task.parent_uid.as_ref().is_some_and(|p| {
                    old_descendants_set.contains(p.as_str())
                        && !active_uids.contains(p)
                        && !protected_uids.contains(p)
                });
                if !parent_deleted && !old_shadow_uids.contains(old_uid) {
                    protected_uids.insert(old_uid.clone());
                    protected_uids.extend(self.get_descendant_uids(old_uid));
                }
            }
        }

        // --- Validate dependencies atomically before mutating the store ---
        // The dedup rebind above may have re-pointed a pasted sub-page line
        // at an existing child; fix the shadow tags minted during
        // extraction so the stored descriptions match the bound tasks.
        for (minted, bound) in &rebound_uids {
            let from = format!("<!-- uid:{minted} -->");
            let to = format!("<!-- uid:{bound} -->");
            root_clone.description = root_clone.description.replace(&from, &to);
            for t in &mut tasks_to_update {
                t.description = t.description.replace(&from, &to);
            }
            for t in &mut tasks_to_create {
                t.description = t.description.replace(&from, &to);
            }
        }

        let mut all_warnings = Vec::new();
        if root_changed {
            all_warnings.extend(self.resolve_dependencies(&mut root_clone));
        }
        for t in &mut tasks_to_update {
            all_warnings.extend(self.resolve_dependencies(t));
        }
        for t in &mut tasks_to_create {
            all_warnings.extend(self.resolve_dependencies(t));
        }

        // Manual sort is decided by the parent's stored flag after this sync
        // applies; remember which parents were manual before so that a
        // removed `sort:manual` token clears the stale child positions.
        let mut manual_uids: Vec<&str> = buffer_children.keys().map(String::as_str).collect();
        manual_uids.push(root_uid);
        let pre_apply_manual: HashMap<String, bool> = manual_uids
            .iter()
            .map(|uid| {
                (
                    uid.to_string(),
                    self.get_task_ref(uid).is_some_and(|t| t.manual_sort),
                )
            })
            .collect();

        // --- All safe, apply to store ---
        if root_changed {
            actions.push(crate::journal::Action::Update(root_clone.clone()));
            self.update_or_add_task(root_clone);
        }

        for t in tasks_to_update {
            actions.push(crate::journal::Action::Update(t.clone()));
            self.update_or_add_task(t);
        }
        for t in tasks_to_create {
            actions.push(crate::journal::Action::Create(t.clone()));
            self.add_task(t);
        }

        // Soft-delete missing descendants: a line absent from the buffer is
        // an explicit deletion (sub-pages included). Protected subtrees are
        // exempt in document view: a collapsed sub-page's body is edited in
        // its own editor, and unplaced sub-pages were never part of this
        // document. System-calendar components (trash / recovery) are also
        // exempt: they are not serialized into the tree but keep their parent
        // link, and re-deleting them here would hard-delete them and bypass
        // retention.
        for old_uid in old_descendants {
            if !active_uids.contains(&old_uid) && !protected_uids.contains(&old_uid) {
                if let Some(old_task) = self.get_task_ref(&old_uid)
                    && crate::storage::is_system_calendar(&old_task.calendar_href)
                {
                    continue;
                }
                if let Some((deleted, trashed_opt)) =
                    self.soft_delete_task(&old_uid, options.trash_retention_days)
                {
                    actions.push(crate::journal::Action::Delete(deleted));
                    if let Some(trashed) = trashed_opt {
                        actions.push(crate::journal::Action::Create(trashed));
                    }
                }
            }
        }

        // --- Manual sort: the buffer's line order is the new manual order ---
        // A parent that lost its manual flag has its children's positions
        // cleared. A parent that kept it and whose buffer holds every current
        // non-system child gets ascending positions in line order; a partial
        // buffer (document view with unplaced sub-pages) is left untouched.
        for (uid, was_manual) in &pre_apply_manual {
            if !was_manual {
                continue;
            }
            let still_manual = self.get_task_ref(uid).is_some_and(|t| t.manual_sort);
            if still_manual {
                continue; // reassignment handled below
            }
            let child_uids: Vec<String> = self.children_index.get(uid).cloned().unwrap_or_default();
            for child_uid in child_uids {
                if let Some(t) = self.get_task_ref(&child_uid)
                    && !crate::storage::is_system_calendar(&t.calendar_href)
                    && !t.sort_position.is_empty()
                {
                    let mut clone = t.clone();
                    clone.sort_position = String::new();
                    clone.sequence += 1;
                    actions.push(crate::journal::Action::Update(clone.clone()));
                    self.update_or_add_task(clone);
                }
            }
        }
        for (parent_uid, buffer_uids) in &buffer_children {
            let Some(parent) = self.get_task_ref(parent_uid) else {
                continue;
            };
            if !parent.manual_sort {
                continue;
            }
            let current: Vec<String> = self
                .children_index
                .get(parent_uid)
                .map(|children| {
                    children
                        .iter()
                        .filter(|uid| {
                            self.get_task_ref(uid).is_some_and(|t| {
                                !crate::storage::is_system_calendar(&t.calendar_href)
                            })
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            let buffer_set: HashSet<&str> = buffer_uids.iter().map(String::as_str).collect();
            if !current.iter().all(|uid| buffer_set.contains(uid.as_str())) {
                // The buffer does not hold every child of this parent, so its
                // line order is not a complete reordering.
                continue;
            }
            let target: Vec<String> = buffer_uids
                .iter()
                .filter(|uid| current.iter().any(|c| c == *uid))
                .cloned()
                .collect();
            let mut current_tasks: Vec<Task> = current
                .iter()
                .filter_map(|uid| self.get_task_ref(uid).cloned())
                .collect();
            current_tasks.sort_by(|a, b| a.compare_manual_sort(b));
            let current_order: Vec<String> = current_tasks.drain(..).map(|t| t.uid).collect();
            if target == current_order {
                continue;
            }
            let positions = crate::model::fractional::fractional_positions(target.len());
            for (uid, pos) in target.iter().zip(&positions) {
                let Some(t) = self.get_task_ref(uid) else {
                    continue;
                };
                if t.sort_position == *pos {
                    continue;
                }
                let mut clone = t.clone();
                clone.sort_position = pos.clone();
                clone.sequence += 1;
                actions.push(crate::journal::Action::Update(clone.clone()));
                self.update_or_add_task(clone);
            }
        }

        Ok((actions, all_warnings, mints))
    }

    /// Find a child of `parent_uid` whose summary matches `summary`, returning its
    /// uid. Used to make re-parsing of sub-pages idempotent: a sub-page pasted
    /// without a `<!-- uid -->` tag would otherwise mint a fresh component on every
    /// save.
    fn find_child_uid_by_summary(&self, parent_uid: &str, summary: &str) -> Option<String> {
        self.children_index.get(parent_uid).and_then(|children| {
            children
                .iter()
                .find(|uid| self.get_task_ref(uid).is_some_and(|t| t.summary == summary))
                .cloned()
        })
    }

    /// If `raw` is exactly a `[[wiki link]]` whose target resolves to a single
    /// existing task, return the input re-escaped as `\[[...]]` so that
    /// creating a task from it stores the link as a literal, clickable title
    /// instead of being reduced to its target. Returns `None` when the input
    /// is not a pure link, or the target is missing or ambiguous — the caller
    /// then creates the task from the input as-is.
    pub fn escape_pure_wiki_link(&self, raw: &str) -> Option<String> {
        let target = wiki_link_target(raw)?;
        self.find_uid_by_summary(target)?;
        Some(format!("\\{}", raw))
    }

    /// Find the task whose summary matches `summary` (case-insensitive, exact),
    /// searching every non-system calendar. Returns `None` when nothing or
    /// several tasks match: an ambiguous name must fall through to the create
    /// path, never silently bind (the spec's "ambiguous links are never
    /// auto-created").
    fn find_uid_by_summary(&self, summary: &str) -> Option<String> {
        let mut match_uid = None;
        for (href, map) in &self.calendars {
            if crate::storage::is_system_calendar(href) {
                continue;
            }
            for t in map.values() {
                if !t.summary.eq_ignore_ascii_case(summary) {
                    continue;
                }
                if match_uid.is_some() {
                    return None;
                }
                match_uid = Some(t.uid.clone());
            }
        }
        match_uid
    }

    /// Deep-duplicate a task and all its descendants.
    /// Returns the list of cloned tasks (with new UIDs and remapped relations) for persistence.
    /// Returns a list of all descendant UIDs for a given root.
    pub fn get_descendant_uids(&self, root_uid: &str) -> Vec<String> {
        let mut descendants = Vec::new();
        let mut queue: Vec<&str> = vec![root_uid];

        let mut visited: HashSet<&str> = HashSet::new();
        while let Some(curr) = queue.pop() {
            if !visited.insert(curr) {
                continue;
            }
            if curr != root_uid {
                descendants.push(curr.to_string());
            }
            if let Some(children) = self.children_index.get(curr) {
                queue.extend(children.iter().map(|s| s.as_str()));
            }
        }
        descendants
    }

    pub fn duplicate_task_tree(&mut self, root_uid: &str) -> Vec<Task> {
        let mut new_tasks = Vec::new();
        let mut uid_map = HashMap::new(); // old -> new
        let mut descendants = self.get_descendant_uids(root_uid);
        descendants.insert(0, root_uid.to_string());

        for old_uid in &descendants {
            if let Some(t) = self.get_task_ref(old_uid) {
                let mut clone = t.clone();
                let new_uid = uuid::Uuid::new_v4().to_string();
                uid_map.insert(old_uid.clone(), new_uid.clone());

                clone.uid = new_uid;
                clone.href = String::new();
                clone.etag = String::new();
                clone.status = crate::model::TaskStatus::NeedsAction;
                clone.percent_complete = None;
                clone.time_spent_seconds = 0;
                clone.last_started_at = None;
                clone.sessions.clear();
                clone
                    .unmapped_properties
                    .retain(|p| p.key != "COMPLETED" && p.key != "CREATED");
                clone
                    .alarms
                    .retain(|a| !a.is_snooze() && a.acknowledged.is_none());

                // Visually differentiate the root clone
                if old_uid == root_uid {
                    clone.summary = format!("{} (Copy)", clone.summary);
                }

                new_tasks.push(clone);
            }
        }

        // Second pass: remap intra-tree relations
        for t in &mut new_tasks {
            if let Some(p) = &t.parent_uid
                && let Some(new_p) = uid_map.get(p)
            {
                t.parent_uid = Some(new_p.clone());
            }
            let old_deps = std::mem::take(&mut t.dependencies);
            for d in old_deps {
                if let Some(new_d) = uid_map.get(&d) {
                    t.dependencies.push(new_d.clone());
                } else {
                    t.dependencies.push(d); // Maintain external blockers
                }
            }
            let old_rels = std::mem::take(&mut t.related_to);
            for r in old_rels {
                if let Some(new_r) = uid_map.get(&r) {
                    t.related_to.push(new_r.clone());
                } else {
                    t.related_to.push(r);
                }
            }
        }

        for t in &new_tasks {
            self.update_or_add_task(t.clone());
        }

        new_tasks
    }

    /// Set or unset a parent relationship for a task.
    pub fn set_parent(
        &mut self,
        child_uid: &str,
        parent_uid: Option<String>,
    ) -> Result<Task, &'static str> {
        if let Some(p_uid) = &parent_uid {
            if p_uid == child_uid {
                return Err(Box::leak(
                    rust_i18n::t!("error_cannot_be_child_of_self")
                        .into_owned()
                        .into_boxed_str(),
                ));
            }
            if self.is_descendant_of(p_uid, child_uid) {
                return Err("Cycle detected: Cannot set a task as a child of its own descendant");
            }
        }

        // Get old parent uid before mutating
        let old_parent_uid = self
            .get_task_ref(child_uid)
            .and_then(|t| t.parent_uid.clone());

        // Update children_index before mutating task
        if let Some(old_parent) = old_parent_uid
            && let Some(list) = self.children_index.get_mut(&old_parent)
        {
            list.retain(|u| u != child_uid);
            if list.is_empty() {
                self.children_index.remove(&old_parent);
            }
        }

        let new_parent_uid = parent_uid.clone();

        if let Some((task, _)) = self.get_task_mut(child_uid) {
            task.parent_uid = parent_uid;
            task.sequence += 1;
            let result = Ok(task.clone());

            // Add to new parent's children index after the borrow ends
            if let Some(p_uid) = new_parent_uid {
                self.children_index
                    .entry(p_uid)
                    .or_default()
                    .push(child_uid.to_string());
            }

            return result;
        }
        Err(Box::leak(
            rust_i18n::t!("error_task_not_found")
                .into_owned()
                .into_boxed_str(),
        ))
    }

    /// Move a task up or down within its sibling group when the parent uses
    /// manual sorting. Self-heals the parent's manual flag, rewrites the
    /// moved task's `sort_position` with a fractional midpoint, and falls
    /// back to reassigning the whole sibling list when the key gap is
    /// exhausted. Returns the journal actions (usually a single Update).
    pub fn move_manual_node(&mut self, uid: &str, up: bool) -> Vec<JournalAction> {
        let mut actions = Vec::new();

        // Roots have no sibling group to move in.
        let Some(task) = self.get_task_ref(uid) else {
            return actions;
        };
        if crate::storage::is_system_calendar(&task.calendar_href) {
            return actions;
        }
        let Some(parent_uid) = task.parent_uid.clone() else {
            return actions;
        };
        let Some(parent) = self.get_task_ref(&parent_uid).cloned() else {
            return actions;
        };

        // An explicit manual move turns the parent's sorting manual.
        if !parent.manual_sort
            && let Some((p, _)) = self.get_task_mut(&parent_uid)
        {
            p.manual_sort = true;
            p.sequence += 1;
            actions.push(JournalAction::Update(p.clone()));
        }

        // Siblings in manual display order: positioned children first (by
        // key), unpositioned children last (by summary/uid).
        let mut siblings: Vec<Task> = self
            .children_index
            .get(&parent_uid)
            .map(|children| {
                children
                    .iter()
                    .filter_map(|c| self.get_task_ref(c).cloned())
                    .filter(|t| !crate::storage::is_system_calendar(&t.calendar_href))
                    .collect()
            })
            .unwrap_or_default();
        siblings.sort_by(|a, b| a.compare_manual_sort(b));

        let Some(j) = siblings.iter().position(|t| t.uid == uid) else {
            return actions;
        };
        let n = siblings.len();
        let new_index = if up {
            if j == 0 {
                return actions;
            }
            j - 1
        } else {
            if j + 1 >= n {
                return actions;
            }
            j + 1
        };

        // The neighbor must carry a key; otherwise the list is partially
        // positioned and a full reassignment is needed.
        if siblings[new_index].sort_position.is_empty() {
            actions.extend(self.reassign_manual_siblings(&mut siblings, j, new_index));
            return actions;
        }

        // Open ends are `None`; an unpositioned sibling beyond the neighbor
        // also acts as an open end (it sorts after every keyed child).
        let (prev_pos, next_pos) = if up {
            (
                siblings
                    .get(j - 2)
                    .filter(|t| !t.sort_position.is_empty())
                    .map(|t| t.sort_position.as_str()),
                Some(siblings[new_index].sort_position.as_str()),
            )
        } else {
            (
                Some(siblings[new_index].sort_position.as_str()),
                siblings
                    .get(j + 2)
                    .filter(|t| !t.sort_position.is_empty())
                    .map(|t| t.sort_position.as_str()),
            )
        };
        match crate::model::fractional::midpoint(prev_pos, next_pos) {
            Some(pos) => {
                if let Some((t, _)) = self.get_task_mut(uid) {
                    t.sort_position = pos;
                    t.sequence += 1;
                    actions.push(JournalAction::Update(t.clone()));
                }
            }
            None => {
                // Gap exhausted: swap the two in display order and reassign.
                actions.extend(self.reassign_manual_siblings(&mut siblings, j, new_index));
            }
        }
        actions
    }

    /// Swap two siblings in display order and reassign ascending keys to the
    /// whole list, returning one Update per sibling whose key changed.
    fn reassign_manual_siblings(
        &mut self,
        siblings: &mut [Task],
        j: usize,
        new_index: usize,
    ) -> Vec<JournalAction> {
        let mut actions = Vec::new();
        siblings.swap(j, new_index);
        let positions = crate::model::fractional::fractional_positions(siblings.len());
        for (t, pos) in siblings.iter().zip(&positions) {
            if t.sort_position == *pos {
                continue;
            }
            if let Some((stored, _)) = self.get_task_mut(&t.uid) {
                stored.sort_position = pos.clone();
                stored.sequence += 1;
                actions.push(JournalAction::Update(stored.clone()));
            }
        }
        actions
    }

    /// Add a dependency (task_uid depends on dep_uid). Maintain reverse blocking index.
    pub fn add_dependency(&mut self, task_uid: &str, dep_uid: String) -> Option<Task> {
        if let Some((task, _)) = self.get_task_mut(task_uid)
            && !task.dependencies.contains(&dep_uid)
        {
            task.dependencies.push(dep_uid.clone());
            task.sequence += 1;
            let task_clone = task.clone();
            self.blocking_index
                .entry(dep_uid)
                .or_default()
                .push(task_uid.to_string());
            return Some(task_clone);
        }
        None
    }

    /// Remove a dependency and update reverse index.
    pub fn remove_dependency(&mut self, task_uid: &str, dep_uid: &str) -> Option<Task> {
        if let Some((task, _)) = self.get_task_mut(task_uid)
            && let Some(pos) = task.dependencies.iter().position(|d| d == dep_uid)
        {
            task.dependencies.remove(pos);
            task.sequence += 1;
            let task_clone = task.clone();
            if let Some(list) = self.blocking_index.get_mut(dep_uid) {
                list.retain(|u| u != task_uid);
                if list.is_empty() {
                    self.blocking_index.remove(dep_uid);
                }
            }
            return Some(task_clone);
        }
        None
    }

    /// Add a related_to relationship and update reverse index for fast lookups.
    pub fn add_related_to(&mut self, task_uid: &str, related_uid: String) -> Option<Task> {
        let result = if let Some((task, _)) = self.get_task_mut(task_uid)
            && !task.related_to.contains(&related_uid)
        {
            task.related_to.push(related_uid.clone());
            task.sequence += 1;
            Some(task.clone())
        } else {
            None
        };
        if result.is_some() {
            self.related_from_index
                .entry(related_uid)
                .or_default()
                .push(task_uid.to_string());
        }
        result
    }

    /// Remove a related_to relationship and update reverse index.
    pub fn remove_related_to(&mut self, task_uid: &str, related_uid: &str) -> Option<Task> {
        let result = if let Some((task, _)) = self.get_task_mut(task_uid)
            && let Some(pos) = task.related_to.iter().position(|r| r == related_uid)
        {
            task.related_to.remove(pos);
            task.sequence += 1;
            Some(task.clone())
        } else {
            None
        };
        if result.is_some()
            && let Some(sources) = self.related_from_index.get_mut(related_uid)
        {
            sources.retain(|uid| uid != task_uid);
            if sources.is_empty() {
                self.related_from_index.remove(related_uid);
            }
        }
        result
    }

    /// Move a task between calendars in an atomic fashion:
    /// - delete from old calendar, adjust index, insert into target calendar
    /// - returns (original, updated) pair when a move occurred
    pub fn move_task(&mut self, uid: &str, target_href: String) -> Option<(Task, Task)> {
        if let Some((mut task, old_href)) = self.delete_task(uid) {
            if old_href == target_href {
                // No-op move; re-add to same calendar
                self.add_task(task);
                return None;
            }
            let original = task.clone();
            task.calendar_href = target_href.clone();
            task.sequence += 1;
            self.add_task(task.clone());
            return Some((original, task));
        }
        None
    }

    /// Apply an alias retroactively: examine tasks that match the alias key (or its children)
    /// and mutate categories/location/priority as specified by `raw_values`. Returns the set
    /// of modified tasks for callers to persist/save.
    pub fn apply_alias_retroactively(
        &mut self,
        alias_key: &str,
        raw_values: &[String],
    ) -> Vec<Task> {
        let mut uids_to_update: Vec<String> = Vec::new();
        let is_location_alias = alias_key.starts_with("@@");
        let (clean_key, alias_prefix) = if is_location_alias {
            let clean = alias_key.trim_start_matches("@@");
            (clean, format!("{}:", clean))
        } else {
            (alias_key, format!("{}:", alias_key))
        };

        for map in self.calendars.values() {
            for task in map.values() {
                let has_alias_or_child = if is_location_alias {
                    task.locations
                        .iter()
                        .any(|loc| loc == clean_key || loc.starts_with(&alias_prefix))
                } else {
                    task.categories
                        .iter()
                        .any(|cat| cat == clean_key || cat.starts_with(&alias_prefix))
                };

                if has_alias_or_child {
                    let mut needs_update = false;
                    for val in raw_values {
                        if let Some(tag) = val.strip_prefix('#') {
                            let clean = crate::model::parser::strip_quotes(tag);
                            if !task.categories.contains(&clean) {
                                needs_update = true;
                                break;
                            }
                        } else if let Some(loc) = val.strip_prefix("@@") {
                            let clean = crate::model::parser::strip_quotes(loc);
                            if !task.locations.contains(&clean) {
                                needs_update = true;
                                break;
                            }
                        } else if let Some(prio) = val.strip_prefix('!')
                            && let Ok(p) = prio.parse::<u8>()
                            && task.priority != p.min(9)
                        {
                            needs_update = true;
                            break;
                        }
                    }
                    if needs_update {
                        uids_to_update.push(task.uid.clone());
                    }
                }
            }
        }

        if uids_to_update.is_empty() {
            return Vec::new();
        }

        let mut modified_tasks = Vec::new();
        for uid in uids_to_update {
            if let Some((task, _)) = self.get_task_mut(&uid) {
                for val in raw_values {
                    if let Some(tag) = val.strip_prefix('#') {
                        let clean = crate::model::parser::strip_quotes(tag);
                        if !task.categories.contains(&clean) {
                            task.categories.push(clean);
                        }
                    } else if let Some(loc) = val.strip_prefix("@@") {
                        let clean_loc = crate::model::parser::strip_quotes(loc);
                        if !task.locations.contains(&clean_loc) {
                            task.locations.push(clean_loc);
                        }
                    } else if let Some(prio) = val.strip_prefix('!')
                        && let Ok(p) = prio.parse::<u8>()
                    {
                        task.priority = p.min(9);
                    }
                }
                task.categories.sort();
                task.categories.dedup();
                task.sequence += 1;
                modified_tasks.push(task.clone());
            }
        }
        modified_tasks
    }

    /// Convenience: is task done by uid.
    pub fn is_task_done(&self, uid: &str) -> Option<bool> {
        self.get_task_ref(uid).map(|t| t.status.is_done())
    }

    /// Determine explicit blocking for a task by checking 'blocked' category and dependencies.
    /// This uses the store's index for O(1) existence checks of dependency UIDs.
    pub fn is_blocked(&self, task: &Task) -> bool {
        if task.manual_block {
            return true;
        }
        // Check for legacy 'blocked' category
        if task
            .categories
            .iter()
            .any(|c| c.eq_ignore_ascii_case("blocked"))
        {
            return true;
        }
        if task.dependencies.is_empty() {
            return false;
        }
        for dep_uid in &task.dependencies {
            if let Some(is_done) = self.is_task_done(dep_uid)
                && !is_done
            {
                return true;
            }
        }
        false
    }

    /// Returns true when a done history snapshot of `master_uid` covers the
    /// occurrence at `ts` (see [`Task::is_history_of_occurrence_at`]). Used to
    /// invalidate ringing reminders whose instance was completed on another
    /// device, even if the local master task has not advanced yet.
    pub fn occurrence_completed_at(
        &self,
        master_uid: &str,
        ts: DateTime<Utc>,
        default_time: NaiveTime,
    ) -> bool {
        self.related_from_index
            .get(master_uid)
            .is_some_and(|sources| {
                sources.iter().any(|source_uid| {
                    self.get_task_ref(source_uid).is_some_and(|t| {
                        t.is_history_of_occurrence_at(master_uid, ts, default_time)
                    })
                })
            })
    }

    /// Get list of tasks that DECLARE they are related to the provided uid (i.e. sources).
    pub fn get_tasks_related_to(&self, uid: &str) -> Vec<(String, String)> {
        if let Some(source_uids) = self.related_from_index.get(uid) {
            let mut tasks: Vec<_> = source_uids
                .iter()
                .filter_map(|source_uid| self.get_task_ref(source_uid))
                .collect();

            // Sort latest first (descending completion date, then fallback to created date)
            tasks.sort_by(|a, b| {
                let a_date = a.completion_date().or_else(|| a.created_date());
                let b_date = b.completion_date().or_else(|| b.created_date());
                b_date.cmp(&a_date).then_with(|| a.summary.cmp(&b.summary))
            });

            tasks
                .into_iter()
                .map(|t| (t.uid.clone(), t.summary.clone()))
                .collect()
        } else {
            Vec::new()
        }
    }

    /// Returns tasks that are blocked BY the given uid (i.e. successors).
    pub fn get_tasks_blocking(&self, uid: &str) -> Vec<(String, String)> {
        if let Some(blocked_uids) = self.blocking_index.get(uid) {
            let mut tasks: Vec<_> = blocked_uids
                .iter()
                .filter_map(|blocked_uid| self.get_task_ref(blocked_uid))
                .collect();

            // Sort ascending by created date (oldest first) for sequential dependencies
            tasks.sort_by(|a, b| {
                let a_date = a.created_date();
                let b_date = b.created_date();
                a_date.cmp(&b_date).then_with(|| a.summary.cmp(&b.summary))
            });

            tasks
                .into_iter()
                .map(|t| (t.uid.clone(), t.summary.clone()))
                .collect()
        } else {
            Vec::new()
        }
    }

    /// Retrieves the completion history stats for a recurring task, using dynamically
    /// scaled windows based on the task's recurrence frequency.
    pub fn get_completion_history_stats(&self, uid: &str, rrule: &str) -> (u32, u32, &'static str) {
        let (days, key) = if rrule.contains("FREQ=YEARLY") {
            (1825, "window_5_years")
        } else if rrule.contains("FREQ=MONTHLY") && rrule.contains("INTERVAL=6") {
            (1095, "window_3_years")
        } else if rrule.contains("FREQ=MONTHLY") && rrule.contains("INTERVAL=3") {
            (365, "window_12_months")
        } else if rrule.contains("FREQ=MONTHLY") {
            (180, "window_6_months")
        } else if rrule.contains("FREQ=WEEKLY") {
            (84, "window_12_weeks")
        } else {
            (30, "window_30_days")
        };

        let mut count = 0;
        let now = chrono::Utc::now();

        if let Some(sources) = self.related_from_index.get(uid) {
            for s_uid in sources {
                if let Some(t) = self.get_task_ref(s_uid)
                    && t.status == crate::model::TaskStatus::Completed
                    && !crate::storage::is_system_calendar(&t.calendar_href)
                    && t.unmapped_properties
                        .iter()
                        .any(|p| p.key == "X-CFAIT-HISTORY-OF" && p.value == uid)
                    && let Some(comp) = t.completion_date()
                {
                    let days_diff = (now - comp).num_days();
                    if (-1..=days as i64).contains(&days_diff) {
                        count += 1;
                    }
                }
            }
        }
        (count, days, key)
    }

    /// Check if `t` is "claimed" by a goal key. A task is claimed if it or any
    /// ancestor carries the matching tag/location. For `task:`-specific keys, a
    /// task is claimed if it IS the target task, is a history snapshot of it,
    /// or is a descendant of it. This is the aggregation model: untagged
    /// subtasks' time flows up to the nearest tagged ancestor.
    fn task_is_claimed_by_goal(
        &self,
        t: &crate::model::Task,
        is_tag: bool,
        is_task: bool,
        clean_key: &str,
    ) -> bool {
        let prefix = format!("{}:", clean_key);
        let explicit_match = |task: &crate::model::Task| {
            if is_tag {
                task.categories
                    .iter()
                    .any(|c| c == clean_key || c.starts_with(&prefix))
            } else if is_task {
                task.uid == clean_key
                    || task
                        .unmapped_properties
                        .iter()
                        .any(|p| p.key == "X-CFAIT-HISTORY-OF" && p.value == clean_key)
            } else {
                task.locations
                    .iter()
                    .any(|l| l == clean_key || l.starts_with(&prefix))
            }
        };

        if explicit_match(t) {
            return true;
        }

        // Walk up the parent chain. For tag/location goals, any ancestor
        // carrying the tag claims this task. For task-specific goals, the
        // target task's UID claims all its descendants.
        let mut curr = t.parent_uid.as_deref();
        let mut visited = std::collections::HashSet::new();
        while let Some(p_uid) = curr {
            if !visited.insert(p_uid) {
                break;
            }
            if let Some(p) = self.get_task_ref(p_uid) {
                if is_task {
                    if p_uid == clean_key {
                        return true;
                    }
                } else if explicit_match(p) {
                    return true;
                }
                curr = p.parent_uid.as_deref();
            } else {
                break;
            }
        }

        false
    }

    /// Helper to evaluate goal bounds universally
    pub fn calculate_goal_progress_for_bounds(
        &self,
        key: &str,
        goal: &crate::config::Goal,
        start_ts: i64,
        end_ts: i64,
    ) -> u32 {
        let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
        let now_ts = chrono::Utc::now().timestamp();
        let claimed = self.collect_claimed_tasks(key, goal, &config, now_ts);
        Self::score_goal_period(&claimed, goal, &config, start_ts, end_ts, now_ts)
    }

    /// Calculates the current progress and the historical completion
    /// percentages over the last `periods` periods with a single store scan.
    /// Equivalent to calling `calculate_goal_progress` and
    /// `calculate_goal_history` back to back, but the per-task collection
    /// (the expensive part) happens once instead of `periods + 1` times.
    pub fn calculate_goal_progress_and_history(
        &self,
        key: &str,
        goal: &crate::config::Goal,
        periods: u32,
    ) -> (u32, Vec<f32>) {
        let config = crate::config::Config::load(self.ctx.as_ref()).unwrap_or_default();
        let now = chrono::Utc::now();
        let now_ts = now.timestamp();
        let claimed = self.collect_claimed_tasks(key, goal, &config, now_ts);

        let (start_ts, end_ts) = goal.interval.get_period_bounds(now, 0);
        let progress = Self::score_goal_period(&claimed, goal, &config, start_ts, end_ts, now_ts);

        let mut history = Vec::with_capacity(periods as usize);
        for offset in (-(periods as i32) + 1)..=0 {
            let (start_ts, end_ts) = goal.interval.get_period_bounds(now, offset);
            let prog = if offset == 0 {
                progress
            } else {
                Self::score_goal_period(&claimed, goal, &config, start_ts, end_ts, now_ts)
            };
            let pct = if goal.target > 0 {
                (prog as f32 / goal.target as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            history.push(pct);
        }
        (progress, history)
    }

    /// Single scan over the store collecting the raw per-task data of every
    /// task claimed by `key`. Duration goals union-merge all sessions
    /// globally (total time worked); count goals count per task with cascade
    /// dedup (a parent's session fully covered by a descendant's overlapping
    /// session is skipped).
    fn collect_claimed_tasks(
        &self,
        key: &str,
        goal: &crate::config::Goal,
        config: &crate::config::Config,
        now_ts: i64,
    ) -> Vec<ClaimedTaskData> {
        let is_tag = key.starts_with('#');
        let is_task = key.starts_with("task:");
        let clean_key = if is_tag {
            key.trim_start_matches('#')
        } else if key.starts_with("@@") {
            key.trim_start_matches("@@")
        } else if is_task {
            key.trim_start_matches("task:")
        } else {
            key
        };
        let need_descendants = goal.goal_type == crate::config::GoalType::Count
            && config.sessions_count_as_completions;

        let mut claimed = Vec::new();
        for (href, map) in &self.calendars {
            if crate::storage::is_system_calendar(href) {
                continue;
            }
            for t in map.values() {
                if !self.task_is_claimed_by_goal(t, is_tag, is_task, clean_key) {
                    continue;
                }
                claimed.push(ClaimedTaskData {
                    sessions: t.sessions.iter().map(|s| (s.start, s.end)).collect(),
                    last_started_at: t.last_started_at,
                    completion_ts: if t.status == crate::model::TaskStatus::Completed {
                        t.completion_date().map(|c| c.timestamp())
                    } else {
                        None
                    },
                    time_spent_seconds: t.time_spent_seconds,
                    estimated_duration: t.estimated_duration,
                    descendant_intervals: if need_descendants {
                        self.collect_descendant_intervals(&t.uid, now_ts)
                    } else {
                        Vec::new()
                    },
                });
            }
        }
        claimed
    }

    /// Score one period from pre-collected claimed-task data. Sessions are
    /// clipped to the period on the fly; a running timer counts up to
    /// `now_ts` (or the period end, for past periods).
    fn score_goal_period(
        claimed: &[ClaimedTaskData],
        goal: &crate::config::Goal,
        config: &crate::config::Config,
        start_ts: i64,
        end_ts: i64,
        now_ts: i64,
    ) -> u32 {
        match goal.goal_type {
            crate::config::GoalType::Duration => {
                // Union-merge all sessions from all claimed tasks. Overlapping
                // cascade sessions collapse — each second counts once.
                let mut all_intervals: Vec<(i64, i64)> = Vec::new();
                let mut est_credits: Vec<u32> = Vec::new();
                for ct in claimed {
                    for &(s, e) in &ct.sessions {
                        if e >= start_ts && s < end_ts {
                            let clip_start = s.max(start_ts);
                            let clip_end = e.min(end_ts);
                            if clip_end > clip_start {
                                all_intervals.push((clip_start, clip_end));
                            }
                        }
                    }
                    if let Some(start) = ct.last_started_at {
                        let current = now_ts.min(end_ts);
                        if current > start_ts {
                            let clip_start = start.max(start_ts);
                            if current > clip_start {
                                all_intervals.push((clip_start, current));
                            }
                        }
                    }
                    if let Some(comp) = ct.completion_ts
                        && comp >= start_ts
                        && comp < end_ts
                    {
                        let total_tracked = (ct.time_spent_seconds / 60) as u32;
                        let est = ct
                            .estimated_duration
                            .unwrap_or(config.default_duration_goal_mins);
                        if est > total_tracked {
                            est_credits.push(est - total_tracked);
                        }
                    }
                }
                let merged = merge_intervals(all_intervals);
                let mut progress = 0u32;
                for (s, e) in &merged {
                    if e > s {
                        progress += ((e - s) as u32) / 60;
                    }
                }
                for credit in &est_credits {
                    progress += credit;
                }
                progress
            }
            crate::config::GoalType::Count => {
                let mut progress = 0u32;
                for ct in claimed {
                    let mut task_progress = 0u32;

                    // Whether the task has any tracked time in this period
                    // (drives the completion fallback below).
                    let mut has_sessions_in_period = false;
                    for &(s, e) in &ct.sessions {
                        if e >= start_ts && s < end_ts {
                            let clip_start = s.max(start_ts);
                            let clip_end = e.min(end_ts);
                            if clip_end > clip_start {
                                has_sessions_in_period = true;
                            }
                        }
                    }
                    if let Some(start) = ct.last_started_at {
                        let current = now_ts.min(end_ts);
                        if current > start_ts {
                            let clip_start = start.max(start_ts);
                            if current > clip_start {
                                has_sessions_in_period = true;
                            }
                        }
                    }

                    if config.sessions_count_as_completions {
                        // Attribute each session to exactly one period (the
                        // one containing its start) so a midnight-spanning
                        // session is not double-counted across two periods.
                        for &(s, e) in &ct.sessions {
                            if s >= start_ts
                                && s < end_ts
                                && !session_fully_covered(s, e, &ct.descendant_intervals)
                            {
                                task_progress += 1;
                            }
                        }
                        if let Some(start) = ct.last_started_at
                            && start >= start_ts
                            && start < end_ts
                            && !session_fully_covered(start, now_ts, &ct.descendant_intervals)
                        {
                            task_progress += 1;
                        }
                    }

                    if let Some(comp) = ct.completion_ts
                        && comp >= start_ts
                        && comp < end_ts
                        && task_progress == 0
                        && !has_sessions_in_period
                    {
                        task_progress += 1;
                    }

                    progress += task_progress;
                }
                progress
            }
        }
    }

    /// Collect and union-merge all time intervals from a task's descendants.
    fn collect_descendant_intervals(&self, uid: &str, now_ts: i64) -> Vec<(i64, i64)> {
        if !self.children_index.contains_key(uid) {
            return Vec::new();
        }
        let intervals: Vec<(i64, i64)> = self
            .get_descendant_uids(uid)
            .iter()
            .filter_map(|d_uid| self.get_task_ref(d_uid))
            .flat_map(|d| {
                d.sessions
                    .iter()
                    .map(|s| (s.start, s.end))
                    .chain(d.last_started_at.map(|s| (s, now_ts)))
            })
            .collect();
        merge_intervals(intervals)
    }

    /// Returns the total tracked time (in seconds) for a task and all its
    /// descendants, union-merged so overlapping cascade sessions collapse.
    /// Includes a running timer on any task in the subtree. This is the
    /// aggregated time shown in the duration badge — a parent displays the
    /// total time worked across its entire subtree.
    pub fn get_aggregated_time_seconds(&self, uid: &str) -> u64 {
        let task = self.get_task_ref(uid);
        if task.is_none_or(|t| t.sessions.is_empty() && t.last_started_at.is_none())
            && !self.children_index.contains_key(uid)
        {
            return 0;
        }
        let now_ts = chrono::Utc::now().timestamp();
        let mut intervals: Vec<(i64, i64)> = Vec::new();

        // This task's own sessions and running timer.
        if let Some(t) = task {
            for s in &t.sessions {
                intervals.push((s.start, s.end));
            }
            if let Some(start) = t.last_started_at {
                intervals.push((start, now_ts));
            }
        }

        // Descendants' sessions and running timers.
        for d_uid in self.get_descendant_uids(uid) {
            if let Some(d) = self.get_task_ref(&d_uid) {
                for s in &d.sessions {
                    intervals.push((s.start, s.end));
                }
                if let Some(start) = d.last_started_at {
                    intervals.push((start, now_ts));
                }
            }
        }

        if intervals.is_empty() {
            return 0;
        }

        let merged = merge_intervals(intervals);
        let mut total: i64 = 0;
        for (s, e) in &merged {
            if e > s {
                total += e - s;
            }
        }
        total.max(0) as u64
    }

    /// Computes the aggregated (union-merged) tracked time in seconds for every
    /// task's subtree in a single bottom-up pass over the whole store, using one
    /// shared "now" timestamp.
    ///
    /// Batched counterpart of [`Self::get_aggregated_time_seconds`]: callers that
    /// need the value for many tasks (e.g. a full list render) should use this,
    /// since the per-task version is O(subtree) per call.
    pub fn compute_subtree_time_seconds(&self) -> HashMap<String, u64> {
        let now_ts = chrono::Utc::now().timestamp();
        let mut merged: HashMap<String, Vec<(i64, i64)>> = HashMap::new();
        let mut totals: HashMap<String, u64> = HashMap::new();
        let mut done: HashSet<String> = HashSet::new();

        for map in self.calendars.values() {
            for uid in map.keys() {
                if done.contains(uid) {
                    continue;
                }
                // Iterative post-order walk: children finalize before parents.
                // The on-stack guard breaks parent cycles.
                let mut stack: Vec<(String, bool)> = vec![(uid.clone(), false)];
                let mut on_stack: HashSet<String> = HashSet::new();
                on_stack.insert(uid.clone());
                while let Some((curr, children_done)) = stack.pop() {
                    if !children_done {
                        stack.push((curr.clone(), true));
                        if let Some(children) = self.children_index.get(curr.as_str()) {
                            for child in children {
                                if on_stack.insert(child.clone()) {
                                    stack.push((child.clone(), false));
                                }
                            }
                        }
                    } else if done.insert(curr.clone()) {
                        on_stack.remove(&curr);
                        let mut intervals: Vec<(i64, i64)> = Vec::new();
                        if let Some(t) = self.get_task_ref(&curr) {
                            for s in &t.sessions {
                                intervals.push((s.start, s.end));
                            }
                            if let Some(start) = t.last_started_at {
                                intervals.push((start, now_ts));
                            }
                        }
                        if let Some(children) = self.children_index.get(curr.as_str()) {
                            for child in children {
                                if let Some(child_intervals) = merged.get(child) {
                                    intervals.extend_from_slice(child_intervals);
                                }
                            }
                        }
                        let merged_intervals = if intervals.is_empty() {
                            Vec::new()
                        } else {
                            merge_intervals(intervals)
                        };
                        let total: i64 = merged_intervals.iter().map(|(s, e)| (e - s).max(0)).sum();
                        if total > 0 {
                            // Zero-length merged lists contribute nothing to any
                            // ancestor's total, so they can be dropped.
                            totals.insert(curr.clone(), total as u64);
                            merged.insert(curr, merged_intervals);
                        }
                    }
                }
            }
        }
        totals
    }

    /// Calculates the current progress for a given goal definition.
    pub fn calculate_goal_progress(&self, key: &str, goal: &crate::config::Goal) -> u32 {
        let now = chrono::Utc::now();
        let (start_ts, end_ts) = goal.interval.get_period_bounds(now, 0);
        self.calculate_goal_progress_for_bounds(key, goal, start_ts, end_ts)
    }

    /// Calculates a historical array of completion percentages over the last N periods.
    pub fn calculate_goal_history(
        &self,
        key: &str,
        goal: &crate::config::Goal,
        periods: u32,
    ) -> Vec<f32> {
        let now = chrono::Utc::now();
        let mut history = Vec::with_capacity(periods as usize);
        let start_offset = -(periods as i32) + 1;
        for offset in start_offset..=0 {
            let (start_ts, end_ts) = goal.interval.get_period_bounds(now, offset);
            let prog = self.calculate_goal_progress_for_bounds(key, goal, start_ts, end_ts);
            let pct = if goal.target > 0 {
                (prog as f32 / goal.target as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            history.push(pct);
        }
        history
    }

    /// Rebuild both reverse indices (related_from_index and blocking_index).
    /// This is called after bulk mutations and ensures the indices are consistent.
    pub fn rebuild_relation_index(&mut self) {
        self.related_from_index.clear();
        self.blocking_index.clear();
        self.children_index.clear();

        let mut relationships = Vec::new();
        let mut blocking_rels = Vec::new();
        let mut children_rels = Vec::new();

        // Iterate all calendars and tasks only once to collect relations
        for map in self.calendars.values() {
            for (uid, task) in map {
                for r in &task.related_to {
                    relationships.push((r.clone(), uid.clone()));
                }
                for dep in &task.dependencies {
                    blocking_rels.push((dep.clone(), uid.clone()));
                }
                if let Some(p) = &task.parent_uid {
                    children_rels.push((p.clone(), uid.clone()));
                }
            }
        }

        // Populate reverse maps
        for (from, to) in relationships {
            self.related_from_index.entry(from).or_default().push(to);
        }
        for (from, to) in blocking_rels {
            self.blocking_index.entry(from).or_default().push(to);
        }
        for (from, to) in children_rels {
            self.children_index.entry(from).or_default().push(to);
        }
    }

    /// Fast summary retrieval (O(1) via index + map lookup)
    pub fn get_summary(&self, uid: &str) -> Option<String> {
        self.get_task_ref(uid).map(|t| t.summary.clone())
    }

    /// Finds a VJOURNAL entry for a specific calendar collection and date.
    /// When several entries share a date (the daily note plus date-anchored
    /// wiki pages), the entry whose summary is the date string wins;
    /// otherwise the smallest uid wins, so the result is deterministic.
    /// Daily-note summaries are stored as the Gregorian date string (their
    /// synced identity), so the comparison is system-independent.
    pub fn get_journal_entry(&self, calendar_href: &str, date: chrono::NaiveDate) -> Option<&Task> {
        let map = self.calendars.get(calendar_href)?;
        let date_str =
            crate::model::calendar::format_ymd(date, crate::config::CalendarSystem::Gregorian);
        let mut fallback: Option<&Task> = None;
        for task in map.values() {
            if task.is_journal && task.dtstart.as_ref().map(|d| d.to_date_naive()) == Some(date) {
                if task.summary == date_str {
                    return Some(task);
                }
                if fallback.is_none_or(|f| task.uid < f.uid) {
                    fallback = Some(task);
                }
            }
        }
        fallback
    }

    /// Computes the dynamic activity context for a given day across all visible collections.
    pub fn get_day_context(
        &self,
        date: chrono::NaiveDate,
        visible_cals: &HashSet<String>,
    ) -> DayContext {
        let mut ctx = DayContext {
            date,
            ..Default::default()
        };

        let day_start_utc = crate::model::item::safe_local_to_utc(
            date,
            chrono::NaiveTime::from_hms_opt(0, 0, 0).unwrap(),
        )
        .timestamp();
        let day_end_utc = crate::model::item::safe_local_to_utc(
            date,
            chrono::NaiveTime::from_hms_opt(23, 59, 59).unwrap(),
        )
        .timestamp();

        for (href, map) in &self.calendars {
            if !visible_cals.contains(href) || crate::storage::is_system_calendar(href) {
                continue;
            }

            for task in map.values() {
                if task.is_journal {
                    continue;
                }

                let is_done = task.status.is_done();
                let mut completed_today = false;

                // 1. Completed today
                if is_done && let Some(comp_dt) = task.completion_date() {
                    let local_comp = comp_dt.with_timezone(&chrono::Local).date_naive();
                    if local_comp == date {
                        ctx.completed_tasks.push(task.clone());
                        completed_today = true;
                    }
                }

                // 2. Due today (exclude done tasks). A recurring task whose
                // stored due date is in the past is also matched on its next
                // projected occurrence, so it shows up in the journal for the
                // upcoming date (the stored due date still matches too).
                if !is_done {
                    let now = Utc::now();
                    let stored_due_on_date =
                        task.due.as_ref().is_some_and(|d| d.to_date_naive() == date);
                    let projected_due_on_date = RecurrenceEngine::projected_due(task, now)
                        .is_some_and(|d| d.to_date_naive() == date);
                    if stored_due_on_date || projected_due_on_date {
                        ctx.due_tasks.push(task.clone());
                    }
                }

                // 3. Started today (exclude if completed today to avoid duplicates)
                if !completed_today {
                    if let Some(start) = &task.dtstart
                        && start.to_date_naive() == date
                        // A ^@ item (start and due on the same day) is already
                        // listed under "due today"; treat it as due-only.
                        && !task
                            .due
                            .as_ref()
                            .is_some_and(|d| d.to_date_naive() == date)
                    {
                        ctx.started_tasks.push(task.clone());
                    }

                    // Ongoing (InProcess)
                    if task.status == crate::model::TaskStatus::InProcess {
                        ctx.ongoing_tasks.push(task.clone());
                    }
                }

                // 4. Work sessions on this day
                let mut task_mins_today = 0;
                for session in &task.sessions {
                    if session.end >= day_start_utc && session.start <= day_end_utc {
                        let overlap_start = session.start.max(day_start_utc);
                        let overlap_end = session.end.min(day_end_utc);
                        if overlap_end > overlap_start {
                            task_mins_today += ((overlap_end - overlap_start) / 60) as u32;
                        }
                    }
                }
                if task_mins_today > 0 {
                    ctx.total_tracked_mins += task_mins_today;
                    // Log to session tasks only if not already summarized in "completed"
                    if !completed_today {
                        ctx.session_tasks.push((task.clone(), task_mins_today));
                    }
                }
            }
        }

        ctx
    }

    /// Check whether a task matches the selected category filters.
    /// Supports hierarchical matching (`work:project` matches `work`), the
    /// `UNCATEGORIZED_ID` sentinel, and AND/OR logic via `match_all`.
    fn task_matches_categories(t: &Task, selected: &HashSet<String>, match_all: bool) -> bool {
        if selected.is_empty() {
            return true;
        }
        let filter_uncategorized = selected.contains(UNCATEGORIZED_ID);
        let check_match = |task_cat: &str, selected: &str| -> bool {
            if task_cat.is_ascii() && selected.is_ascii() {
                let tc = task_cat.as_bytes();
                let sel = selected.as_bytes();
                if tc.eq_ignore_ascii_case(sel) {
                    return true;
                }
                if tc.len() > sel.len()
                    && tc[sel.len()] == b':'
                    && tc[..sel.len()].eq_ignore_ascii_case(sel)
                {
                    return true;
                }
                return false;
            }
            let tc_lower = task_cat.to_lowercase();
            let sel_lower = selected.to_lowercase();
            if tc_lower == sel_lower {
                return true;
            }
            if let Some(stripped) = tc_lower.strip_prefix(&sel_lower) {
                return stripped.starts_with(':');
            }
            false
        };

        if match_all {
            for sel in selected {
                if sel == UNCATEGORIZED_ID {
                    if !t.categories.is_empty() || !t.transient_desc_tags.is_empty() {
                        return false;
                    }
                } else {
                    let mut has = false;
                    for c in t.categories.iter().chain(t.transient_desc_tags.iter()) {
                        if check_match(c, sel) {
                            has = true;
                            break;
                        }
                    }
                    if !has {
                        return false;
                    }
                }
            }
        } else {
            let mut hit = false;
            if filter_uncategorized && t.categories.is_empty() && t.transient_desc_tags.is_empty() {
                hit = true;
            } else {
                for sel in selected {
                    if sel != UNCATEGORIZED_ID {
                        for c in t.categories.iter().chain(t.transient_desc_tags.iter()) {
                            if check_match(c, sel) {
                                hit = true;
                                break;
                            }
                        }
                    }
                    if hit {
                        break;
                    }
                }
            }
            if !hit {
                return false;
            }
        }
        true
    }

    /// Check whether a task matches the selected location filters.
    /// Uses OR logic (a task has at most one location) with hierarchical matching.
    fn task_matches_locations(t: &Task, selected: &HashSet<String>) -> bool {
        if selected.is_empty() {
            return true;
        }
        if t.locations.is_empty() && t.transient_desc_locs.is_empty() {
            return false;
        }
        let mut hit = false;
        for loc in t.locations.iter().chain(t.transient_desc_locs.iter()) {
            for sel in selected {
                if loc.is_ascii() && sel.is_ascii() {
                    let l_b = loc.as_bytes();
                    let s_b = sel.as_bytes();
                    if l_b.eq_ignore_ascii_case(s_b) {
                        hit = true;
                        break;
                    }
                    if l_b.len() > s_b.len()
                        && l_b[s_b.len()] == b':'
                        && l_b[..s_b.len()].eq_ignore_ascii_case(s_b)
                    {
                        hit = true;
                        break;
                    }
                } else {
                    let loc_lower = loc.to_lowercase();
                    let sel_lower = sel.to_lowercase();
                    if loc_lower == sel_lower {
                        hit = true;
                        break;
                    }
                    if let Some(stripped) = loc_lower.strip_prefix(&sel_lower)
                        && stripped.starts_with(':')
                    {
                        hit = true;
                        break;
                    }
                }
            }
            if hit {
                break;
            }
        }
        hit
    }

    /// Whether a wiki page belongs to the journal's Archive section: it is
    /// flagged `is:archived`, its direct parent is a completed task, or its
    /// parent page is itself archived (the whole sub-tree moves with it).
    /// `pages_by_uid` holds the visible undated pages, so a parent page that
    /// is filtered out of the journal list never archives its children.
    fn page_is_archived(
        &self,
        page: &Task,
        pages_by_uid: &HashMap<&str, &Task>,
        memo: &mut HashMap<String, bool>,
    ) -> bool {
        if let Some(&cached) = memo.get(&page.uid) {
            return cached;
        }
        // Cycle guard: a parent loop must not recurse forever; a page still
        // being visited counts as not archived.
        memo.insert(page.uid.clone(), false);
        let archived = page.archived
            || match &page.parent_uid {
                Some(parent) => match self.get_task_ref(parent) {
                    // A parent page archives its sub-pages with it; a dated
                    // parent anchors the page to the Timeline instead.
                    Some(pt) if pt.is_journal => {
                        pt.dtstart.is_none()
                            && pages_by_uid
                                .get(parent.as_str())
                                .is_some_and(|pp| self.page_is_archived(pp, pages_by_uid, memo))
                    }
                    // A sub-page of a completed task is archived automatically.
                    Some(pt) => {
                        !crate::storage::is_system_calendar(&pt.calendar_href)
                            && pt.status.is_done()
                    }
                    None => false,
                },
                None => false,
            };
        memo.insert(page.uid.clone(), archived);
        archived
    }

    /// Partition `pages` into plain roots, page-nested children, and the
    /// merged ancestor trie of task-parented pages (dimmed context rows,
    /// mirroring how search injects ancestor context from outside the
    /// scoped set). `nestable_uids` lists the journal uids a page may nest
    /// under: its own partition's pages and — for the active partition —
    /// dated entries, so their child pages keep rendering in the Timeline.
    fn build_journal_page_tree<'a>(
        &'a self,
        pages: &[&'a Task],
        nestable_uids: &HashSet<&'a str>,
    ) -> JournalPageTree<'a> {
        let mut children: HashMap<&'a str, Vec<&'a Task>> = HashMap::new();
        let mut roots = Vec::new();
        let mut context = JournalContextTree {
            refs: HashMap::new(),
            edges: HashMap::new(),
            roots: HashMap::new(),
            pages: HashMap::new(),
        };

        for p in pages {
            if let Some(parent) = &p.parent_uid {
                if nestable_uids.contains(parent.as_str()) {
                    children.entry(parent.as_str()).or_default().push(p);
                    continue;
                }
                if self
                    .get_task_ref(parent)
                    .filter(|pt| !pt.is_journal)
                    .filter(|pt| !crate::storage::is_system_calendar(&pt.calendar_href))
                    .is_some()
                {
                    // Walk the page's chain of regular-task ancestors
                    // (immediate parent first); the chain stops at journal
                    // components, system calendars and dangling parents.
                    let mut chain: Vec<&str> = Vec::new();
                    let mut seen = HashSet::new();
                    let mut cursor = parent.as_str();
                    while seen.insert(cursor) {
                        let Some(t) = self.get_task_ref(cursor) else {
                            break;
                        };
                        if t.is_journal || crate::storage::is_system_calendar(&t.calendar_href) {
                            break;
                        }
                        context.refs.insert(cursor, t);
                        chain.push(cursor);
                        match &t.parent_uid {
                            Some(pp) => cursor = pp.as_str(),
                            None => break,
                        }
                    }

                    // Insert the chain into the trie (topmost ancestor as
                    // root, direct parent as the leaf the page attaches to).
                    let mut prev: Option<&str> = None;
                    for uid in chain.iter().rev() {
                        if let Some(prev) = prev {
                            context.edges.entry(prev).or_default().push(uid);
                        } else {
                            context.roots.insert(uid, context.refs[uid]);
                        }
                        prev = Some(uid);
                    }
                    if let Some(prev) = prev {
                        context.pages.entry(prev).or_default().push(p);
                    }
                    continue;
                }
            }
            roots.push(*p);
        }

        roots.sort_by(|a, b| a.summary.cmp(&b.summary));
        for list in children.values_mut() {
            list.sort_by(|a, b| a.summary.cmp(&b.summary));
        }
        for list in context.pages.values_mut() {
            list.sort_by(|a, b| a.summary.cmp(&b.summary));
        }
        for child_uids in context.edges.values_mut() {
            child_uids.sort_by(|a, b| {
                context
                    .refs
                    .get(a)
                    .map(|t| t.summary.as_str())
                    .unwrap_or("")
                    .cmp(
                        context
                            .refs
                            .get(b)
                            .map(|t| t.summary.as_str())
                            .unwrap_or(""),
                    )
            });
            child_uids.dedup();
        }

        JournalPageTree {
            roots,
            children,
            context,
        }
    }

    /// Main filter pipeline that performs multi-stage filtering and returns
    /// prepared results (cloned tasks and aggregated category/location lists).
    pub fn filter(&self, options: FilterOptions) -> FilterResult {
        let lex_guard = crate::model::parser::LEXICON.read().unwrap();
        let lex = &*lex_guard;

        // Build set of completed UIDs for quick membership checks (used by blocking checks)
        let mut completed_uids: HashSet<String> = HashSet::new();
        // Also pre-calculate tree location counts to avoid O(N*Depth) lookups later
        let mut tree_loc_counts: HashMap<String, usize> = HashMap::new();

        for map in self.calendars.values() {
            for t in map.values() {
                if t.status.is_done() {
                    completed_uids.insert(t.uid.clone());
                }

                if t.geo.is_some() {
                    *tree_loc_counts.entry(t.uid.clone()).or_insert(0) += 1;
                    let mut curr = t.uid.as_str();
                    let mut visited = HashSet::new();
                    while let Some(p_uid) = self
                        .get_task_ref(curr)
                        .and_then(|tsk| tsk.parent_uid.as_deref())
                    {
                        if !visited.insert(p_uid) {
                            break;
                        }
                        *tree_loc_counts.entry(p_uid.to_string()).or_insert(0) += 1;
                        curr = p_uid;
                    }
                }
            }
        }

        // Helper: explicit blocked state (ignores inherited parent blocking)
        let check_is_blocked_explicit = |t: &Task, done_set: &HashSet<String>| -> bool {
            if t.manual_block {
                return true;
            }
            if t.dependencies.is_empty() {
                return false;
            }
            for dep in &t.dependencies {
                if self.index.contains_key(dep) && !done_set.contains(dep) {
                    return true;
                }
            }
            false
        };

        // Helper: determine whether a task is effectively blocked by checking ancestors
        let check_is_effectively_blocked = |t: &Task, done_set: &HashSet<String>| -> bool {
            let mut curr = t;
            let mut visited = HashSet::new();
            loop {
                if check_is_blocked_explicit(curr, done_set) {
                    return true;
                }
                if let Some(p_uid) = curr.parent_uid.as_deref() {
                    if !visited.insert(p_uid) {
                        break;
                    }
                    if let Some(p_task) = self.get_task_ref(p_uid) {
                        curr = p_task;
                        continue;
                    }
                }
                break;
            }
            false
        };

        let search_lower = options.search_term.to_lowercase();

        let mut is_ready_mode = false;
        let mut is_blocked_mode = false;
        let mut has_status_filter = false;

        for word in search_lower.split_whitespace() {
            let w = word.trim_start_matches('-'); // Support negated status searches
            if w == "is:ready" || lex.search_is_ready.iter().any(|x| x.as_str() == w) {
                is_ready_mode = true;
            } else if w == "is:blocked" || lex.search_is_blocked.iter().any(|x| x.as_str() == w) {
                is_blocked_mode = true;
            } else if w == "is:done"
                || lex.search_is_done.iter().any(|x| x.as_str() == w)
                || w == "is:active"
                || lex.search_is_active.iter().any(|x| x.as_str() == w)
                || w == "is:started"
                || lex.search_is_started.iter().any(|x| x.as_str() == w)
                || w == "is:ongoing"
                || lex.search_is_ongoing.iter().any(|x| x.as_str() == w)
            {
                has_status_filter = true;
            }
        }

        let now = Utc::now();

        // Helper: determine whether a task is effectively in the future by checking ancestors
        let check_is_effectively_future = |t: &Task| -> bool {
            let mut current = t;
            let mut visited = HashSet::new();

            loop {
                if let Some(start) = &current.dtstart
                    && start.to_start_comparison_time() > now
                    && !current.has_anchored_recurrence_start()
                {
                    return true;
                }

                if let Some(p_uid) = current.parent_uid.as_deref() {
                    if !visited.insert(p_uid) {
                        break;
                    }
                    if let Some(p_task) = self.get_task_ref(p_uid) {
                        current = p_task;
                        continue;
                    }
                }
                break;
            }
            false
        };

        // 1) Handle focus state boundary (root + descendants transcend active calendar filters)
        let focus_set: Option<HashSet<String>> = options.focused_task_uid.map(|uid| {
            let mut set: HashSet<String> = self.get_descendant_uids(uid).into_iter().collect();
            set.insert(uid.to_string());
            set
        });

        // 2) Build iterator over allowed calendars (respecting active/hidden calendar restrictions).
        let all_allowed_refs: Vec<&Task> = self
            .calendars
            .iter()
            .filter(|(href, _)| {
                if options.focused_task_uid.is_some() {
                    // In focus mode, transcend active calendar to show all cross-calendar children.
                    // Only hide internal systemic calendars like trash/recovery.
                    !crate::storage::is_system_calendar(href)
                } else if let Some(active) = options.active_cal_href {
                    *href == active && !options.hidden_calendars.contains(*href)
                } else {
                    !options.hidden_calendars.contains(*href)
                }
            })
            .flat_map(|(_, map)| map.values())
            .collect();

        // Pre-calculate effective ancestry states. A task's effective state is its
        // own explicit state OR its parent's effective state, so a single forest
        // traversal (parents before children) computes it for every task in O(N)
        // instead of an O(depth) walk with a fresh visited-set per task. Only the
        // ready/blocked modes consult these maps, so skip the work entirely otherwise.
        let is_future_start = |t: &Task| -> bool {
            !t.has_anchored_recurrence_start()
                && RecurrenceEngine::projected_dtstart(t, now)
                    .as_ref()
                    .is_some_and(|s| s.to_start_comparison_time() > now)
        };

        let mut eff_blocked_map: HashMap<&str, bool> = HashMap::new();
        let mut eff_future_map: HashMap<&str, bool> = HashMap::new();
        if is_ready_mode || is_blocked_mode {
            let mut visited: HashSet<&str> = HashSet::new();

            // Seed the roots: tasks with no parent, or whose parent is not in the store.
            let mut queue: Vec<&str> = Vec::new();
            for map in self.calendars.values() {
                for t in map.values() {
                    let uid = t.uid.as_str();
                    let is_root = match t.parent_uid.as_deref() {
                        Some(p) => !self.index.contains_key(p),
                        None => true,
                    };
                    if is_root && visited.insert(uid) {
                        eff_blocked_map.insert(uid, check_is_blocked_explicit(t, &completed_uids));
                        eff_future_map.insert(uid, is_future_start(t));
                        queue.push(uid);
                    }
                }
            }

            // Traverse children; a child inherits its parent's effective state.
            let mut qi = 0;
            while qi < queue.len() {
                let parent_uid = queue[qi];
                qi += 1;
                if let Some(children) = self.children_index.get(parent_uid) {
                    for child_uid in children {
                        if let Some(child) = self.get_task_ref(child_uid)
                            && visited.insert(child.uid.as_str())
                        {
                            let inherit_blocked =
                                eff_blocked_map.get(parent_uid).copied().unwrap_or(false);
                            let inherit_future =
                                eff_future_map.get(parent_uid).copied().unwrap_or(false);
                            eff_blocked_map.insert(
                                child.uid.as_str(),
                                check_is_blocked_explicit(child, &completed_uids)
                                    || inherit_blocked,
                            );
                            eff_future_map.insert(
                                child.uid.as_str(),
                                is_future_start(child) || inherit_future,
                            );
                            queue.push(child.uid.as_str());
                        }
                    }
                }
            }

            // Tasks in a parent cycle are unreachable from any root; fall back to the
            // per-task walk for those (rare, defensive).
            for map in self.calendars.values() {
                for t in map.values() {
                    let uid = t.uid.as_str();
                    if !eff_blocked_map.contains_key(uid) {
                        eff_blocked_map
                            .insert(uid, check_is_effectively_blocked(t, &completed_uids));
                    }
                    if !eff_future_map.contains_key(uid) {
                        eff_future_map.insert(uid, check_is_effectively_future(t));
                    }
                }
            }
        }

        // Parse the search query once; run_pipeline is invoked up to 3 times below.
        // The `near:` filter resolves the device position from the per-device
        // config pointer and location coordinates from the aliases.
        let geo = crate::model::matcher::GeoContext {
            position: crate::model::resolve_current_position(
                crate::config::Config::current_location(self.ctx.as_ref()).as_deref(),
                options.tag_aliases,
            ),
            coords: crate::model::parser::location_coords_from_aliases(options.tag_aliases),
        };
        let query = crate::model::matcher::Query::new(options.search_term, lex, options.calendars)
            .with_geo(geo);

        // A negation in the search term must be able to exclude descendants of a
        // matching node (issue #100): subtree expansion is then restricted to
        // children the search itself accepts, so `#project -#task` hides the
        // #task children of a matching #project parent. Without a negation the
        // subtree of a match always expands (e.g. `col:name` keeps children that
        // live in other collections, which the query itself does not match).
        let search_gates_expansion = query.has_negation();

        // The text-search result for a task is independent of the category/location
        // ignore flags, so compute it once per task and let every pipeline pass reuse
        // it instead of re-running the (relatively costly) text match up to 3 times.
        let search_active = !options.search_term.is_empty();
        let search_ok: HashMap<&str, bool> = if search_active {
            all_allowed_refs
                .iter()
                .map(|t| (t.uid.as_str(), query.matches(t, self)))
                .collect()
        } else {
            HashMap::new()
        };

        // 3) Define the filtering pipeline as a reusable closure.
        // This allows us to calculate the final tasks, and recalculate aggregates ignoring specific filters for OR modes.
        let run_pipeline = |ignore_categories: bool,
                            ignore_locations: bool|
         -> (Vec<&Task>, HashSet<&str>) {
            // Pre-filter to strip out irrelevant system tasks and respect the focus boundary once
            let scoped_refs: Vec<&Task> = all_allowed_refs
                .iter()
                .copied()
                .filter(|t| {
                    if let Some(fs) = &focus_set
                        && !fs.contains(&t.uid)
                    {
                        return false;
                    }
                    !(t.uid == crate::config::SETTINGS_UID
                        || t.summary.starts_with("⚙ Cfait Settings"))
                })
                .collect();

            let base_refs: Vec<&Task> = scoped_refs
                .iter()
                .copied()
                .filter(|t| {
                    let is_system_cal = crate::storage::is_system_calendar(&t.calendar_href);

                    // Journals stay out of the main list unless they carry tasks, are pinned,
                    // or are attached to a regular task. Sub-pages (a journal whose
                    // parent is another journal) only appear in the journal's Pages section.
                    if t.is_journal {
                        let parent = t.parent_uid.as_ref().and_then(|p| self.get_task_ref(p));
                        let has_parent_task = parent.is_some_and(|p| !p.is_journal);
                        if !self.children_index.contains_key(&t.uid)
                            && !has_parent_task
                            && !is_system_cal
                            && !t.pinned
                            && options.search_term.trim().is_empty()
                        {
                            return false;
                        }
                    }

                    // Status-based filtering
                    if !has_status_filter && t.status.is_done() && options.hide_completed_global {
                        return false;
                    }

                    if is_ready_mode {
                        if t.status.is_done() {
                            return false;
                        }
                        // InProcess (ongoing) tasks should be considered actionable/ready
                        // even if they would otherwise be treated as blocked or start in the future.
                        if t.status != TaskStatus::InProcess {
                            if *eff_future_map.get(t.uid.as_str()).unwrap_or(&false) {
                                return false;
                            }
                            if *eff_blocked_map.get(t.uid.as_str()).unwrap_or(&false) {
                                return false;
                            }
                        }
                        // Note-only compromise: If a structural note has children, it is not inherently
                        // actionable. It relies on its ready children to pull it into the view as context.
                        // Journals that are pinned or parented are always visible even without children.
                        if t.is_note_like()
                            && !self.children_index.contains_key(&t.uid)
                            && !(t.is_journal && (t.pinned || t.parent_uid.is_some()))
                        {
                            return false;
                        }
                    }

                    if is_blocked_mode && !eff_blocked_map.get(t.uid.as_str()).unwrap_or(&false) {
                        return false;
                    }

                    // Duration filters
                    if let Some(mins) = t.estimated_duration {
                        if let Some(min) = options.min_duration
                            && mins < min
                        {
                            return false;
                        }
                        if let Some(max) = options.max_duration
                            && mins > max
                        {
                            return false;
                        }
                    } else if !options.include_unset_duration {
                        return false;
                    }

                    true
                })
                .collect();

            let is_match = |t: &Task| -> bool {
                // Category matching
                if !ignore_categories
                    && !Self::task_matches_categories(
                        t,
                        options.selected_categories,
                        options.match_all_categories,
                    )
                {
                    return false;
                }

                // Location matching
                if !ignore_locations && !Self::task_matches_locations(t, options.selected_locations)
                {
                    return false;
                }

                // Search term matching (pre-computed once per task above)
                if search_active && !search_ok.get(t.uid.as_str()).copied().unwrap_or(false) {
                    return false;
                }

                true
            };

            let needs_expansion = !options.search_term.is_empty()
                || (!ignore_categories && !options.selected_categories.is_empty())
                || (!ignore_locations && !options.selected_locations.is_empty());

            let mut valid_direct_matches: HashSet<&str> = HashSet::new();
            let mut expanded: HashSet<&str> = HashSet::new();

            if needs_expansion {
                let mut children_map: HashMap<&str, Vec<&str>> = HashMap::new();
                for t in &scoped_refs {
                    if let Some(p) = &t.parent_uid {
                        children_map
                            .entry(p.as_str())
                            .or_default()
                            .push(t.uid.as_str());
                    }
                }

                let mut direct_matches_initial: HashSet<&str> = HashSet::new();
                for t in &scoped_refs {
                    if is_match(t) {
                        direct_matches_initial.insert(t.uid.as_str());
                    }
                }

                let mut expand_queue: Vec<&str> = direct_matches_initial.into_iter().collect();
                let mut idx = 0;
                while idx < expand_queue.len() {
                    let curr = expand_queue[idx];
                    idx += 1;

                    if !expanded.insert(curr) {
                        continue;
                    }

                    if let Some(children) = children_map.get(curr) {
                        for child in children {
                            if search_gates_expansion
                                && !search_ok.get(child).copied().unwrap_or(false)
                            {
                                continue;
                            }
                            expand_queue.push(*child);
                        }
                    }
                }

                for t in &base_refs {
                    if expanded.contains(t.uid.as_str()) {
                        valid_direct_matches.insert(t.uid.as_str());
                    }
                }
            } else {
                for t in &base_refs {
                    valid_direct_matches.insert(t.uid.as_str());
                    expanded.insert(t.uid.as_str());
                }
            }

            // Global ancestry resolution
            let mut context_matches: HashSet<&str> = HashSet::new();
            for &uid in &valid_direct_matches {
                let mut curr = uid;
                while let Some(p) = self
                    .get_task_ref(curr)
                    .and_then(|t| t.parent_uid.as_deref())
                {
                    if !context_matches.insert(p) {
                        break;
                    }
                    curr = p;
                }
            }

            let mut filtered_refs: Vec<&Task> = scoped_refs
                .iter()
                .copied()
                .filter(|t| {
                    valid_direct_matches.contains(t.uid.as_str())
                        || context_matches.contains(t.uid.as_str())
                })
                .collect();

            // Inject parents from outside scoped_refs
            let scoped_uids: HashSet<&str> = scoped_refs.iter().map(|t| t.uid.as_str()).collect();
            for &ctx_uid in &context_matches {
                if !scoped_uids.contains(ctx_uid)
                    && let Some(t) = self.get_task_ref(ctx_uid)
                {
                    filtered_refs.push(t);
                }
            }

            (filtered_refs, expanded)
        };

        // When no search term, category or location filter is active, the
        // category/location ignore flags have no effect (empty selections match
        // everything and no expansion is needed), so every pipeline pass produces
        // the identical result. Run it once and reuse instead of recomputing the
        // same match sets and ancestry walks three times.
        let plain_mode = options.search_term.is_empty()
            && options.selected_categories.is_empty()
            && options.selected_locations.is_empty();

        // Execution of pipelines:
        // The final task list applies ALL filters
        let (final_refs, direct_matches) = run_pipeline(false, false);

        // For tags: If OR mode, ignore current tag selection so user can pick multiple parallel tags
        let tag_refs = if plain_mode || options.match_all_categories {
            final_refs.clone()
        } else {
            run_pipeline(true, false).0
        };

        // For locations: A task only has 1 location, so multiple locations is ALWAYS an OR operation.
        // We always ignore the location filter when computing location aggregates so other locations stay visible.
        let loc_refs = if plain_mode {
            final_refs.clone()
        } else {
            run_pipeline(false, true).0
        };

        // 4) Build category and location aggregates
        let mut cat_active_counts: HashMap<String, u32> = HashMap::new();
        let mut cat_display_names: HashMap<String, String> = HashMap::new();
        let mut cat_present_lower: HashSet<String> = HashSet::new();
        let mut uncat_active_count: u32 = 0;
        let mut uncat_any = false;

        let mut loc_active_counts: HashMap<String, u32> = HashMap::new();
        let mut loc_present: HashSet<String> = HashSet::new();

        // Process tag refs
        for t in &tag_refs {
            let is_active = !t.status.is_done();

            if t.categories.is_empty() && t.transient_desc_tags.is_empty() {
                uncat_any = true;
                if is_active {
                    uncat_active_count += 1;
                }
            } else {
                let mut seen_for_task = HashSet::new();
                for cat in t.categories.iter().chain(t.transient_desc_tags.iter()) {
                    let cat_lower = cat.to_lowercase();
                    let parts: Vec<&str> = cat.split(':').collect();
                    let parts_lower: Vec<&str> = cat_lower.split(':').collect();

                    let mut current_hierarchy = String::with_capacity(cat.len());
                    let mut current_lower = String::with_capacity(cat.len());

                    for (i, (part, part_lower)) in parts.iter().zip(parts_lower.iter()).enumerate()
                    {
                        if i > 0 {
                            current_hierarchy.push(':');
                            current_lower.push(':');
                        }
                        current_hierarchy.push_str(part);
                        current_lower.push_str(part_lower);

                        if !seen_for_task.insert(current_lower.clone()) {
                            continue;
                        }

                        // seen_for_task now owns one copy. For the persistent maps, only
                        // allocate a key when this hierarchy level is new across all tasks;
                        // cat_present_lower and cat_display_names stay in sync, so one check
                        // guards both. The active-count entry consumes current_lower (no clone).
                        let already_present = cat_present_lower.contains(&current_lower);
                        if !already_present {
                            cat_present_lower.insert(current_lower.clone());
                            cat_display_names
                                .entry(current_lower.clone())
                                .or_insert_with(|| current_hierarchy.clone());
                        }

                        if is_active {
                            if let Some(v) = cat_active_counts.get_mut(&current_lower) {
                                *v += 1;
                            } else {
                                cat_active_counts.insert(current_lower.clone(), 1);
                            }
                        }
                    }
                }
            }
        }

        // Process location refs
        for t in &loc_refs {
            let is_active = !t.status.is_done();

            for loc in t.locations.iter().chain(t.transient_desc_locs.iter()) {
                let parts: Vec<&str> = loc.split(':').collect();
                let mut current_hierarchy = String::with_capacity(loc.len());
                for (i, part) in parts.iter().enumerate() {
                    if i > 0 {
                        current_hierarchy.push(':');
                    }
                    current_hierarchy.push_str(part);

                    if is_active {
                        *loc_active_counts
                            .entry(current_hierarchy.clone())
                            .or_insert(0) += 1;
                    }
                    loc_present.insert(current_hierarchy.clone());
                }
            }
        }

        let build_aggregates = |counts: HashMap<String, u32>,
                                display_names: HashMap<String, String>,
                                expanded_set: &HashSet<String>,
                                selected_set: &HashSet<String>,
                                is_location: bool|
         -> Vec<AggregateItem> {
            let mut forced_expanded = HashSet::new();
            for sel in selected_set {
                let clean_sel = if is_location {
                    sel.strip_prefix("@@").unwrap_or(sel)
                } else {
                    sel.strip_prefix("#").unwrap_or(sel)
                };
                let parts: Vec<&str> = clean_sel.split(':').collect();
                let mut current = String::new();
                for part in parts {
                    if !current.is_empty() {
                        current.push(':');
                    }
                    current.push_str(part);
                    forced_expanded.insert(current.clone());
                }
            }

            let mut sorted_keys: Vec<String> = counts.keys().cloned().collect();
            // Sort segment-wise (by ':'-separated parts), not as raw strings:
            // UIs render this list flat, indented by depth, so a parent key must
            // sort immediately before all of its descendants. A raw string sort
            // would place e.g. "work2" between "work" and "work:project" ('2' <
            // ':'), visually nesting "work:project" under the "work2" sibling.
            sorted_keys.sort_by(|a, b| {
                a.split(':')
                    .collect::<Vec<_>>()
                    .cmp(&b.split(':').collect::<Vec<_>>())
            });

            // A key has children iff another key extends it with ":{segment}".
            // Mark every proper ancestor prefix once instead of searching per key.
            let mut parents_with_children: HashSet<&str> = HashSet::new();
            for key in &sorted_keys {
                let mut idx = 0;
                while let Some(pos) = key[idx..].find(':') {
                    parents_with_children.insert(&key[..idx + pos]);
                    idx += pos + 1;
                }
            }

            let mut results = Vec::new();
            for key in &sorted_keys {
                if key == UNCATEGORIZED_ID {
                    results.push(AggregateItem {
                        full_key: key.clone(),
                        display_name: rust_i18n::t!("uncategorized").to_string(),
                        count: counts[key],
                        depth: 0,
                        has_children: false,
                        is_expanded: false,
                    });
                    continue;
                }

                let count = counts[key];
                let parts: Vec<&str> = key.split(':').collect();
                let depth_val = parts.len() - 1;
                let depth = depth_val as u32;
                let original_full = display_names
                    .get(key)
                    .map(|s| s.as_str())
                    .unwrap_or(key.as_str());
                let original_parts: Vec<&str> = original_full.split(':').collect();
                let display_name = original_parts
                    .last()
                    .unwrap_or(parts.last().unwrap())
                    .to_string();

                let has_children = parents_with_children.contains(key.as_str());

                let alias_key_to_check = if is_location {
                    format!("@@{}", key)
                } else {
                    key.clone()
                };

                // Hide leaf aliases if requested — but only aliases that actually expand
                // into other tags/locations. Metadata-only aliases (e.g. coordinate
                // carriers like `@@home := geo:...`) stay visible: hiding them would
                // make the entry vanish with nothing to see instead.
                if options.hide_aliases_in_sidebar
                    && !has_children
                    && options
                        .tag_aliases
                        .get(&alias_key_to_check)
                        .is_some_and(|vals| crate::model::alias_expands_to_targets(vals))
                {
                    continue;
                }

                let mut visible = true;
                let mut ancestor = String::new();
                for (i, part) in parts.iter().enumerate().take(depth_val) {
                    if i > 0 {
                        ancestor.push(':');
                    }
                    ancestor.push_str(part);
                    if !expanded_set.contains(&ancestor) && !forced_expanded.contains(&ancestor) {
                        visible = false;
                        break;
                    }
                }

                if visible {
                    results.push(AggregateItem {
                        full_key: key.clone(),
                        display_name,
                        count,
                        depth,
                        has_children,
                        is_expanded: expanded_set.contains(key) || forced_expanded.contains(key),
                    });
                }
            }
            results
        };

        // 4.5) Build Journal Pages Tree
        let mut journal_tasks = Vec::new();
        for (href, map) in &self.calendars {
            if options.hidden_calendars.contains(href) || crate::storage::is_system_calendar(href) {
                continue;
            }
            for t in map.values() {
                if t.is_journal
                    && Self::task_matches_categories(
                        t,
                        options.selected_categories,
                        options.match_all_categories,
                    )
                    && Self::task_matches_locations(t, options.selected_locations)
                {
                    journal_tasks.push(t);
                }
            }
        }

        let mut date_journals = Vec::new();
        let mut pages = Vec::new();

        for t in journal_tasks {
            if t.dtstart.is_some() {
                date_journals.push(t);
            } else {
                pages.push(t);
            }
        }

        // Split the pages into the active tree (the Pages section) and the
        // archive (the Archive section below Pages and Timeline): a page is
        // archived when it is flagged `is:archived`, when its direct parent
        // is a completed task, or when its parent page is itself archived
        // (the whole sub-tree moves with it).
        let pages_by_uid: HashMap<&str, &Task> =
            pages.iter().map(|p| (p.uid.as_str(), *p)).collect();
        let mut archive_memo: HashMap<String, bool> = HashMap::new();
        let (active_pages, archived_pages): (Vec<&Task>, Vec<&Task>) = pages
            .into_iter()
            .partition(|p| !self.page_is_archived(p, &pages_by_uid, &mut archive_memo));

        // Dated entries always stay in the Timeline; their child pages nest
        // there, so the active tree may nest under them.
        let mut active_nestable: HashSet<&str> =
            active_pages.iter().map(|p| p.uid.as_str()).collect();
        for t in &date_journals {
            active_nestable.insert(t.uid.as_str());
        }
        let archived_nestable: HashSet<&str> =
            archived_pages.iter().map(|p| p.uid.as_str()).collect();

        let active_tree = self.build_journal_page_tree(&active_pages, &active_nestable);
        let archived_tree = self.build_journal_page_tree(&archived_pages, &archived_nestable);

        let sys = crate::model::calendar::calendar_system();
        let mut timeline: std::collections::BTreeMap<
            i32,
            std::collections::BTreeMap<u32, Vec<&Task>>,
        > = std::collections::BTreeMap::new();
        for t in &date_journals {
            if let Some(dt) = &t.dtstart {
                let d = dt.to_date_naive();
                let (sy, sm, _) = crate::model::calendar::to_system(d, sys);
                timeline
                    .entry(sy)
                    .or_default()
                    .entry(sm)
                    .or_default()
                    .push(*t);
            }
        }
        for months in timeline.values_mut() {
            for tasks in months.values_mut() {
                tasks.sort_by(|a, b| {
                    let da = a.dtstart.as_ref().unwrap().to_date_naive();
                    let db = b.dtstart.as_ref().unwrap().to_date_naive();
                    da.cmp(&db)
                });
            }
        }

        let mut journal_pages_out = Vec::new();

        fn flatten_journal<'a>(
            node: &'a Task,
            children_map: &HashMap<&'a str, Vec<&'a Task>>,
            depth: usize,
            out: &mut Vec<JournalPageItem>,
        ) {
            let title = if node.summary.is_empty() {
                rust_i18n::t!("untitled_page", default = "Untitled page").to_string()
            } else {
                node.summary.clone()
            };

            let has_children = children_map.contains_key(node.uid.as_str());
            let is_expanded = !node.collapsed;

            out.push(JournalPageItem {
                key: node.uid.clone(),
                title,
                depth,
                has_children,
                is_expanded,
                is_task: true,
                is_context: false,
                calendar_href: node.calendar_href.clone(),
            });

            if is_expanded && let Some(children) = children_map.get(node.uid.as_str()) {
                for child in children {
                    flatten_journal(child, children_map, depth + 1, out);
                }
            }
        }

        /// Emit a node of the merged ancestor trie as a dimmed context row,
        /// followed by its attached pages and nested ancestor nodes (merged
        /// and sorted by summary). The `emitted` set guards against parent
        /// cycles in the data.
        fn emit_context_node<'a>(
            uid: &'a str,
            depth: usize,
            context: &JournalContextTree<'a>,
            journal_children: &HashMap<&'a str, Vec<&'a Task>>,
            emitted: &mut HashSet<&'a str>,
            out: &mut Vec<JournalPageItem>,
        ) {
            if !emitted.insert(uid) {
                return;
            }
            let Some(task) = context.refs.get(uid) else {
                return;
            };
            out.push(JournalPageItem {
                key: uid.to_string(),
                title: task.summary.clone(),
                depth,
                has_children: true,
                is_expanded: true,
                is_task: false,
                is_context: true,
                calendar_href: task.calendar_href.clone(),
            });

            let mut children: Vec<(&Task, Option<&str>)> = Vec::new();
            if let Some(pages) = context.pages.get(uid) {
                for p in pages {
                    children.push((p, None));
                }
            }
            if let Some(edges) = context.edges.get(uid) {
                for child_uid in edges {
                    if let Some(child_task) = context.refs.get(child_uid) {
                        children.push((child_task, Some(child_task.uid.as_str())));
                    }
                }
            }
            children.sort_by(|a, b| a.0.summary.cmp(&b.0.summary));
            for (task, child_uid) in children {
                match child_uid {
                    None => flatten_journal(task, journal_children, depth + 1, out),
                    Some(child_uid) => {
                        emit_context_node(
                            child_uid,
                            depth + 1,
                            context,
                            journal_children,
                            emitted,
                            out,
                        );
                    }
                }
            }
        }

        /// Emit a collapsible journal section: a header row, then when
        /// expanded the tree's plain root pages followed by the dimmed
        /// context rows of its task-parented pages.
        fn emit_page_section<'a>(
            tree: &JournalPageTree<'a>,
            key: &str,
            title: String,
            expanded: bool,
            out: &mut Vec<JournalPageItem>,
        ) {
            out.push(JournalPageItem {
                key: key.to_string(),
                title,
                depth: 0,
                has_children: true,
                is_expanded: expanded,
                is_task: false,
                is_context: false,
                calendar_href: String::new(),
            });

            if !expanded {
                return;
            }

            for p in &tree.roots {
                flatten_journal(p, &tree.children, 1, out);
            }

            // Dimmed context rows for pages parented to regular tasks,
            // after the plain root pages: the merged ancestor trie,
            // roots at depth 1, pages at their chain depth + 1. The
            // emitted set guards against parent cycles in the data.
            let mut emitted: HashSet<&str> = HashSet::new();
            let mut roots: Vec<&str> = tree.context.roots.keys().copied().collect();
            roots.sort_by(|a, b| {
                tree.context.roots[a]
                    .summary
                    .cmp(&tree.context.roots[b].summary)
            });
            for uid in roots {
                emit_context_node(uid, 1, &tree.context, &tree.children, &mut emitted, out);
            }
        }

        if !active_tree.roots.is_empty() {
            let pages_key = "j:pages";
            emit_page_section(
                &active_tree,
                pages_key,
                rust_i18n::t!("pages", default = "Pages").to_string(),
                options.expanded_tags.contains(pages_key),
                &mut journal_pages_out,
            );
        }

        if !timeline.is_empty() {
            let timeline_key = "j:timeline";
            let timeline_expanded = options.expanded_tags.contains(timeline_key);
            journal_pages_out.push(JournalPageItem {
                key: timeline_key.to_string(),
                title: rust_i18n::t!("timeline", default = "Timeline").to_string(),
                depth: 0,
                has_children: true,
                is_expanded: timeline_expanded,
                is_task: false,
                is_context: false,
                calendar_href: String::new(),
            });

            if timeline_expanded {
                for (year, months) in timeline.iter().rev() {
                    let year_key = format!("j:y:{}", year);
                    let year_expanded = options.expanded_tags.contains(&year_key);
                    journal_pages_out.push(JournalPageItem {
                        key: year_key.clone(),
                        title: year.to_string(),
                        depth: 1,
                        has_children: true,
                        is_expanded: year_expanded,
                        is_task: false,
                        is_context: false,
                        calendar_href: String::new(),
                    });

                    if year_expanded {
                        for (month, tasks) in months.iter().rev() {
                            let month_name = crate::model::display::local_month_abbr(sys, *month);

                            let month_key = format!("j:m:{}:{}", year, month);
                            let month_expanded = options.expanded_tags.contains(&month_key);
                            journal_pages_out.push(JournalPageItem {
                                key: month_key.clone(),
                                title: month_name.to_string(),
                                depth: 2,
                                has_children: true,
                                is_expanded: month_expanded,
                                is_task: false,
                                is_context: false,
                                calendar_href: String::new(),
                            });

                            if month_expanded {
                                for t in tasks.iter().rev() {
                                    flatten_journal(
                                        t,
                                        &active_tree.children,
                                        3,
                                        &mut journal_pages_out,
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }

        // The Archive section collects the pages moved out of the Pages
        // section: pages flagged `is:archived` and sub-pages of completed
        // tasks. It sits below Wiki and Timeline.
        if !archived_tree.roots.is_empty() || !archived_tree.context.roots.is_empty() {
            let archive_key = "j:archive";
            emit_page_section(
                &archived_tree,
                archive_key,
                rust_i18n::t!("archive", default = "Archive").to_string(),
                options.expanded_tags.contains(archive_key),
                &mut journal_pages_out,
            );
        }

        // Convert category maps into sorted vectors for UI
        let categories = build_aggregates(
            cat_active_counts,
            cat_display_names,
            options.expanded_tags,
            options.selected_categories,
            false,
        );

        let empty_names = HashMap::new(); // Locations use self-display names naturally
        let locations = build_aggregates(
            loc_active_counts,
            empty_names,
            options.expanded_locations,
            options.selected_locations,
            true,
        );

        // Add uncategorized if needed
        let mut final_categories = categories;
        if uncat_any {
            final_categories.insert(
                0,
                AggregateItem {
                    full_key: UNCATEGORIZED_ID.to_string(),
                    display_name: rust_i18n::t!("uncategorized").to_string(),
                    count: uncat_active_count,
                    depth: 0,
                    has_children: false,
                    is_expanded: false,
                },
            );
        }

        // duplicate aggregates removed (handled above)

        // 5) Clone final results into owned Task structs and compute transient fields.
        let mut final_tasks_processed: Vec<Task> = final_refs
            .into_iter()
            .map(|t_ref| {
                let mut t = t_ref.clone();
                t.is_search_context = !direct_matches.contains(t.uid.as_str());
                t.transient_is_paused = t.is_paused();
                t.transient_recent_ts = t
                    .last_modified_date()
                    .or_else(|| t.created_date())
                    .map(|d| d.timestamp())
                    .unwrap_or(0);
                // Compute blocked flags: explicit vs implicit
                t.is_blocked = check_is_blocked_explicit(&t, &completed_uids);
                t.is_implicitly_blocked = !t.is_blocked
                    && eff_blocked_map
                        .get(t.uid.as_str())
                        .copied()
                        .unwrap_or_else(|| check_is_effectively_blocked(&t, &completed_uids));
                // Penalize blocked tasks by lowering their effective priority so they sort after non-blocked
                // tasks within the same rank. Numeric priority: lower is better, so increase the numeric
                // value for blocked tasks (worse priority). Clamp to 9.
                t.effective_priority = if t.is_blocked || t.is_implicitly_blocked {
                    if t.priority == 0 {
                        9
                    } else {
                        (t.priority.saturating_add(3)).min(9)
                    }
                } else {
                    t.priority
                };
                // Project a recurring task's due date forward to its next
                // occurrence when the stored due date is already in the past,
                // so it surfaces as an upcoming item (display-only; the stored
                // `due` is untouched, preserving the recycling model).
                t.effective_due = RecurrenceEngine::projected_due(&t, now);
                t.effective_dtstart = RecurrenceEngine::projected_dtstart(&t, now);
                t
            })
            .collect();

        // Dependency due-date propagation
        // If task A depends on task B, B is the blocking task.
        // B should inherit A's effective_due if it is sooner.
        let mut blocking_to_blocked: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, t) in final_tasks_processed.iter().enumerate() {
            for dep in &t.dependencies {
                blocking_to_blocked.entry(dep.as_str()).or_default().push(i);
            }
        }

        let mut dep_cache: HashMap<usize, Option<DateType>> = HashMap::new();
        let mut dep_visiting: HashSet<usize> = HashSet::new();

        fn resolve_deps_due(
            idx: usize,
            tasks: &[Task],
            blocking_to_blocked: &HashMap<&str, Vec<usize>>,
            cache: &mut HashMap<usize, Option<DateType>>,
            visiting: &mut HashSet<usize>,
        ) -> Option<DateType> {
            if let Some(cached) = cache.get(&idx) {
                return cached.clone();
            }
            if visiting.contains(&idx) {
                return tasks[idx].effective_due.clone();
            }

            visiting.insert(idx);
            let mut min_d = tasks[idx].effective_due.clone();

            let uid = tasks[idx].uid.as_str();
            if let Some(blocked_indices) = blocking_to_blocked.get(uid) {
                for &b_idx in blocked_indices {
                    let d = resolve_deps_due(b_idx, tasks, blocking_to_blocked, cache, visiting);
                    min_d = match (&min_d, &d) {
                        (Some(da), Some(db)) => {
                            if da.to_comparison_time() < db.to_comparison_time() {
                                Some(da.clone())
                            } else {
                                Some(db.clone())
                            }
                        }
                        (Some(da), None) => Some(da.clone()),
                        (None, Some(db)) => Some(db.clone()),
                        (None, None) => None,
                    };
                }
            }

            visiting.remove(&idx);
            cache.insert(idx, min_d.clone());
            min_d
        }

        for i in 0..final_tasks_processed.len() {
            if !dep_cache.contains_key(&i) {
                resolve_deps_due(
                    i,
                    &final_tasks_processed,
                    &blocking_to_blocked,
                    &mut dep_cache,
                    &mut dep_visiting,
                );
            }
        }

        // Apply propagated dependency due dates back to tasks
        for (i, t) in final_tasks_processed.iter_mut().enumerate() {
            if let Some(min_due) = dep_cache.get(&i) {
                t.effective_due = min_due.clone();
            }
        }

        // 6) Compute rank, sort order, and transient UI fields for the final tasks.
        // Cache the parent's resolved tags/locations: siblings share a parent, so without
        // a cache we would rebuild the same HashSet/Vec once per child.
        let empty_parent_tags: HashSet<String> = HashSet::new();
        let empty_parent_locs: Vec<String> = Vec::new();
        let mut parent_visual_cache: HashMap<String, (HashSet<String>, Vec<String>)> =
            HashMap::new();
        let now_local_date = chrono::Local::now().date_naive();
        for t in final_tasks_processed.iter_mut() {
            let eff_blocked = t.is_blocked || t.is_implicitly_blocked;
            t.sort_rank = t.calculate_base_rank(
                options.cutoff_date,
                options.urgent_days,
                options.urgent_prio,
                options.start_grace_period_days,
                eff_blocked,
                options.sort_preset,
                options.default_reminder_time,
            );

            t.has_blocking_tasks = self.has_tasks_blocking(&t.uid);
            t.has_related_tasks = self.has_tasks_related_to(&t.uid);

            t.is_future_start = !t.has_anchored_recurrence_start()
                && t.effective_dtstart
                    .as_ref()
                    .is_some_and(|start| start.to_start_comparison_time() > now);
            t.is_implicitly_future = !t.is_future_start
                && eff_future_map
                    .get(t.uid.as_str())
                    .copied()
                    .unwrap_or_else(|| check_is_effectively_future(t));
            t.is_overdue = t
                .effective_due
                .as_ref()
                .map(|d| !t.status.is_done() && d.to_comparison_time() < now)
                .unwrap_or(false);

            t.is_due_today = t
                .effective_due
                .as_ref()
                .map(|d| !t.status.is_done() && d.to_date_naive() == now_local_date)
                .unwrap_or(false);

            t.tree_location_count = *tree_loc_counts.get(&t.uid).unwrap_or(&0);

            let (p_tags, p_loc) = if let Some(p_uid) = &t.parent_uid {
                let entry = parent_visual_cache.entry(p_uid.clone()).or_insert_with(|| {
                    self.get_task_ref(p_uid)
                        .map(|p| (p.categories.iter().cloned().collect(), p.locations.clone()))
                        .unwrap_or_default()
                });
                (&entry.0, &entry.1)
            } else {
                (&empty_parent_tags, &empty_parent_locs)
            };

            let (visible_tags, visible_locations) =
                t.resolve_visual_attributes(p_tags, p_loc, options.tag_aliases);
            t.visible_categories = visible_tags;
            t.visible_locations = visible_locations;
        }

        // Propagation: certain UI operations look up best child/parent contributions.
        // Build helper maps for O(1) access by index into the vector.
        let mut uid_to_index = HashMap::new();
        for (i, t) in final_tasks_processed.iter().enumerate() {
            uid_to_index.insert(t.uid.clone(), i);
        }

        // Children map (index-based) used by propagation resolution
        let mut map: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, t) in final_tasks_processed.iter().enumerate() {
            if let Some(p) = &t.parent_uid {
                map.entry(p.as_str()).or_default().push(i);
            }
        }

        // Resolve function used to compute the 'best' child result used in some UI heuristics.
        // Returns (SortKey, transient_recent_ts, summary) to avoid cloning entire Task structs.
        type ResolvedSortTuple = (crate::model::item::SortKey, i64, String);

        fn resolve(
            idx: usize,
            tasks: &[Task],
            map: &HashMap<&str, Vec<usize>>,
            cache: &mut HashMap<usize, ResolvedSortTuple>,
            visiting: &mut HashSet<usize>,
            options: &FilterOptions,
        ) -> ResolvedSortTuple {
            if let Some(cached) = cache.get(&idx) {
                return cached.clone();
            }

            let t = &tasks[idx];
            let mut best_sort = t.to_sort_key();
            let mut best_ts = t.transient_recent_ts;
            let best_summary = t.summary.clone();

            if visiting.contains(&idx) {
                return (best_sort, best_ts, best_summary);
            }

            visiting.insert(idx);

            let is_suppressed = t.status.is_done() || t.is_blocked || t.is_implicitly_blocked;

            if !is_suppressed && let Some(children) = map.get(t.uid.as_str()) {
                let mut best_child_opt: Option<ResolvedSortTuple> = None;
                for &child_idx in children {
                    let child_eff = resolve(child_idx, tasks, map, cache, visiting, options);

                    if let Some(ref mut best_child) = best_child_opt {
                        let ordering = crate::model::item::compare_sortkeys(
                            &child_eff.0,
                            &best_child.0,
                            options.default_priority,
                            options.sort_standard_by_priority,
                            options.sort_preset,
                            options.paused_sort_behavior,
                        )
                        .then_with(|| {
                            if options.sort_tiebreak_recent {
                                best_child
                                    .1
                                    .cmp(&child_eff.1)
                                    .then_with(|| child_eff.2.cmp(&best_child.2))
                            } else {
                                child_eff.2.cmp(&best_child.2)
                            }
                        });
                        if ordering == std::cmp::Ordering::Less {
                            *best_child = child_eff;
                        }
                    } else {
                        best_child_opt = Some(child_eff);
                    }
                }

                // Pinning is an explicit override (rank 0): a pinned item
                // keeps its own sort key, children's ranks must not lift it
                // back down — notably pinned notes with subtasks.
                if let Some(bc) = best_child_opt
                    && !t.pinned
                {
                    if t.is_note_like() || t.is_search_context {
                        best_sort.rank = bc.0.rank;
                        best_sort.prio = bc.0.prio;
                        best_sort.due = bc.0.due.clone();
                        best_sort.start = bc.0.start.clone();
                        best_sort.is_paused = bc.0.is_paused;
                        best_ts = bc.1;
                    } else {
                        let ordering = crate::model::item::compare_sortkeys(
                            &bc.0,
                            &best_sort,
                            options.default_priority,
                            options.sort_standard_by_priority,
                            options.sort_preset,
                            options.paused_sort_behavior,
                        )
                        .then_with(|| {
                            if options.sort_tiebreak_recent {
                                best_ts.cmp(&bc.1).then_with(|| bc.2.cmp(&best_summary))
                            } else {
                                bc.2.cmp(&best_summary)
                            }
                        });
                        if ordering == std::cmp::Ordering::Less {
                            best_sort.rank = bc.0.rank;
                            best_sort.prio = bc.0.prio;
                            best_sort.due = bc.0.due.clone();
                            best_sort.start = bc.0.start.clone();
                            best_sort.is_paused = bc.0.is_paused;
                            best_ts = bc.1;
                        }
                    }
                }
            }

            visiting.remove(&idx);
            let result = (best_sort, best_ts, best_summary);
            cache.insert(idx, result.clone());
            result
        }

        // Run propagation resolver for every node to produce any necessary transient values.
        let mut cache: HashMap<usize, ResolvedSortTuple> = HashMap::new();
        let mut visiting: HashSet<usize> = HashSet::new();
        for i in 0..final_tasks_processed.len() {
            if !cache.contains_key(&i) {
                let _ = resolve(
                    i,
                    &final_tasks_processed,
                    &map,
                    &mut cache,
                    &mut visiting,
                    &options,
                );
            }
        }

        // Apply propagated sort values back to the tasks so parents sort according to their highest actionable child
        for (i, t) in final_tasks_processed.iter_mut().enumerate() {
            t.has_subtasks = self.children_index.contains_key(&t.uid);
            if let Some(best) = cache.get(&i) {
                t.sort_rank = best.0.rank;
                t.effective_priority = best.0.prio;
                t.effective_due = best.0.due.clone();
                t.effective_dtstart = best.0.start.clone();
                t.transient_is_paused = best.0.is_paused;
                t.transient_recent_ts = best.1;
            }
        }

        // Delegate to the hierarchy organizer which handles parent/child relationships,
        // indentation depth, and injecting expand/collapse control items for completed groups.
        // Note: organize_hierarchy applies `compare_for_sort` internally before building the tree.
        let organized_items = organize_hierarchy(
            final_tasks_processed,
            HierarchyOptions {
                default_priority: options.default_priority,
                sort_standard_by_priority: options.sort_standard_by_priority,
                expanded_groups: options.expanded_done_groups,
                max_done_roots: options.max_done_roots,
                max_done_subtasks: options.max_done_subtasks,
                search_active: !options.search_term.is_empty(),
                sort_preset: options.sort_preset,
                search_collapsed_tasks: options.search_collapsed_tasks,
                focused_task_uid: options.focused_task_uid,
                paused_sort_behavior: options.paused_sort_behavior,
                sort_tiebreak_recent: options.sort_tiebreak_recent,
            },
        );

        FilterResult {
            items: organized_items,
            categories: final_categories,
            locations,
            journal_pages: journal_pages_out,
        }
    }

    /// Returns list of (Summary, GeoString) for the root and all descendants
    pub fn get_tree_waypoints(&self, root_uid: &str) -> Vec<(String, String)> {
        let mut uids = self.get_descendant_uids(root_uid);
        uids.push(root_uid.to_string());

        uids.iter()
            .filter_map(|id| self.get_task_ref(id))
            .filter_map(|t| t.geo.as_ref().map(|g| (t.summary.clone(), g.clone())))
            .collect()
    }

    /// Returns the total number of locations in a task tree without allocating strings
    pub fn count_tree_locations(&self, root_uid: &str) -> usize {
        let mut uids = self.get_descendant_uids(root_uid);
        uids.push(root_uid.to_string());

        uids.iter()
            .filter_map(|id| self.get_task_ref(id))
            .filter(|t| t.geo.is_some())
            .count()
    }

    /// Fast lookup to see which tasks are parents
    pub fn get_all_parent_uids(&self) -> HashSet<String> {
        self.children_index.keys().cloned().collect()
    }

    /// Applies a batch of raw actions (used primarily for Undo/Redo)
    pub fn apply_actions(&mut self, actions: &[crate::journal::Action]) {
        for act in actions {
            match act {
                crate::journal::Action::Create(t) | crate::journal::Action::Update(t) => {
                    self.update_or_add_task(t.clone())
                }
                crate::journal::Action::Delete(t) => {
                    self.delete_task(&t.uid);
                }
                crate::journal::Action::Move(t, target) => {
                    self.move_task(&t.uid, target.clone());
                }
            }
        }
    }

    /// Removes all relationships (parent, dependencies, related_to) pointing to `target_uid`
    /// from other tasks in the store. Returns the journal actions for the updated tasks.
    pub fn cleanup_references(&mut self, target_uid: &str) -> Vec<crate::journal::Action> {
        let mut actions = Vec::new();
        let mut to_update = Vec::new();

        if let Some(blocked) = self.blocking_index.get(target_uid) {
            to_update.extend(blocked.iter().cloned());
        }
        if let Some(related) = self.related_from_index.get(target_uid) {
            to_update.extend(related.iter().cloned());
        }
        if let Some(children) = self.children_index.get(target_uid) {
            to_update.extend(children.iter().cloned());
        }

        to_update.sort();
        to_update.dedup();

        for uid in to_update {
            if let Some(task_ref) = self.get_task_ref(&uid) {
                // Referents already in a system calendar (trash / recovery) keep
                // their references: a tree delete must leave the sub-tree
                // structure intact inside the trash so it can be restored whole.
                if crate::storage::is_system_calendar(&task_ref.calendar_href) {
                    continue;
                }
                let mut task = task_ref.clone();
                let mut changed = false;

                if let Some(pos) = task.dependencies.iter().position(|d| d == target_uid) {
                    task.dependencies.remove(pos);
                    changed = true;
                }
                if let Some(pos) = task.related_to.iter().position(|r| r == target_uid) {
                    task.related_to.remove(pos);
                    changed = true;
                }
                if task.parent_uid.as_deref() == Some(target_uid) {
                    task.parent_uid = None;
                    changed = true;
                }

                if changed {
                    task.sequence += 1;
                    actions.push(crate::journal::Action::Update(task.clone()));
                    self.update_or_add_task(task);
                }
            }
        }
        actions
    }

    /// Uids of tasks that reference `uid` via a dependency or related_to and
    /// will be rewritten by `cleanup_references` when `uid` is deleted.
    /// Children are excluded (they are deleted together with `uid`).
    fn referring_uids(&self, uid: &str) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(blocked) = self.blocking_index.get(uid) {
            out.extend(blocked.iter().cloned());
        }
        if let Some(related) = self.related_from_index.get(uid) {
            out.extend(related.iter().cloned());
        }
        out
    }

    /// Journal actions for a single calendar move. A local<->remote move is
    /// recorded as a delete plus a create (the remote copy has no local href/etag),
    /// while a same-kind move is a plain Move.
    fn move_journal_actions(orig: Task, updated: Task, target: String) -> Vec<JournalAction> {
        if !orig.calendar_href.starts_with("local://") && target.starts_with("local://") {
            vec![JournalAction::Delete(orig), JournalAction::Create(updated)]
        } else if orig.calendar_href.starts_with("local://") && !target.starts_with("local://") {
            let mut moved = updated;
            moved.href = String::new();
            moved.etag = String::new();
            vec![JournalAction::Delete(orig), JournalAction::Create(moved)]
        } else {
            vec![JournalAction::Move(orig, target)]
        }
    }

    /// Applies a Task-related AppIntent to the in-memory store and returns the tuple
    /// (forward_actions, reverse_actions, intent_description, primary_uid) for journaling and undo stacks.
    /// This method ignores Session-related intents (like SetSearchTerm).
    pub fn apply_task_intent(
        &mut self,
        intent: &AppIntent,
        config: &Config,
    ) -> (
        Vec<JournalAction>,
        Vec<JournalAction>,
        String,
        Option<String>,
    ) {
        // 1. Snapshot old states of potentially affected UIDs
        let mut primary_uid = None;
        let mut potential_uids = Vec::new();
        match intent {
            AppIntent::ToggleTask { uid }
            | AppIntent::ToggleTaskShift { uid }
            | AppIntent::CancelTask { uid }
            | AppIntent::EndRecurrence { uid }
            | AppIntent::StartTask { uid }
            | AppIntent::PauseTask { uid }
            | AppIntent::StopTask { uid }
            | AppIntent::ChangePriority { uid, .. }
            | AppIntent::TogglePin { uid }
            | AppIntent::ToggleArchive { uid }
            | AppIntent::ToggleTreeCollapse { uid }
            | AppIntent::SetTreeCollapse { uid, .. } => {
                primary_uid = Some(uid.clone());
                potential_uids.push(uid.clone());
                potential_uids.extend(self.get_descendant_uids(uid));
                // StartTask propagates InProcess up the ancestor chain, so the
                // ancestors must be snapshotted too; otherwise undo would turn
                // their Update into a hard Delete.
                potential_uids.extend(self.collect_ancestor_uids(uid));
            }
            AppIntent::DeleteTask { uid } => {
                primary_uid = Some(uid.clone());
                potential_uids.push(uid.clone());
                potential_uids.extend(self.referring_uids(uid));
                // cleanup_references promotes direct children to the root, so they
                // are mutated; snapshot them or undo would hard-delete them.
                if let Some(children) = self.children_index.get(uid) {
                    potential_uids.extend(children.iter().cloned());
                }
            }
            AppIntent::MoveTask { uid, .. } | AppIntent::RemoveParent { uid } => {
                primary_uid = Some(uid.clone());
                potential_uids.push(uid.clone());
            }
            AppIntent::DeleteTaskTree { uid } => {
                primary_uid = Some(uid.clone());
                let desc = self.get_descendant_uids(uid);
                potential_uids.push(uid.clone());
                for u in std::iter::once(uid).chain(desc.iter()) {
                    potential_uids.extend(self.referring_uids(u));
                }
                potential_uids.extend(desc);
            }
            AppIntent::MoveTaskTree { uid, .. }
            | AppIntent::DuplicateTaskTree { uid }
            | AppIntent::CompleteTree { uid } => {
                primary_uid = Some(uid.clone());
                potential_uids.push(uid.clone());
                potential_uids.extend(self.get_descendant_uids(uid));
            }
            AppIntent::RestoreTaskTree { uid } => {
                primary_uid = Some(uid.clone());
                potential_uids.push(uid.clone());
                potential_uids.extend(self.get_descendant_uids(uid));
            }
            AppIntent::DeleteTasks { uids } => {
                if let Some(first) = uids.first() {
                    primary_uid = Some(first.clone());
                }
                for uid in uids {
                    let desc = self.get_descendant_uids(uid);
                    potential_uids.push(uid.clone());
                    for u in std::iter::once(uid).chain(desc.iter()) {
                        potential_uids.extend(self.referring_uids(u));
                    }
                    potential_uids.extend(desc);
                }
            }
            AppIntent::MakeChild { uid, parent_uid } => {
                primary_uid = Some(uid.clone());
                potential_uids.push(uid.clone());
                potential_uids.push(parent_uid.clone());
            }
            AppIntent::MoveNodeUp { uid } | AppIntent::MoveNodeDown { uid } => {
                primary_uid = Some(uid.clone());
                potential_uids.push(uid.clone());
                // The parent may be self-healed into manual sorting and the
                // whole sibling group repositioned, so snapshot the group.
                if let Some(t) = self.get_task_ref(uid)
                    && let Some(p) = t.parent_uid.clone()
                {
                    potential_uids.push(p.clone());
                    if let Some(siblings) = self.children_index.get(&p) {
                        potential_uids.extend(siblings.iter().cloned());
                    }
                }
            }
            AppIntent::AddDependency { uid, blocker_uid }
            | AppIntent::RemoveDependency { uid, blocker_uid } => {
                primary_uid = Some(uid.clone());
                potential_uids.push(uid.clone());
                potential_uids.push(blocker_uid.clone());
            }
            AppIntent::AddRelatedTo { uid, related_uid }
            | AppIntent::RemoveRelatedTo { uid, related_uid } => {
                primary_uid = Some(uid.clone());
                potential_uids.push(uid.clone());
                potential_uids.push(related_uid.clone());
            }
            _ => {}
        }

        let mut old_states = HashMap::new();
        for u in &potential_uids {
            if let Some(t) = self.get_task_ref(u) {
                old_states.insert(u.clone(), t.clone());
            }
        }

        let summary_text = primary_uid
            .as_ref()
            .and_then(|u| self.get_summary(u))
            .unwrap_or_default();

        let mut actions = Vec::new();
        match intent {
            AppIntent::CompleteTree { uid } => {
                // Complete the root before its descendants: when the root is
                // recurring, completing it resets already-done descendants, so
                // the children must be (re)completed after that reset for the
                // tree to end up fully done.
                let mut uids_to_complete = vec![uid.clone()];
                uids_to_complete.extend(self.get_descendant_uids(uid));

                let target_status = if let Some(t) = self.get_task_ref(uid) {
                    if t.status.is_done() {
                        crate::model::TaskStatus::NeedsAction
                    } else {
                        crate::model::TaskStatus::Completed
                    }
                } else {
                    crate::model::TaskStatus::Completed
                };

                for u in uids_to_complete {
                    if let Some(t) = self.get_task_ref(&u) {
                        // Prevent structural notes and journal pages from being completed
                        if t.is_note_like() && target_status.is_done() {
                            continue;
                        }
                    }

                    if let Some((primary, secondary, children)) =
                        self.set_status(&u, target_status, false)
                    {
                        if let Some(sec) = secondary {
                            actions.push(JournalAction::Create(primary));
                            actions.push(JournalAction::Update(sec));
                        } else {
                            actions.push(JournalAction::Update(primary));
                        }
                        for c in children {
                            actions.push(JournalAction::Update(c));
                        }
                    }
                }
            }
            AppIntent::ToggleTask { uid } => {
                if let Some((primary, secondary, children)) = self.toggle_task(uid) {
                    if let Some(sec) = secondary {
                        actions.push(JournalAction::Create(primary));
                        actions.push(JournalAction::Update(sec));
                    } else {
                        actions.push(JournalAction::Update(primary));
                    }
                    for c in children {
                        actions.push(JournalAction::Update(c));
                    }
                }
            }
            AppIntent::ToggleTaskShift { uid } => {
                if let Some((primary, secondary, children)) = self.toggle_task_shift(uid) {
                    if let Some(sec) = secondary {
                        actions.push(JournalAction::Create(primary));
                        actions.push(JournalAction::Update(sec));
                    } else {
                        actions.push(JournalAction::Update(primary));
                    }
                    for c in children {
                        actions.push(JournalAction::Update(c));
                    }
                }
            }
            AppIntent::DeleteTask { uid } => {
                let cleanup_actions = self.cleanup_references(uid);
                actions.extend(cleanup_actions);

                if let Some((deleted, trashed_opt)) =
                    self.soft_delete_task(uid, config.trash_retention_days)
                {
                    actions.push(JournalAction::Delete(deleted));
                    if let Some(trashed) = trashed_opt {
                        actions.push(JournalAction::Create(trashed));
                    }
                }
            }
            AppIntent::DeleteTaskTree { uid } => {
                let uids = self.get_descendant_uids(uid);
                let mut all_uids = uids;
                all_uids.push(uid.clone());

                let pairs = self.soft_delete_task_tree(uid, config.trash_retention_days);
                for (deleted, trashed_opt) in pairs {
                    actions.push(JournalAction::Delete(deleted));
                    if let Some(trashed) = trashed_opt {
                        actions.push(JournalAction::Create(trashed));
                    }
                }

                for u in &all_uids {
                    actions.extend(self.cleanup_references(u));
                }
            }
            AppIntent::DeleteTasks { uids } => {
                let mut processed_uids = HashSet::new();
                for uid in uids {
                    if processed_uids.contains(uid) {
                        continue;
                    }
                    let desc = self.get_descendant_uids(uid);
                    processed_uids.insert(uid.clone());
                    for d in &desc {
                        processed_uids.insert(d.clone());
                    }

                    let pairs = self.soft_delete_task_tree(uid, config.trash_retention_days);
                    for (deleted, trashed_opt) in pairs {
                        actions.push(JournalAction::Delete(deleted));
                        if let Some(trashed) = trashed_opt {
                            actions.push(JournalAction::Create(trashed));
                        }
                    }

                    actions.extend(self.cleanup_references(uid));
                    for u in &desc {
                        actions.extend(self.cleanup_references(u));
                    }
                }
            }
            AppIntent::CancelTask { uid } => {
                if let Some((primary, secondary, children)) =
                    self.set_status(uid, crate::model::TaskStatus::Cancelled, false)
                {
                    if let Some(sec) = secondary {
                        actions.push(JournalAction::Create(primary));
                        actions.push(JournalAction::Update(sec));
                    } else {
                        actions.push(JournalAction::Update(primary));
                    }
                    for c in children {
                        actions.push(JournalAction::Update(c));
                    }
                }
            }
            AppIntent::EndRecurrence { uid } => {
                if let Some(updated) = self.end_recurrence(uid) {
                    actions.push(JournalAction::Update(updated));
                }
            }
            AppIntent::ChangePriority { uid, delta } => {
                if let Some(updated) = self.change_priority(uid, *delta, config.default_priority) {
                    actions.push(JournalAction::Update(updated));
                }
            }
            AppIntent::StartTask { uid } => {
                let updated = self.set_status_in_process(uid);
                actions.extend(updated.into_iter().map(JournalAction::Update));
            }
            AppIntent::PauseTask { uid } => {
                let updated = self.pause_task(uid);
                actions.extend(updated.into_iter().map(JournalAction::Update));
            }
            AppIntent::StopTask { uid } => {
                let updated = self.stop_task(uid);
                actions.extend(updated.into_iter().map(JournalAction::Update));
            }
            AppIntent::MoveTask { uid, target_href } => {
                let safe_target = crate::storage::safe_target_href(target_href).to_string();
                if let Some((orig, updated)) = self.move_task(uid, safe_target.clone()) {
                    actions.extend(Self::move_journal_actions(orig, updated, safe_target));
                }
            }
            AppIntent::MoveTaskTree { uid, target_href } => {
                let safe_target = crate::storage::safe_target_href(target_href).to_string();

                let mut uids = self.get_descendant_uids(uid);
                uids.push(uid.clone());

                for u in uids {
                    if let Some((orig, updated)) = self.move_task(&u, safe_target.clone()) {
                        actions.extend(Self::move_journal_actions(
                            orig,
                            updated,
                            safe_target.clone(),
                        ));
                    }
                }
            }
            AppIntent::DuplicateTaskTree { uid } => {
                let new_tasks = self.duplicate_task_tree(uid);
                actions.extend(new_tasks.into_iter().map(JournalAction::Create));
            }
            AppIntent::RestoreTaskTree { uid } => {
                for (orig, updated, target) in self.restore_task_tree(uid, config) {
                    actions.extend(Self::move_journal_actions(orig, updated, target));
                }
            }
            AppIntent::ReplaceDependency {
                uid,
                old_dep,
                new_dep,
            } => {
                if let Some(updated) = self.replace_dependency(uid, old_dep, new_dep.clone()) {
                    actions.push(JournalAction::Update(updated));
                }
            }
            AppIntent::ReplaceRelation {
                uid,
                old_rel,
                new_rel,
            } => {
                if let Some(updated) = self.replace_relation(uid, old_rel, new_rel.clone()) {
                    actions.push(JournalAction::Update(updated));
                }
            }
            AppIntent::RemoveParent { uid } => {
                let new_parent = self
                    .get_task_ref(uid)
                    .and_then(|t| t.parent_uid.as_ref())
                    .and_then(|p_uid| self.get_task_ref(p_uid))
                    .and_then(|p| p.parent_uid.clone());

                if let Ok(updated) = self.set_parent(uid, new_parent) {
                    actions.push(JournalAction::Update(updated));
                }
            }
            AppIntent::MakeChild { uid, parent_uid } => {
                if let Ok(updated) = self.set_parent(uid, Some(parent_uid.clone())) {
                    actions.push(JournalAction::Update(updated));
                }
            }
            AppIntent::MoveNodeUp { uid } => {
                actions.extend(self.move_manual_node(uid, true));
            }
            AppIntent::MoveNodeDown { uid } => {
                actions.extend(self.move_manual_node(uid, false));
            }
            AppIntent::AddDependency { uid, blocker_uid } => {
                if let Some(updated) = self.add_dependency(uid, blocker_uid.clone()) {
                    actions.push(JournalAction::Update(updated));
                }
            }
            AppIntent::RemoveDependency { uid, blocker_uid } => {
                if let Some(updated) = self.remove_dependency(uid, blocker_uid) {
                    actions.push(JournalAction::Update(updated));
                }
            }
            AppIntent::AddRelatedTo { uid, related_uid } => {
                if let Some(updated) = self.add_related_to(uid, related_uid.clone()) {
                    actions.push(JournalAction::Update(updated));
                }
            }
            AppIntent::RemoveRelatedTo { uid, related_uid } => {
                if let Some(updated) = self.remove_related_to(uid, related_uid) {
                    actions.push(JournalAction::Update(updated));
                }
            }
            AppIntent::TogglePin { uid } => {
                if let Some((task, _)) = self.get_task_mut(uid) {
                    task.pinned = !task.pinned;
                    task.sequence += 1;
                    let updated = task.clone();
                    actions.push(JournalAction::Update(updated));
                }
            }
            AppIntent::ToggleArchive { uid } => {
                if let Some((task, _)) = self.get_task_mut(uid) {
                    task.archived = !task.archived;
                    task.sequence += 1;
                    let updated = task.clone();
                    actions.push(JournalAction::Update(updated));
                }
            }
            AppIntent::ToggleTreeCollapse { uid } => {
                let is_parent = self.children_index.contains_key(uid);

                if let Some((task, _)) = self.get_task_mut(uid)
                    && (is_parent || task.collapsed)
                {
                    task.collapsed = !task.collapsed;
                    task.sequence += 1;
                    let updated = task.clone();
                    actions.push(JournalAction::Update(updated));
                }
            }
            AppIntent::SetTreeCollapse { uid, collapsed } => {
                let is_parent = self.children_index.contains_key(uid);

                if let Some((task, _)) = self.get_task_mut(uid)
                    && (is_parent || task.collapsed)
                    && task.collapsed != *collapsed
                {
                    task.collapsed = *collapsed;
                    task.sequence += 1;
                    let updated = task.clone();
                    actions.push(JournalAction::Update(updated));
                }
            }
            _ => {} // Ignore session intents
        }

        // 3. Build reverse actions automatically
        let mut reverse_actions = Vec::new();
        for act in &actions {
            match act {
                JournalAction::Create(t) => reverse_actions.push(JournalAction::Delete(t.clone())),
                JournalAction::Update(t) => {
                    if let Some(old) = old_states.get(&t.uid) {
                        reverse_actions.push(JournalAction::Update(old.clone()));
                    } else {
                        reverse_actions.push(JournalAction::Delete(t.clone()));
                    }
                }
                JournalAction::Delete(t) => {
                    if let Some(old) = old_states.get(&t.uid) {
                        reverse_actions.push(JournalAction::Create(old.clone()));
                    } else {
                        reverse_actions.push(JournalAction::Create(t.clone()));
                    }
                }
                JournalAction::Move(t, _target) => {
                    if let Some(old) = old_states.get(&t.uid) {
                        reverse_actions
                            .push(JournalAction::Move(t.clone(), old.calendar_href.clone()));
                    }
                }
            }
        }
        reverse_actions.reverse();

        let desc = match intent {
            AppIntent::ToggleTask { uid } | AppIntent::ToggleTaskShift { uid } => {
                if let Some(old) = old_states.get(uid) {
                    if old.status.is_done() {
                        rust_i18n::t!("intent_desc_marked_pending").to_string()
                    } else {
                        rust_i18n::t!("intent_desc_marked_completed").to_string()
                    }
                } else {
                    rust_i18n::t!("intent_desc_status_change").to_string()
                }
            }
            AppIntent::CompleteTree { .. } => {
                rust_i18n::t!("intent_desc_completed_tree").to_string()
            }
            AppIntent::CancelTask { .. } => rust_i18n::t!("intent_desc_cancelled").to_string(),
            AppIntent::EndRecurrence { .. } => {
                rust_i18n::t!("intent_desc_end_recurrence").to_string()
            }
            AppIntent::DeleteTask { .. } => rust_i18n::t!("intent_desc_deleted_task").to_string(),
            AppIntent::DeleteTasks { uids } => {
                if uids.len() == 1 {
                    rust_i18n::t!("intent_desc_deleted_task").to_string()
                } else {
                    rust_i18n::t!("intent_desc_deleted_tasks").to_string()
                }
            }
            AppIntent::DeleteTaskTree { .. } => {
                rust_i18n::t!("intent_desc_deleted_tree").to_string()
            }
            AppIntent::MoveTask { .. } => rust_i18n::t!("intent_desc_moved_task").to_string(),
            AppIntent::MoveTaskTree { .. } => rust_i18n::t!("intent_desc_moved_tree").to_string(),
            AppIntent::RestoreTaskTree { .. } => {
                rust_i18n::t!("intent_desc_restored_tree").to_string()
            }
            AppIntent::ChangePriority { delta, .. } => {
                if *delta > 0 {
                    rust_i18n::t!("intent_desc_increased_priority").to_string()
                } else {
                    rust_i18n::t!("intent_desc_decreased_priority").to_string()
                }
            }
            AppIntent::StartTask { .. } => rust_i18n::t!("intent_desc_started_timer").to_string(),
            AppIntent::PauseTask { .. } => rust_i18n::t!("intent_desc_paused_timer").to_string(),
            AppIntent::StopTask { .. } => rust_i18n::t!("intent_desc_stopped_timer").to_string(),
            AppIntent::MakeChild { .. } => rust_i18n::t!("intent_desc_indented").to_string(),
            AppIntent::RemoveParent { .. } => rust_i18n::t!("intent_desc_outdented").to_string(),
            AppIntent::MoveNodeUp { .. } => rust_i18n::t!("intent_desc_moved_up").to_string(),
            AppIntent::MoveNodeDown { .. } => rust_i18n::t!("intent_desc_moved_down").to_string(),
            AppIntent::AddDependency { .. } => {
                rust_i18n::t!("intent_desc_added_dependency").to_string()
            }
            AppIntent::RemoveDependency { .. } => {
                rust_i18n::t!("intent_desc_removed_dependency").to_string()
            }
            AppIntent::AddRelatedTo { .. } => {
                rust_i18n::t!("intent_desc_added_relation").to_string()
            }
            AppIntent::RemoveRelatedTo { .. } => {
                rust_i18n::t!("intent_desc_removed_relation").to_string()
            }
            AppIntent::TogglePin { uid } => {
                if let Some(old) = old_states.get(uid) {
                    if old.pinned {
                        rust_i18n::t!("intent_desc_unpinned").to_string()
                    } else {
                        rust_i18n::t!("intent_desc_pinned").to_string()
                    }
                } else {
                    rust_i18n::t!("intent_desc_toggled_pin").to_string()
                }
            }
            AppIntent::ToggleArchive { uid } => {
                if let Some(old) = old_states.get(uid) {
                    if old.archived {
                        rust_i18n::t!("intent_desc_unarchived").to_string()
                    } else {
                        rust_i18n::t!("intent_desc_archived").to_string()
                    }
                } else {
                    rust_i18n::t!("intent_desc_toggled_archive").to_string()
                }
            }
            AppIntent::ToggleTreeCollapse { uid } | AppIntent::SetTreeCollapse { uid, .. } => {
                if let Some(old) = old_states.get(uid) {
                    if old.collapsed {
                        rust_i18n::t!("intent_desc_expanded_tree").to_string()
                    } else {
                        rust_i18n::t!("intent_desc_collapsed_tree").to_string()
                    }
                } else {
                    rust_i18n::t!("intent_desc_toggled_tree").to_string()
                }
            }
            AppIntent::DuplicateTaskTree { .. } => {
                rust_i18n::t!("intent_desc_duplicated").to_string()
            }
            AppIntent::ReplaceDependency { .. } | AppIntent::ReplaceRelation { .. } => {
                rust_i18n::t!("intent_desc_fixed_relationship").to_string()
            }
            _ => rust_i18n::t!("intent_desc_action").to_string(),
        };

        let full_desc = if summary_text.is_empty() {
            desc
        } else {
            let trunc = if summary_text.chars().count() > 30 {
                format!("{}...", summary_text.chars().take(27).collect::<String>())
            } else {
                summary_text
            };
            format!("{}: {}", desc, trunc)
        };

        (actions, reverse_actions, full_desc, primary_uid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Task, TaskStatus};

    fn make_task(uid: &str, parent_uid: Option<&str>, status: TaskStatus, collapsed: bool) -> Task {
        Task {
            uid: uid.to_string(),
            summary: uid.to_string(),
            description: String::new(),
            status,
            estimated_duration: None,
            estimated_duration_max: None,
            due: None,
            dtstart: None,
            alarms: vec![],
            exdates: vec![],
            priority: 5,
            percent_complete: None,
            parent_uid: parent_uid.map(|s| s.to_string()),
            dependencies: vec![],
            related_to: vec![],
            etag: String::new(),
            href: String::new(),
            calendar_href: "local://default".to_string(),
            categories: vec![],
            depth: 0,
            rrule: None,
            locations: vec![],
            url: None,
            geo: None,
            collapsed,
            pinned: false,
            is_note: false,
            manual_block: false,
            permanent: false,
            is_journal: false,
            flat: false,
            archived: false,
            is_event: false,
            manual_sort: false,
            sort_position: String::new(),
            time_spent_seconds: 0,
            last_started_at: None,
            sessions: vec![],
            unmapped_properties: vec![],
            sequence: 0,
            raw_alarms: vec![],
            raw_components: vec![],
            create_event: None,
            goal: None,
            inline_media: std::collections::HashMap::new(),
            media_quarantined: false,
            // Transient fields
            target_collection: None,
            is_blocked: false,
            is_implicitly_blocked: false,
            is_implicitly_future: false,
            has_subtasks: false,
            has_visible_subtasks: false,
            sort_rank: 0,
            effective_priority: 5,
            effective_due: None,
            effective_dtstart: None,
            visible_categories: vec![],
            visible_locations: vec![],
            has_blocking_tasks: false,
            has_related_tasks: false,
            is_future_start: false,
            is_overdue: false,
            is_due_today: false,
            tree_location_count: 0,
            is_search_context: false,
            transient_is_paused: false,
            transient_recent_ts: 0,
            transient_desc_tags: Vec::new(),
            transient_desc_locs: Vec::new(),
            cached_has_subtasks: None,
        }
    }

    #[test]
    fn test_collapsed_tree_children_not_orphaned() {
        // Create a parent task with collapsed flag and two children
        let parent = make_task("parent", None, TaskStatus::NeedsAction, true);
        let child1 = make_task("child1", Some("parent"), TaskStatus::NeedsAction, false);
        let child2 = make_task("child2", Some("parent"), TaskStatus::NeedsAction, false);

        let tasks = vec![parent, child1, child2];
        let expanded_groups = HashSet::new();

        let result = organize_hierarchy(
            tasks,
            HierarchyOptions {
                default_priority: 5,
                sort_standard_by_priority: false,
                expanded_groups: &expanded_groups,
                max_done_roots: 10,
                max_done_subtasks: 10,
                search_active: false,
                sort_preset: crate::config::SortPreset::UrgentStartedDue,
                search_collapsed_tasks: &HashSet::new(),
                focused_task_uid: None,
                paused_sort_behavior: crate::config::PausedSortBehavior::default(),
                sort_tiebreak_recent: false,
            },
        );

        // Extract task UIDs from the result
        let result_uids: Vec<String> = result
            .into_iter()
            .filter_map(|item| match item {
                TaskListItem::Task(t) => Some(t.uid),
                _ => None,
            })
            .collect();

        // The parent should be present, but children should NOT appear as orphans at root level
        assert!(
            result_uids.contains(&"parent".to_string()),
            "Parent should be present"
        );
        // Children should NOT be in the result since parent is collapsed and we're not searching
        assert!(
            !result_uids.contains(&"child1".to_string()),
            "Child1 should not appear when parent is collapsed"
        );
        assert!(
            !result_uids.contains(&"child2".to_string()),
            "Child2 should not appear when parent is collapsed"
        );
    }

    #[test]
    fn test_collapsed_tree_with_done_children_not_orphaned() {
        // Create a parent task with collapsed flag and two done children
        let parent = make_task("parent", None, TaskStatus::NeedsAction, true);
        let child1 = make_task("child1", Some("parent"), TaskStatus::Completed, false);
        let child2 = make_task("child2", Some("parent"), TaskStatus::Completed, false);

        let tasks = vec![parent, child1, child2];
        let expanded_groups = HashSet::new();

        let result = organize_hierarchy(
            tasks,
            HierarchyOptions {
                default_priority: 5,
                sort_standard_by_priority: false,
                expanded_groups: &expanded_groups,
                max_done_roots: 10,
                max_done_subtasks: 1, // max_done_subtasks = 1, so only 1 done child shown, 1 hidden
                search_active: false,
                sort_preset: crate::config::SortPreset::UrgentStartedDue,
                search_collapsed_tasks: &HashSet::new(),
                focused_task_uid: None,
                paused_sort_behavior: crate::config::PausedSortBehavior::default(),
                sort_tiebreak_recent: false,
            },
        );

        let result_uids: Vec<String> = result
            .into_iter()
            .filter_map(|item| match item {
                TaskListItem::Task(t) => Some(t.uid),
                _ => None,
            })
            .collect();

        // Parent should be present
        assert!(
            result_uids.contains(&"parent".to_string()),
            "Parent should be present"
        );
        // At most 1 child should appear (due to max_done_subtasks=1)
        let child_count = result_uids
            .iter()
            .filter(|u| u.starts_with("child"))
            .count();
        assert!(
            child_count <= 1,
            "At most 1 child should appear due to truncation"
        );
        // The hidden child should NOT appear as orphan
        // If child1 is shown, child2 should not be orphaned; if child2 is shown, child1 should not be orphaned
    }

    #[test]
    fn test_truncated_done_tasks_not_orphaned() {
        // Create 5 done tasks at root level with max_done_roots=3
        // Note: the logic uses saturating_sub(1) so with limit=3, it shows 2 and hides the rest
        let tasks: Vec<Task> = (0..5)
            .map(|i| make_task(&format!("done{}", i), None, TaskStatus::Completed, false))
            .collect();

        let expanded_groups = HashSet::new();

        let result = organize_hierarchy(
            tasks,
            HierarchyOptions {
                default_priority: 5,
                sort_standard_by_priority: false,
                expanded_groups: &expanded_groups,
                max_done_roots: 3, // max_done_roots = 3, so 2 shown (3-1), 3 hidden
                max_done_subtasks: 10,
                search_active: false,
                sort_preset: crate::config::SortPreset::UrgentStartedDue,
                search_collapsed_tasks: &HashSet::new(),
                focused_task_uid: None,
                paused_sort_behavior: crate::config::PausedSortBehavior::default(),
                sort_tiebreak_recent: false,
            },
        );

        let result_uids: Vec<String> = result
            .clone()
            .into_iter()
            .filter_map(|item| match item {
                TaskListItem::Task(t) => Some(t.uid),
                _ => None,
            })
            .collect();

        // Only 2 done tasks should appear (due to truncation: limit.saturating_sub(1) = 3-1 = 2)
        assert_eq!(
            result_uids.len(),
            2,
            "Only 2 done tasks should appear at root level (3-1=2)"
        );
        // Check that there's an ExpandGroup item
        let has_expand = result
            .iter()
            .any(|item| matches!(item, TaskListItem::ExpandGroup(_, _)));
        assert!(
            has_expand,
            "Should have an ExpandGroup item for truncated tasks"
        );
    }

    #[test]
    fn subtree_time_batch_matches_per_task_aggregation() {
        let ctx = std::sync::Arc::new(crate::context::StandardContext::new(Some(
            std::env::temp_dir().join(format!("cfait-store-test-{}", uuid::Uuid::new_v4())),
        )));
        let mut store = TaskStore::new(ctx);

        let session = |start: i64, end: i64| crate::model::item::WorkSession { start, end };

        let mut root = make_task("root", None, TaskStatus::NeedsAction, false);
        root.sessions = vec![session(100, 200)];
        let mut child1 = make_task("child1", Some("root"), TaskStatus::NeedsAction, false);
        child1.sessions = vec![session(150, 250)];
        let mut grandchild =
            make_task("grandchild", Some("child1"), TaskStatus::NeedsAction, false);
        grandchild.sessions = vec![session(300, 400)];
        let mut child2 = make_task("child2", Some("root"), TaskStatus::NeedsAction, false);
        child2.last_started_at = Some(1_000); // running timer
        let mut solo = make_task("solo", None, TaskStatus::NeedsAction, false);
        solo.sessions = vec![session(500, 600)];
        let orphan = make_task("orphan", Some("missing"), TaskStatus::NeedsAction, false);

        for t in [root, child1, grandchild, child2, solo, orphan] {
            store.add_task(t);
        }

        let batch = store.compute_subtree_time_seconds();

        // Subtrees without the running timer have exact values.
        assert_eq!(batch.get("grandchild"), Some(&100));
        // child1: (150-250) and (300-400) do not overlap -> 200
        assert_eq!(batch.get("child1"), Some(&200));
        assert_eq!(batch.get("solo"), Some(&100));
        // orphan: no sessions, no children -> absent (0)
        assert!(!batch.contains_key("orphan"));

        // root and child2 include the running timer: (1000, now_ts].
        // root: (100-200) U (150-250) = (100-250) -> 150, + grandchild's 100, + timer.
        let now = chrono::Utc::now().timestamp();
        let run = now - 1_000;
        let child2_val = batch.get("child2").copied().unwrap_or(0) as i64;
        assert!(
            (run - 5 < child2_val) && (child2_val <= run),
            "child2 = {child2_val}, expected in ({}..={}]",
            run - 5,
            run
        );
        let root_val = batch.get("root").copied().unwrap_or(0) as i64;
        assert!(
            (250 + run - 5 < root_val) && (root_val <= 250 + run),
            "root = {root_val}, expected in ({}..={}]",
            250 + run - 5,
            250 + run
        );

        // Cross-check every uid against the per-task API; the per-task call
        // happens later, so its running timer is a few ms longer.
        for (uid, &batch_val) in &batch {
            let per_task = store.get_aggregated_time_seconds(uid);
            assert!(
                per_task >= batch_val && (per_task - batch_val) <= 5,
                "{uid}: per-task {per_task} outside batch {batch_val} + 5s skew"
            );
        }
    }

    #[test]
    fn alias_retroactive_priority_clamps_consistently() {
        let ctx = std::sync::Arc::new(crate::context::StandardContext::new(Some(
            std::env::temp_dir().join(format!("cfait-store-test-{}", uuid::Uuid::new_v4())),
        )));
        let mut store = TaskStore::new(ctx);

        // A task already at the max in-range priority. An out-of-range alias
        // priority (!15) clamps to 9, which equals the current value, so no
        // spurious update should be reported.
        let mut at_max = make_task("at_max", None, TaskStatus::NeedsAction, false);
        at_max.categories = vec!["work".to_string()];
        at_max.priority = 9;
        let at_max_seq = at_max.sequence;
        store.add_task(at_max);

        // A task below the clamp target should be updated to 9.
        let mut below = make_task("below", None, TaskStatus::NeedsAction, false);
        below.categories = vec!["work".to_string()];
        below.priority = 5;
        store.add_task(below);

        let modified = store.apply_alias_retroactively("work", &["!15".to_string()]);

        let modified_uids: Vec<&str> = modified.iter().map(|t| t.uid.as_str()).collect();
        assert!(
            modified_uids.contains(&"below"),
            "below-max task should be updated, got {modified_uids:?}"
        );
        assert!(
            !modified_uids.contains(&"at_max"),
            "at-max task must not be spuriously re-saved, got {modified_uids:?}"
        );

        // at_max keeps its priority and sequence untouched.
        let at_max_now = store.get_task_ref("at_max").unwrap();
        assert_eq!(at_max_now.priority, 9);
        assert_eq!(at_max_now.sequence, at_max_seq);

        // below is clamped to 9.
        let below_now = store.get_task_ref("below").unwrap();
        assert_eq!(below_now.priority, 9);
    }

    #[test]
    fn journal_subpages_hidden_from_main_list() {
        let ctx = std::sync::Arc::new(crate::context::StandardContext::new(Some(
            std::env::temp_dir().join(format!("cfait-store-test-{}", uuid::Uuid::new_v4())),
        )));
        let mut store = TaskStore::new(ctx);

        let journal = |uid: &str, parent: Option<&str>| {
            let mut t = make_task(uid, parent, TaskStatus::NeedsAction, false);
            t.is_journal = true;
            t
        };

        // A root page with sub-pages, one of which carries a legacy is_note flag.
        let page = journal("page", None);
        let subpage = journal("subpage", Some("page"));
        let mut note_subpage = journal("note_subpage", Some("page"));
        note_subpage.is_note = true;
        let container = journal("container", Some("page"));
        let nested = journal("nested", Some("container"));
        let mut pinned_subpage = journal("pinned_subpage", Some("page"));
        pinned_subpage.pinned = true;

        // A root journal with a legacy is_note flag, a bare root journal, and
        // a journal carrying tasks.
        let mut root_note = journal("root_note", None);
        root_note.is_note = true;
        let root_plain = journal("root_plain", None);
        let journal_with_tasks = journal("journal_with_tasks", None);

        // A journal attached to a regular task, plus that task and a child task.
        let task1 = make_task("task1", None, TaskStatus::NeedsAction, false);
        let attached = journal("attached", Some("task1"));
        let child_task = make_task(
            "child_task",
            Some("journal_with_tasks"),
            TaskStatus::NeedsAction,
            false,
        );

        for t in [
            page,
            subpage,
            note_subpage,
            container,
            nested,
            pinned_subpage,
            root_note,
            root_plain,
            journal_with_tasks,
            task1,
            attached,
            child_task,
        ] {
            store.add_task(t);
        }

        let hidden = HashSet::new();
        let categories = HashSet::new();
        let locations = HashSet::new();
        let aliases = HashMap::new();
        let collapsed = HashSet::new();
        let done_groups = HashSet::new();
        let tags = HashSet::new();
        let locs_expanded = HashSet::new();
        let res = store.filter(FilterOptions {
            active_cal_href: None,
            hidden_calendars: &hidden,
            calendars: &[],
            selected_categories: &categories,
            selected_locations: &locations,
            match_all_categories: false,
            search_term: "",
            hide_completed_global: false,
            hide_fully_completed_tags: false,
            hide_aliases_in_sidebar: false,
            cutoff_date: None,
            min_duration: None,
            max_duration: None,
            include_unset_duration: true,
            urgent_days: 7,
            urgent_prio: 9,
            default_priority: 5,
            start_grace_period_days: 0,
            sort_standard_by_priority: false,
            sort_preset: crate::config::SortPreset::UrgentStartedDue,
            expanded_done_groups: &done_groups,
            expanded_tags: &tags,
            expanded_locations: &locs_expanded,
            max_done_roots: 10,
            max_done_subtasks: 10,
            tag_aliases: &aliases,
            search_collapsed_tasks: &collapsed,
            focused_task_uid: None,
            paused_sort_behavior: crate::config::PausedSortBehavior::default(),
            sort_tiebreak_recent: false,
            default_reminder_time: chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap(),
        });

        let uids: HashSet<&str> = res
            .items
            .iter()
            .filter_map(|item| match item {
                TaskListItem::Task(t) => Some(t.uid.as_str()),
                _ => None,
            })
            .collect();

        // Regular tasks and journals that carry tasks stay in the list.
        assert!(uids.contains("task1"));
        assert!(uids.contains("journal_with_tasks"));
        assert!(uids.contains("child_task"));
        // A journal attached to a regular task stays visible.
        assert!(uids.contains("attached"));
        // A root journal with a legacy is_note flag is hidden like any bare
        // root journal.
        assert!(!uids.contains("root_note"));
        assert!(!uids.contains("root_plain"));
        // The top-level page is visible (it has children); its sub-pages are not,
        // even when they carry a legacy is_note flag.
        assert!(uids.contains("page"));
        assert!(!uids.contains("subpage"));
        assert!(!uids.contains("note_subpage"));
        assert!(!uids.contains("nested"));
        // A pinned sub-page and a container page stay visible.
        assert!(uids.contains("pinned_subpage"));
        assert!(uids.contains("container"));
    }

    #[test]
    fn journal_task_parent_pages_grouped_under_context_row() {
        let ctx = std::sync::Arc::new(crate::context::StandardContext::new(Some(
            std::env::temp_dir().join(format!("cfait-store-test-{}", uuid::Uuid::new_v4())),
        )));
        let mut store = TaskStore::new(ctx);

        let journal = |uid: &str, parent: Option<&str>| {
            let mut t = make_task(uid, parent, TaskStatus::NeedsAction, false);
            t.is_journal = true;
            t
        };

        // A regular task tree with pages attached at several levels, a lone
        // task with a page, a plain root page, a page nested under another
        // page, and a page with a dangling parent.
        let construction = make_task("construction", None, TaskStatus::NeedsAction, false);
        let roof = make_task("roof", Some("construction"), TaskStatus::NeedsAction, false);
        let phase5 = make_task(
            "phase5",
            Some("construction"),
            TaskStatus::NeedsAction,
            false,
        );
        let gutter = journal("gutter", Some("roof"));
        let petflap = journal("petflap", Some("phase5"));
        let cyclone = journal("cyclone", Some("phase5"));
        let direct = journal("direct", Some("construction"));
        let solo_parent = make_task("solo_parent", None, TaskStatus::NeedsAction, false);
        let solo = journal("solo", Some("solo_parent"));
        let root_page = journal("root_page", None);
        let container = journal("container", None);
        let subpage = journal("subpage", Some("container"));
        let dangling = journal("dangling", Some("missing_uid"));

        for t in [
            construction,
            roof,
            phase5,
            gutter,
            petflap,
            cyclone,
            direct,
            solo_parent,
            solo,
            root_page,
            container,
            subpage,
            dangling,
        ] {
            store.add_task(t);
        }

        let mut expanded: HashSet<String> = HashSet::new();
        expanded.insert("j:pages".to_string());
        let hidden = HashSet::new();
        let categories = HashSet::new();
        let locations = HashSet::new();
        let aliases = HashMap::new();
        let collapsed = HashSet::new();
        let done_groups = HashSet::new();
        let locs_expanded = HashSet::new();
        let res = store.filter(FilterOptions {
            active_cal_href: None,
            hidden_calendars: &hidden,
            calendars: &[],
            selected_categories: &categories,
            selected_locations: &locations,
            match_all_categories: false,
            search_term: "",
            hide_completed_global: false,
            hide_fully_completed_tags: false,
            hide_aliases_in_sidebar: false,
            cutoff_date: None,
            min_duration: None,
            max_duration: None,
            include_unset_duration: true,
            urgent_days: 7,
            urgent_prio: 9,
            default_priority: 5,
            start_grace_period_days: 0,
            sort_standard_by_priority: false,
            sort_preset: crate::config::SortPreset::UrgentStartedDue,
            expanded_done_groups: &done_groups,
            expanded_tags: &expanded,
            expanded_locations: &locs_expanded,
            max_done_roots: 10,
            max_done_subtasks: 10,
            tag_aliases: &aliases,
            search_collapsed_tasks: &collapsed,
            focused_task_uid: None,
            paused_sort_behavior: crate::config::PausedSortBehavior::default(),
            sort_tiebreak_recent: false,
            default_reminder_time: chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap(),
        });

        let entries: Vec<(&str, bool, bool, usize)> = res
            .journal_pages
            .iter()
            .map(|p| (p.key.as_str(), p.is_task, p.is_context, p.depth))
            .collect();

        // The pages section nests sub-pages under their page, and groups the
        // task-attached pages after the plain root pages under their merged
        // ancestor trie: one group per topmost ancestor task, with nested
        // ancestor nodes and pages at increasing depths. Petflap and cyclone
        // share phase5, gutter sits under roof — all inside the construction
        // tree, so a single group nests them all. A page with a lone chain
        // (solo) groups under its direct parent. A dangling parent stays a
        // root.
        let expected = vec![
            ("j:pages", false, false, 0),
            ("container", true, false, 1),
            ("subpage", true, false, 2),
            ("dangling", true, false, 1),
            ("root_page", true, false, 1),
            ("construction", false, true, 1),
            ("direct", true, false, 2),
            ("phase5", false, true, 2),
            ("cyclone", true, false, 3),
            ("petflap", true, false, 3),
            ("roof", false, true, 2),
            ("gutter", true, false, 3),
            ("solo_parent", false, true, 1),
            ("solo", true, false, 2),
        ];
        assert_eq!(entries, expected);
    }

    #[test]
    fn journal_pages_archive_section() {
        let ctx = std::sync::Arc::new(crate::context::StandardContext::new(Some(
            std::env::temp_dir().join(format!("cfait-store-test-{}", uuid::Uuid::new_v4())),
        )));
        let mut store = TaskStore::new(ctx);

        let journal = |uid: &str, parent: Option<&str>| {
            let mut t = make_task(uid, parent, TaskStatus::NeedsAction, false);
            t.is_journal = true;
            t
        };

        // A completed task auto-archives its sub-page (and the page's own
        // sub-pages move with it); an active task keeps its page in Pages.
        let done_task = make_task("done_task", None, TaskStatus::Completed, false);
        let done_page = journal("done_page", Some("done_task"));
        let done_child = journal("done_child", Some("done_page"));
        let active_task = make_task("active_task", None, TaskStatus::NeedsAction, false);
        let active_page = journal("active_page", Some("active_task"));
        // A page flagged `is:archived` moves to the Archive, its sub-page
        // with it — including one flagged while parented to a dated entry.
        let mut flagged = journal("flagged", None);
        flagged.archived = true;
        let flagged_child = journal("flagged_child", Some("flagged"));
        let mut flagged_dated_child = journal("flagged_dated_child", Some("2026-10-20"));
        flagged_dated_child.archived = true;
        // A plain root page stays in Pages.
        let root_page = journal("root_page", None);
        // A dated entry stays in the Timeline, with its unflagged child page.
        let mut dated = journal("2026-10-20", None);
        dated.dtstart = Some(crate::model::DateType::AllDay(
            chrono::NaiveDate::from_ymd_opt(2026, 10, 20).unwrap(),
        ));
        let dated_child = journal("dated_child", Some("2026-10-20"));

        for t in [
            done_task,
            done_page,
            done_child,
            active_task,
            active_page,
            flagged,
            flagged_child,
            flagged_dated_child,
            root_page,
            dated,
            dated_child,
        ] {
            store.add_task(t);
        }

        let mut expanded: HashSet<String> = HashSet::new();
        for key in [
            "j:pages",
            "j:timeline",
            "j:y:2026",
            "j:m:2026:10",
            "j:archive",
        ] {
            expanded.insert(key.to_string());
        }
        let hidden = HashSet::new();
        let categories = HashSet::new();
        let locations = HashSet::new();
        let aliases = HashMap::new();
        let collapsed = HashSet::new();
        let done_groups = HashSet::new();
        let locs_expanded = HashSet::new();
        let res = store.filter(FilterOptions {
            active_cal_href: None,
            hidden_calendars: &hidden,
            calendars: &[],
            selected_categories: &categories,
            selected_locations: &locations,
            match_all_categories: false,
            search_term: "",
            hide_completed_global: false,
            hide_fully_completed_tags: false,
            hide_aliases_in_sidebar: false,
            cutoff_date: None,
            min_duration: None,
            max_duration: None,
            include_unset_duration: true,
            urgent_days: 7,
            urgent_prio: 9,
            default_priority: 5,
            start_grace_period_days: 0,
            sort_standard_by_priority: false,
            sort_preset: crate::config::SortPreset::UrgentStartedDue,
            expanded_done_groups: &done_groups,
            expanded_tags: &expanded,
            expanded_locations: &locs_expanded,
            max_done_roots: 10,
            max_done_subtasks: 10,
            tag_aliases: &aliases,
            search_collapsed_tasks: &collapsed,
            focused_task_uid: None,
            paused_sort_behavior: crate::config::PausedSortBehavior::default(),
            sort_tiebreak_recent: false,
            default_reminder_time: chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap(),
        });

        let entries: Vec<(&str, bool, bool, usize)> = res
            .journal_pages
            .iter()
            .map(|p| (p.key.as_str(), p.is_task, p.is_context, p.depth))
            .collect();

        // Pages keeps the plain root and the page under the active task;
        // Timeline keeps the dated entry with its child page; Archive
        // collects the flagged page (with its sub-page) and the sub-page of
        // the completed task (with its own sub-page) below Wiki & Timeline.
        let expected = vec![
            ("j:pages", false, false, 0),
            ("root_page", true, false, 1),
            ("active_task", false, true, 1),
            ("active_page", true, false, 2),
            ("j:timeline", false, false, 0),
            ("j:y:2026", false, false, 1),
            ("j:m:2026:10", false, false, 2),
            ("2026-10-20", true, false, 3),
            ("dated_child", true, false, 4),
            ("j:archive", false, false, 0),
            ("flagged", true, false, 1),
            ("flagged_child", true, false, 2),
            ("flagged_dated_child", true, false, 1),
            ("done_task", false, true, 1),
            ("done_page", true, false, 2),
            ("done_child", true, false, 3),
        ];
        assert_eq!(entries, expected);
    }

    #[test]
    fn end_recurrence_marks_master_done_and_caps_rrule() {
        let ctx = std::sync::Arc::new(crate::context::StandardContext::new(Some(
            std::env::temp_dir().join(format!("cfait-store-test-{}", uuid::Uuid::new_v4())),
        )));
        let mut store = TaskStore::new(ctx);

        let mut master = make_task("master", None, TaskStatus::NeedsAction, false);
        master.rrule = Some("FREQ=DAILY;INTERVAL=1".to_string());
        master.due = Some(crate::model::DateType::AllDay(
            chrono::Local::now().date_naive(),
        ));
        store.insert_many(vec![("local://default".to_string(), vec![master])]);

        let updated = store.end_recurrence("master").expect("recurring task");
        assert_eq!(updated.status, TaskStatus::Completed);
        assert_eq!(updated.percent_complete, Some(100));
        assert!(updated.completion_date().is_some());
        let rrule = updated.rrule.as_ref().expect("rrule kept");
        let today = chrono::Local::now()
            .date_naive()
            .format("%Y%m%d")
            .to_string();
        assert!(
            rrule.contains(&format!("UNTIL={today}")),
            "rrule should be capped at today, got: {rrule}"
        );
        // No future occurrence remains after now (today's occurrence may still
        // count, so check strictly after end of today).
        let after_today = chrono::Local::now()
            .date_naive()
            .succ_opt()
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap();
        let probe = chrono::TimeZone::from_local_datetime(&chrono::Local, &after_today)
            .earliest()
            .unwrap();
        let stored = store.get_task_ref("master").unwrap();
        assert!(
            RecurrenceEngine::next_occurrence_after(stored, probe).is_none(),
            "series must not project past UNTIL"
        );

        // Idempotent on the done master, and a no-op for non-recurring tasks.
        assert!(store.end_recurrence("master").is_none());
        let plain = make_task("plain", None, TaskStatus::NeedsAction, false);
        store.insert_many(vec![("local://default".to_string(), vec![plain])]);
        assert!(store.end_recurrence("plain").is_none());
    }

    #[test]
    fn end_recurrence_never_extends_existing_until() {
        let ctx = std::sync::Arc::new(crate::context::StandardContext::new(Some(
            std::env::temp_dir().join(format!("cfait-store-test-{}", uuid::Uuid::new_v4())),
        )));
        let mut store = TaskStore::new(ctx);

        let mut master = make_task("master", None, TaskStatus::NeedsAction, false);
        master.rrule = Some("FREQ=DAILY;UNTIL=20200101".to_string());
        store.insert_many(vec![("local://default".to_string(), vec![master])]);

        let updated = store.end_recurrence("master").expect("recurring task");
        assert_eq!(
            updated.rrule.as_deref(),
            Some("FREQ=DAILY;UNTIL=20200101"),
            "an earlier UNTIL must be kept, not extended"
        );
    }

    #[test]
    fn recurring_history_snapshots_not_shown_as_subtasks() {
        let ctx = std::sync::Arc::new(crate::context::StandardContext::new(Some(
            std::env::temp_dir().join(format!("cfait-store-test-{}", uuid::Uuid::new_v4())),
        )));
        let mut store = TaskStore::new(ctx);

        // A recurring master task (e.g. "water the tomatoes", weekly).
        let mut master = make_task("master", None, TaskStatus::NeedsAction, false);
        master.rrule = Some("FREQ=WEEKLY;INTERVAL=1".to_string());

        // A legacy history snapshot: completed, non-recurring, carrying a PARENT
        // link (as some external clients write it) plus X-CFAIT-HISTORY-OF.
        let mut snap = make_task("snap", Some("master"), TaskStatus::Completed, false);
        snap.unmapped_properties.push(crate::model::RawProperty {
            key: "X-CFAIT-HISTORY-OF".to_string(),
            value: "master".to_string(),
            params: vec![],
        });

        // A legitimate sub-task of the recurring master, which must stay nested.
        let legit = make_task("legit", Some("master"), TaskStatus::NeedsAction, false);

        // insert_many is the load/sync path that runs the auto-heal cleanup.
        store.insert_many(vec![(
            "local://default".to_string(),
            vec![master, snap, legit],
        )]);

        // The history snapshot is re-linked: no parent, related to the master.
        let snap_now = store.get_task_ref("snap").expect("snap present");
        assert!(
            snap_now.parent_uid.is_none(),
            "history snapshot must not remain a sub-task"
        );
        assert!(snap_now.related_to.contains(&"master".to_string()));

        // The legitimate sub-task keeps its parent.
        let legit_now = store.get_task_ref("legit").expect("legit present");
        assert_eq!(legit_now.parent_uid.as_deref(), Some("master"));

        // The reverse children index reflects the correction.
        let children = store
            .children_index
            .get("master")
            .cloned()
            .unwrap_or_default();
        assert!(children.contains(&"legit".to_string()));
        assert!(!children.contains(&"snap".to_string()));

        // And in the rendered list the snapshot sits at the root, not nested.
        let hidden = HashSet::new();
        let categories = HashSet::new();
        let locations = HashSet::new();
        let aliases = HashMap::new();
        let collapsed = HashSet::new();
        let done_groups = HashSet::new();
        let tags = HashSet::new();
        let locs_expanded = HashSet::new();
        let res = store.filter(FilterOptions {
            active_cal_href: None,
            hidden_calendars: &hidden,
            calendars: &[],
            selected_categories: &categories,
            selected_locations: &locations,
            match_all_categories: false,
            search_term: "",
            hide_completed_global: false,
            hide_fully_completed_tags: false,
            hide_aliases_in_sidebar: false,
            cutoff_date: None,
            min_duration: None,
            max_duration: None,
            include_unset_duration: true,
            urgent_days: 7,
            urgent_prio: 9,
            default_priority: 5,
            start_grace_period_days: 0,
            sort_standard_by_priority: false,
            sort_preset: crate::config::SortPreset::UrgentStartedDue,
            expanded_done_groups: &done_groups,
            expanded_tags: &tags,
            expanded_locations: &locs_expanded,
            max_done_roots: 10,
            max_done_subtasks: 10,
            tag_aliases: &aliases,
            search_collapsed_tasks: &collapsed,
            focused_task_uid: None,
            paused_sort_behavior: crate::config::PausedSortBehavior::default(),
            sort_tiebreak_recent: false,
            default_reminder_time: chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap(),
        });

        let snap_depth = res
            .items
            .iter()
            .find_map(|item| match item {
                TaskListItem::Task(t) if t.uid == "snap" => Some(t.depth),
                _ => None,
            })
            .expect("history snapshot rendered");
        assert_eq!(snap_depth, 0, "history snapshot renders at root depth");
    }

    #[test]
    fn filter_has_presence_operators() {
        let ctx = std::sync::Arc::new(crate::context::TestContext::new());
        let mut store = TaskStore::new(ctx);
        let aliases: HashMap<String, Vec<String>> = HashMap::new();

        let mut parent = Task::new("Parent with link", &aliases, None);
        parent.uid = "parent".to_string();
        parent.description = "see https://example.com".to_string();

        let mut child = Task::new("Child", &aliases, None);
        child.uid = "child".to_string();
        child.parent_uid = Some("parent".to_string());

        let mut plain = Task::new("Plain", &aliases, None);
        plain.uid = "plain".to_string();

        store.add_task(parent);
        store.add_task(child);
        store.add_task(plain);

        let hidden = HashSet::new();
        let categories = HashSet::new();
        let locations = HashSet::new();
        let collapsed = HashSet::new();
        let done_groups = HashSet::new();
        let tags = HashSet::new();
        let locs_expanded = HashSet::new();

        let run = |store: &TaskStore, term: &str| {
            store.filter(FilterOptions {
                active_cal_href: None,
                hidden_calendars: &hidden,
                calendars: &[],
                selected_categories: &categories,
                selected_locations: &locations,
                match_all_categories: false,
                search_term: term,
                hide_completed_global: false,
                hide_fully_completed_tags: false,
                hide_aliases_in_sidebar: false,
                cutoff_date: None,
                min_duration: None,
                max_duration: None,
                include_unset_duration: true,
                urgent_days: 7,
                urgent_prio: 9,
                default_priority: 5,
                start_grace_period_days: 0,
                sort_standard_by_priority: false,
                sort_preset: crate::config::SortPreset::UrgentStartedDue,
                expanded_done_groups: &done_groups,
                expanded_tags: &tags,
                expanded_locations: &locs_expanded,
                max_done_roots: 10,
                max_done_subtasks: 10,
                tag_aliases: &aliases,
                search_collapsed_tasks: &collapsed,
                focused_task_uid: None,
                paused_sort_behavior: crate::config::PausedSortBehavior::default(),
                sort_tiebreak_recent: false,
                default_reminder_time: chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap(),
            })
        };
        let uids = |res: &crate::store::FilterResult| -> HashSet<String> {
            res.items
                .iter()
                .filter_map(|i| match i {
                    TaskListItem::Task(t) => Some(t.uid.clone()),
                    _ => None,
                })
                .collect()
        };

        // has:url matches the task carrying the link; its subtree (the child)
        // stays visible as context, but the unrelated plain task must not appear
        let res = uids(&run(&store, "has:url"));
        assert!(res.contains("parent"));
        assert!(!res.contains("plain"));

        // has:subtasks matches the parent (child may appear as subtree context,
        // but the plain task must not)
        let res = uids(&run(&store, "has:subtasks"));
        assert!(res.contains("parent"));
        assert!(!res.contains("plain"));

        // has:parent matches the child; the parent appears only as ancestor
        // context, the plain task not at all
        let res = uids(&run(&store, "has:parent"));
        assert!(res.contains("child"));
        assert!(!res.contains("plain"));

        // -has:url matches the child and the plain task (the parent only ever
        // appears as ancestor context, never as a match — the strict match set
        // is covered by the matcher tests)
        let res = uids(&run(&store, "-has:url"));
        assert!(res.contains("child"));
        assert!(res.contains("plain"));
    }

    #[test]
    fn issue_121_recurring_todo_visible_in_default_view() {
        // https://github.com/trougnouf/cfait/issues/121
        // Recurring VTODO (no DTSTART, DUE + RRULE) that fired its due alert
        // but did not appear in the TUI default view while `list --all` showed it.
        let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Radicale//NONSGML Version 3.8.3//EN\r\nBEGIN:VTODO\r\nCATEGORIES:wireguard\r\nDESCRIPTION: wireguard\r r\r\nDTSTAMP:20261021T100112Z\r\nDUE:20261025T112825Z\r\nRRULE:FREQ=WEEKLY;INTERVAL=2\r\nSTATUS:NEEDS-ACTION\r\nSUMMARY: look at easy-wg\r\nUID:afbabdf8-5639-469c-98ae-d64e75289cea\r\nEND:VTODO\r\nEND:VCALENDAR";

        let task = Task::from_ics(
            ics,
            "etag-121".to_string(),
            "/cal/afbabdf8.ics".to_string(),
            "remote://radicale/calendar".to_string(),
        )
        .expect("issue 121 ICS parses");

        assert_eq!(task.status, TaskStatus::NeedsAction, "status parsed");
        assert!(task.due.is_some(), "due parsed");
        assert!(task.rrule.is_some(), "rrule parsed");
        let uid = task.uid.clone();

        let ctx = std::sync::Arc::new(crate::context::TestContext::new());
        let mut store = TaskStore::new(ctx);
        store.add_task(task);

        let hidden = HashSet::new();
        let categories = HashSet::new();
        let locations = HashSet::new();
        let aliases = HashMap::new();
        let collapsed = HashSet::new();
        let done_groups = HashSet::new();
        let tags = HashSet::new();
        let locs_expanded = HashSet::new();

        let run_filter = |store: &TaskStore, cutoff: Option<chrono::DateTime<chrono::Utc>>| {
            store.filter(FilterOptions {
                active_cal_href: None,
                hidden_calendars: &hidden,
                calendars: &[],
                selected_categories: &categories,
                selected_locations: &locations,
                match_all_categories: false,
                search_term: "",
                hide_completed_global: false,
                hide_fully_completed_tags: false,
                hide_aliases_in_sidebar: false,
                cutoff_date: cutoff,
                min_duration: None,
                max_duration: None,
                include_unset_duration: true,
                urgent_days: 1,
                urgent_prio: 1,
                default_priority: 5,
                start_grace_period_days: 1,
                sort_standard_by_priority: false,
                sort_preset: crate::config::SortPreset::UrgentStartedDue,
                expanded_done_groups: &done_groups,
                expanded_tags: &tags,
                expanded_locations: &locs_expanded,
                max_done_roots: 10,
                max_done_subtasks: 10,
                tag_aliases: &aliases,
                search_collapsed_tasks: &collapsed,
                focused_task_uid: None,
                paused_sort_behavior: crate::config::PausedSortBehavior::default(),
                sort_tiebreak_recent: true,
                default_reminder_time: chrono::NaiveTime::from_hms_opt(8, 0, 0).unwrap(),
            })
        };

        let contains = |res: &crate::store::FilterResult| {
            res.items
                .iter()
                .any(|item| matches!(item, TaskListItem::Task(t) if t.uid == uid))
        };

        // TUI default view: cutoff = now + sort_cutoff_days (default 30)
        let tui_res = run_filter(
            &store,
            Some(chrono::Utc::now() + chrono::Duration::days(30)),
        );
        assert!(
            contains(&tui_res),
            "issue 121: recurring task must be visible in the default (TUI) view"
        );

        // cfait list --all: no cutoff
        let all_res = run_filter(&store, None);
        assert!(
            contains(&all_res),
            "issue 121: recurring task visible with list --all"
        );
    }
}
