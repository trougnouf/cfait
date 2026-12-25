// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./src/journal.rs
/*
 * cfait/src/journal.rs
 *
 * Offline action journal for syncing changes.
 *
 * This module uses an explicit `AppContext` for resolving filesystem locations.
 * All public IO functions take a `&dyn AppContext` argument; there are no
 * hidden globals here.
 */

use crate::client::core::strip_host;
use crate::context::AppContext;
use crate::model::Task;
use crate::storage::LocalStorage;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum Action {
    Create(Task),
    Update(Task),
    Delete(Task),
    Move(Task, String),
}

impl Action {
    /// The task this action acts on, if any.
    pub fn task(&self) -> Option<&Task> {
        match self {
            Action::Create(t) | Action::Update(t) | Action::Delete(t) | Action::Move(t, _) => {
                Some(t)
            }
        }
    }

    /// Mutable access to the task, for policy application before persisting.
    pub fn task_mut(&mut self) -> Option<&mut Task> {
        match self {
            Action::Create(t) | Action::Update(t) | Action::Delete(t) | Action::Move(t, _) => {
                Some(t)
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct UndoRecord {
    pub description: String,
    pub primary_uid: Option<String>,
    pub forward: Vec<Action>,
    pub reverse: Vec<Action>,
}

/// Bounded undo/redo history with a shared cap. The bookkeeping (push, pop,
/// clear-redo-on-new-action, cap at `MAX_HISTORY`) is identical across all
/// frontends; only the *application* of actions differs, so callers handle
/// that themselves and use this struct purely for stack management.
#[derive(Clone, Debug, Default)]
pub struct UndoHistory {
    pub undo_stack: Vec<UndoRecord>,
    pub redo_stack: Vec<UndoRecord>,
}

const MAX_HISTORY: usize = 50;

impl UndoHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Push a new record onto the undo stack, clear redo, and enforce the cap.
    pub fn push(&mut self, record: UndoRecord) {
        self.undo_stack.push(record);
        self.redo_stack.clear();
        if self.undo_stack.len() > MAX_HISTORY {
            self.undo_stack.remove(0);
        }
    }

    /// Pop a record from the undo stack for replay in reverse.
    /// The caller is responsible for applying `record.reverse` and then
    /// calling `push_redo(record)`.
    pub fn pop_undo(&mut self) -> Option<UndoRecord> {
        self.undo_stack.pop()
    }

    /// Pop a record from the redo stack for replay in forward.
    pub fn pop_redo(&mut self) -> Option<UndoRecord> {
        self.redo_stack.pop()
    }

    /// Push a record back onto the redo stack after an undo, enforcing the cap.
    pub fn push_redo(&mut self, record: UndoRecord) {
        self.redo_stack.push(record);
        if self.redo_stack.len() > MAX_HISTORY {
            self.redo_stack.remove(0);
        }
    }

    /// Push a record back onto the undo stack after a redo.
    pub fn push_undo(&mut self, record: UndoRecord) {
        self.undo_stack.push(record);
        if self.undo_stack.len() > MAX_HISTORY {
            self.undo_stack.remove(0);
        }
    }

    pub fn is_undo_empty(&self) -> bool {
        self.undo_stack.is_empty()
    }

    pub fn is_redo_empty(&self) -> bool {
        self.redo_stack.is_empty()
    }
}

/// Why the front of the queue failed to sync, persisted alongside the queue
/// so users and UIs can see the reason something is not syncing instead of
/// only that it is queued. Purely informational: nothing is ever discarded
/// or rescued based on `attempts`.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct JournalError {
    pub uid: String,
    pub summary: String,
    pub message: String,
    pub attempts: u32,
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct Journal {
    pub queue: Vec<Action>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<JournalError>,
    /// Last server-agreed state per task uid, recorded when an action for
    /// that uid is successfully pushed (insertion-ordered, bounded).
    ///
    /// This is the exact parent a queued edit forked from whenever the
    /// editing process knew the pushed etag, which the queued action
    /// carries. The per-calendar cache holds the same kind of state for
    /// fetched tasks, but sibling frontends and in-flight fetches can leave
    /// it older or newer than an edit's true parent; the recorded base is
    /// consulted first (etag-matched) by the 412 conflict resolution.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bases: Vec<(String, Task)>,
}

/// Bounded recent-history window: only pushes from the last few hundred
/// distinct tasks can matter to a 412 race, and journal.json is rewritten
/// on every persist, so the map must not grow without limit.
const MAX_BASES: usize = 256;

impl Journal {
    /// Return the on-disk journal path for the given context, if available.
    pub fn get_path(ctx: &dyn AppContext) -> Option<PathBuf> {
        ctx.get_journal_path()
    }

    /// Internal helper: load journal structure from a path without acquiring locks.
    fn load_internal(path: &Path) -> Self {
        if path.exists()
            && let Ok(content) = fs::read_to_string(path)
            && let Ok(journal) = serde_json::from_str(&content)
        {
            return journal;
        }
        Self::default()
    }

    /// Load the journal from disk using the provided context.
    pub fn load(ctx: &dyn AppContext) -> Self {
        if let Some(path) = Self::get_path(ctx) {
            if !path.exists() {
                return Self::default();
            }
            return LocalStorage::with_lock(&path, || Ok(Self::load_internal(&path)))
                .unwrap_or_default();
        }
        Self::default()
    }

    /// Modify the journal by applying a closure to it, persisting changes.
    ///
    /// Invariant: an empty queue cannot be failing, so `last_error` is cleared
    /// once no actions remain. This also drops stale errors after a manual
    /// journal edit or an undo that removes the failing action.
    pub fn modify<F>(ctx: &dyn AppContext, f: F) -> Result<()>
    where
        F: FnOnce(&mut Self),
    {
        if let Some(path) = Self::get_path(ctx) {
            LocalStorage::with_lock(&path, || {
                let mut journal = Self::load_internal(&path);
                f(&mut journal);
                if journal.queue.is_empty() {
                    journal.last_error = None;
                }
                let json = serde_json::to_string(&journal)?;
                LocalStorage::atomic_write(&path, json)?;
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Record why the front of the queue failed to sync. Consecutive failures
    /// of the same action increment `attempts`; a failure of a different
    /// action resets it.
    pub fn record_error(
        ctx: &dyn AppContext,
        uid: &str,
        summary: &str,
        message: &str,
    ) -> Result<()> {
        if let Some(path) = Self::get_path(ctx) {
            LocalStorage::with_lock(&path, || {
                let mut journal = Self::load_internal(&path);
                let attempts = match &journal.last_error {
                    Some(e) if e.uid == uid => e.attempts.saturating_add(1),
                    _ => 1,
                };
                journal.last_error = Some(JournalError {
                    uid: uid.to_string(),
                    summary: summary.to_string(),
                    message: message.to_string(),
                    attempts,
                });
                let json = serde_json::to_string(&journal)?;
                LocalStorage::atomic_write(&path, json)?;
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Push a new action into the journal.
    pub fn push(ctx: &dyn AppContext, action: Action) -> Result<()> {
        Self::modify(ctx, |journal| journal.queue.push(action))
    }

    /// Return the front of the journal queue without touching the file.
    ///
    /// Unlike [`Self::modify`], this performs no serialization or write, so it
    /// is cheap enough to call on every iteration of a processing loop. A
    /// `modify`-based peek would re-serialize and fsync the whole queue even
    /// though nothing changed, turning a large offline batch into O(n) full
    /// disk flushes.
    pub fn peek(ctx: &dyn AppContext) -> Option<Action> {
        if let Some(path) = Self::get_path(ctx) {
            LocalStorage::with_lock(&path, || {
                let journal = Self::load_internal(&path);
                Ok(journal.queue.first().cloned())
            })
            .ok()
            .flatten()
        } else {
            None
        }
    }

    /// Is the in-memory journal empty?
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// The last server-agreed state recorded for `uid`, if any.
    pub fn base_for(&self, uid: &str) -> Option<&Task> {
        self.bases.iter().find(|(u, _)| u == uid).map(|(_, t)| t)
    }

    /// Record the last server-agreed state for `uid`. Re-recording moves the
    /// entry to the back of the eviction order; the oldest entries are
    /// dropped past [`MAX_BASES`].
    pub fn set_base(&mut self, uid: &str, task: Task) {
        self.bases.retain(|(u, _)| u != uid);
        self.bases.push((uid.to_string(), task));
        while self.bases.len() > MAX_BASES {
            self.bases.remove(0);
        }
    }

    /// Forget the recorded state for `uid` (e.g. its Delete was pushed).
    pub fn remove_base(&mut self, uid: &str) {
        self.bases.retain(|(u, _)| u != uid);
    }

    /// Compact the journal by merging redundant operations for the same UID.
    pub fn compact(&mut self) {
        let mut uid_map: HashMap<String, usize> = HashMap::new();
        let mut compacted: Vec<Option<Action>> = Vec::new();

        for action in self.queue.drain(..) {
            let uid = match &action {
                Action::Create(t) => t.uid.clone(),
                Action::Update(t) => t.uid.clone(),
                Action::Delete(t) => t.uid.clone(),
                Action::Move(t, _) => t.uid.clone(),
            };

            let mut merged = false;
            if let Some(&idx) = uid_map.get(&uid)
                && let Some(prev) = &compacted[idx]
            {
                let same_calendar = match (prev, &action) {
                    (Action::Create(t1), Action::Update(t2)) => {
                        t1.calendar_href == t2.calendar_href
                    }
                    (Action::Update(t1), Action::Update(t2)) => {
                        t1.calendar_href == t2.calendar_href
                    }
                    (Action::Create(t1), Action::Delete(t2)) => {
                        t1.calendar_href == t2.calendar_href
                    }
                    (Action::Update(t1), Action::Delete(t2)) => {
                        t1.calendar_href == t2.calendar_href
                    }
                    (Action::Create(t1), Action::Create(t2)) => {
                        t1.calendar_href == t2.calendar_href
                    }
                    (Action::Delete(t1), Action::Delete(t2)) => {
                        t1.calendar_href == t2.calendar_href
                    }
                    _ => false,
                };

                if same_calendar {
                    match (prev, &action) {
                        (Action::Create(prev_t), Action::Update(t)) => {
                            let mut merged_t = t.clone();
                            merged_t.inherit_metadata_if_pending(prev_t);
                            compacted[idx] = Some(Action::Create(merged_t));
                            merged = true;
                        }
                        (Action::Update(prev_t), Action::Update(t)) => {
                            let mut merged_t = t.clone();
                            merged_t.inherit_metadata_if_pending(prev_t);
                            compacted[idx] = Some(Action::Update(merged_t));
                            merged = true;
                        }
                        (Action::Create(_), Action::Delete(_)) => {
                            compacted[idx] = None;
                            uid_map.remove(&uid);
                            merged = true;
                        }
                        (Action::Update(prev_t), Action::Delete(t)) => {
                            let mut merged_t = t.clone();
                            merged_t.inherit_metadata_if_pending(prev_t);
                            compacted[idx] = Some(Action::Delete(merged_t));
                            merged = true;
                        }
                        (Action::Create(prev_t), Action::Create(t)) => {
                            // Merge duplicates: keep the newer version (last wins)
                            let mut merged_t = t.clone();
                            merged_t.inherit_metadata_if_pending(prev_t);
                            compacted[idx] = Some(Action::Create(merged_t));
                            merged = true;
                        }
                        (Action::Delete(_), Action::Delete(t)) => {
                            // Identical deletes would pile up unbounded when a
                            // producer re-queues the same deletion every sync
                            // cycle (e.g. the settings carrier while the queue
                            // head is stuck waiting for connectivity).
                            compacted[idx] = Some(Action::Delete(t.clone()));
                            merged = true;
                        }
                        _ => {}
                    }
                }
            }

            if !merged {
                compacted.push(Some(action));
                uid_map.insert(uid, compacted.len() - 1);
            }
        }

        self.queue = compacted.into_iter().flatten().collect();
    }

    /// Apply journaled actions to an existing task list for a given calendar.
    ///
    /// This merges creates/updates/deletes/moves into `tasks` in-memory so the
    /// caller can present or operate on the final state prior to syncing.
    pub fn apply_to_tasks(ctx: &dyn AppContext, tasks: &mut Vec<Task>, calendar_href: &str) {
        let journal = Self::load(ctx);

        // Helper for robust matching of URLs and paths (ignoring trailing slashes and host differences)
        let urls_match = |a: &str, b: &str| -> bool {
            strip_host(a).trim_end_matches('/') == strip_host(b).trim_end_matches('/')
        };

        let mut pending_uids = HashSet::new();
        for action in &journal.queue {
            match action {
                Action::Create(t) | Action::Update(t)
                    if urls_match(&t.calendar_href, calendar_href) =>
                {
                    pending_uids.insert(t.uid.clone());
                }
                Action::Move(t, target) if urls_match(target, calendar_href) => {
                    pending_uids.insert(t.uid.clone());
                }
                _ => {}
            }
        }

        // For remote calendars, drop entries without an etag unless they are pending in the journal.
        if !calendar_href.starts_with("local://") {
            tasks.retain(|t| !t.etag.is_empty() || pending_uids.contains(&t.uid));
        }

        if journal.is_empty() {
            return;
        }

        let mut task_map: HashMap<String, Task> =
            tasks.drain(..).map(|t| (t.uid.clone(), t)).collect();

        // Lazy per-call index of the on-disk calendar cache, used as a merge
        // base fallback by overlay_update (loaded at most once per call).
        let mut cache_base: Option<HashMap<String, Task>> = None;
        let is_remote = !calendar_href.starts_with("local://");

        for action in &journal.queue {
            match action {
                Action::Create(t) | Action::Update(t) => {
                    if urls_match(&t.calendar_href, calendar_href) {
                        let merged = match task_map.get(&t.uid) {
                            Some(existing) if is_remote => overlay_update(
                                ctx,
                                &journal,
                                existing,
                                t,
                                &mut cache_base,
                                calendar_href,
                            ),
                            _ => t.clone(),
                        };
                        task_map.insert(t.uid.clone(), merged);
                    }
                }
                Action::Delete(t) => {
                    if urls_match(&t.calendar_href, calendar_href) {
                        task_map.remove(&t.uid);
                    }
                }
                Action::Move(t, new_href) => {
                    if urls_match(&t.calendar_href, new_href) {
                        // Same-calendar move is a no-op; leave the task in place.
                    } else if urls_match(&t.calendar_href, calendar_href) {
                        task_map.remove(&t.uid);
                    } else if urls_match(new_href, calendar_href) {
                        let mut moved_task = t.clone();
                        moved_task.calendar_href = new_href.clone();
                        task_map.insert(moved_task.uid.clone(), moved_task);
                    }
                }
            }
        }

        *tasks = task_map.into_values().collect();
    }
}

/// Acknowledgments are monotone: once an alarm is acknowledged (dismissed or
/// snoozed) nothing ever un-acknowledges it — a snooze records a new alarm
/// and leaves the old one acknowledged. Copy every acknowledgment the fresher
/// state has into the queued snapshot: match by alarm uid, keep the earlier
/// timestamp, and adopt acknowledged alarms that only exist on the fresher
/// side (e.g. the record a remote dismissal of an implicit alarm writes).
fn preserve_acknowledgments(queued: &Task, fresher: &Task) -> Task {
    let mut merged = queued.clone();
    for a_f in &fresher.alarms {
        if a_f.acknowledged.is_none() {
            continue;
        }
        match merged.alarms.iter_mut().find(|a| a.uid == a_f.uid) {
            Some(a_q) => {
                a_q.acknowledged = match (a_q.acknowledged, a_f.acknowledged) {
                    (Some(q), Some(f)) => Some(q.min(f)),
                    (None, f) => f,
                    (q, None) => q,
                };
            }
            None => merged.alarms.push(a_f.clone()),
        }
    }
    merged
}

/// Merge a queued create/update snapshot over the fresher state of the same
/// task instead of replacing it wholesale.
///
/// A queued snapshot can predate a change synced from another device — most
/// importantly an alarm dismissal. Replacing the fresher task with it would
/// resurrect the alarm in the store, the alarm index and the on-disk cache,
/// making the notification re-fire on every sync until the queue drains (the
/// cross-device notification ping-pong). Acknowledgments are monotone, so
/// they are always preserved; when the snapshot's fork point can be
/// identified (etag-matched journal base or on-disk cache entry), a full
/// three-way merge keeps both sides' changes. The result is idempotent, so
/// callers that apply the journal twice over the same fetch are safe.
fn overlay_update(
    ctx: &dyn AppContext,
    journal: &Journal,
    existing: &Task,
    queued: &Task,
    cache_base: &mut Option<HashMap<String, Task>>,
    calendar_href: &str,
) -> Task {
    let preserved = preserve_acknowledgments(queued, existing);

    fn clean(e: &str) -> &str {
        e.trim_start_matches("W/").trim_matches('"')
    }
    if queued.etag.is_empty() || clean(&queued.etag) == clean(&existing.etag) {
        // The fresher state is exactly what the snapshot forked from (or
        // there is no etag to match against): the plain overlay with
        // preserved acknowledgments is exact.
        return preserved;
    }

    let base = journal
        .base_for(&queued.uid)
        .filter(|b| clean(&b.etag) == clean(&queued.etag))
        .cloned()
        .or_else(|| {
            if cache_base.is_none() {
                *cache_base = crate::cache::Cache::load(ctx, calendar_href)
                    .ok()
                    .map(|(tasks, _)| tasks.into_iter().map(|t| (t.uid.clone(), t)).collect());
            }
            cache_base
                .as_ref()
                .and_then(|m| m.get(&queued.uid))
                .filter(|b| clean(&b.etag) == clean(&queued.etag))
                .cloned()
        });

    match base {
        Some(b) => crate::model::merge::three_way_merge(&b, queued, existing).unwrap_or(preserved),
        None => preserved,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::TestContext;
    use crate::model::Alarm;

    fn task_in(calendar_href: &str) -> Task {
        let mut task = Task::new("water the ferns", &HashMap::new(), None);
        task.uid = "uid-ferns".to_string();
        task.calendar_href = calendar_href.to_string();
        task.etag = "etag-1".to_string();
        task
    }

    #[test]
    fn last_error_survives_compaction_and_clears_when_queue_empties() {
        let ctx = TestContext::new();
        Journal::push(&ctx, Action::Create(task_in("cal://user/1/main/"))).unwrap();
        Journal::record_error(&ctx, "uid-ferns", "water the ferns", "connection refused").unwrap();

        // Compaction through modify keeps the recorded reason while the
        // failing action is still queued.
        Journal::modify(&ctx, |journal| {
            let mut tmp_j = Journal {
                queue: std::mem::take(&mut journal.queue),
                ..Default::default()
            };
            tmp_j.compact();
            journal.queue = tmp_j.queue;
        })
        .unwrap();
        let err = Journal::load(&ctx).last_error.expect("reason kept");
        assert_eq!(err.message, "connection refused");
        assert_eq!(err.attempts, 1);

        // A second failure of the same action increments the counter.
        Journal::record_error(&ctx, "uid-ferns", "water the ferns", "connection refused").unwrap();
        assert_eq!(Journal::load(&ctx).last_error.unwrap().attempts, 2);

        // A failure of a different action resets it.
        Journal::record_error(&ctx, "uid-other", "repot the ferns", "reset").unwrap();
        assert_eq!(Journal::load(&ctx).last_error.unwrap().attempts, 1);

        // Draining the queue clears the reason.
        Journal::modify(&ctx, |journal| journal.queue.clear()).unwrap();
        assert!(Journal::load(&ctx).last_error.is_none());
    }

    #[test]
    fn duplicate_deletes_of_the_same_calendar_are_merged() {
        let ctx = TestContext::new();
        let cal = "cal://user/1/main/";
        for _ in 0..3 {
            Journal::push(&ctx, Action::Delete(task_in(cal))).unwrap();
        }

        Journal::modify(&ctx, |journal| {
            let mut tmp_j = Journal {
                queue: std::mem::take(&mut journal.queue),
                ..Default::default()
            };
            tmp_j.compact();
            journal.queue = tmp_j.queue;
        })
        .unwrap();

        // Identical deletes pile up when a producer re-queues the same
        // deletion every sync cycle (e.g. the settings carrier while the
        // queue head is stuck); compaction must keep only one.
        let j = Journal::load(&ctx);
        assert_eq!(j.queue.len(), 1, "identical deletes must be merged");
        assert!(matches!(j.queue[0], Action::Delete(_)));

        // A delete of the same uid from a different calendar is a distinct
        // action and must be kept.
        Journal::push(&ctx, Action::Delete(task_in("cal://user/1/other/"))).unwrap();
        Journal::modify(&ctx, |journal| {
            let mut tmp_j = Journal {
                queue: std::mem::take(&mut journal.queue),
                ..Default::default()
            };
            tmp_j.compact();
            journal.queue = tmp_j.queue;
        })
        .unwrap();
        assert_eq!(Journal::load(&ctx).queue.len(), 2);
    }

    #[test]
    fn same_calendar_move_is_a_noop() {
        let ctx = TestContext::new();
        let task = task_in("cal://user/1/main/");
        Journal::push(
            &ctx,
            Action::Move(task.clone(), "cal://user/1/main/".to_string()),
        )
        .unwrap();

        let mut tasks = vec![task];
        Journal::apply_to_tasks(&ctx, &mut tasks, "cal://user/1/main/");

        assert_eq!(
            tasks.len(),
            1,
            "a same-calendar move must not make the task vanish"
        );
        assert_eq!(tasks[0].uid, "uid-ferns");
    }

    #[test]
    fn cross_calendar_move_leaves_source_and_arrives_at_target() {
        let ctx = TestContext::new();
        let task = task_in("cal://user/1/main/");
        Journal::push(
            &ctx,
            Action::Move(task.clone(), "cal://user/1/other/".to_string()),
        )
        .unwrap();

        // From the source calendar's view the task is gone.
        let mut from_source = vec![task.clone()];
        Journal::apply_to_tasks(&ctx, &mut from_source, "cal://user/1/main/");
        assert!(
            from_source.is_empty(),
            "task should leave the source calendar"
        );

        // From the target calendar's view the task arrives.
        let mut into_target: Vec<Task> = Vec::new();
        Journal::apply_to_tasks(&ctx, &mut into_target, "cal://user/1/other/");
        assert_eq!(
            into_target.len(),
            1,
            "task should arrive at the target calendar"
        );
        assert_eq!(into_target[0].calendar_href, "cal://user/1/other/");
    }

    /// A task as the server holds it after another device dismissed its alarm:
    /// newer etag, alarm acknowledged.
    fn fetched_dismissed(calendar_href: &str, uid: &str) -> Task {
        let mut task = task_in(calendar_href);
        task.uid = uid.to_string();
        task.etag = "etag-2".to_string();
        let mut alarm = Alarm::new_absolute(chrono::Utc::now());
        alarm.uid = "alarm-1".to_string();
        alarm.acknowledged = Some(chrono::Utc::now());
        task.alarms = vec![alarm];
        task
    }

    /// The same task as a stale queued snapshot: older etag, alarm still
    /// active, plus a local pending edit (summary).
    fn queued_stale(calendar_href: &str, uid: &str) -> Task {
        let mut task = task_in(calendar_href);
        task.uid = uid.to_string();
        task.etag = "etag-1".to_string();
        task.summary = "water the ferns (edited offline)".to_string();
        let mut alarm = Alarm::new_absolute(chrono::Utc::now());
        alarm.uid = "alarm-1".to_string();
        task.alarms = vec![alarm];
        task
    }

    #[test]
    fn overlay_preserves_remote_acknowledgment_and_local_edits() {
        let ctx = TestContext::new();
        let cal = "cal://user/1/main/";
        let queued = queued_stale(cal, "uid-ferns");
        Journal::push(&ctx, Action::Update(queued)).unwrap();

        let mut tasks = vec![fetched_dismissed(cal, "uid-ferns")];
        Journal::apply_to_tasks(&ctx, &mut tasks, cal);

        assert_eq!(tasks.len(), 1);
        let merged = &tasks[0];
        assert!(
            merged.alarms[0].acknowledged.is_some(),
            "a queued snapshot predating a remote dismissal must not resurrect the alarm"
        );
        assert_eq!(
            merged.summary, "water the ferns (edited offline)",
            "the pending local edit must survive the overlay"
        );
    }

    #[test]
    fn overlay_adopts_remote_only_acknowledged_alarms() {
        let ctx = TestContext::new();
        let cal = "cal://user/1/main/";
        // Remote dismissal of an implicit alarm writes a NEW acknowledged
        // alarm record the queued snapshot cannot know about.
        let mut fetched = fetched_dismissed(cal, "uid-ferns");
        let mut record = Alarm::new_absolute(chrono::Utc::now());
        record.uid = "implicit-dismiss-record".to_string();
        record.acknowledged = Some(chrono::Utc::now());
        fetched.alarms.push(record);

        Journal::push(&ctx, Action::Update(queued_stale(cal, "uid-ferns"))).unwrap();

        let mut tasks = vec![fetched];
        Journal::apply_to_tasks(&ctx, &mut tasks, cal);

        assert!(
            tasks[0]
                .alarms
                .iter()
                .any(|a| a.uid == "implicit-dismiss-record" && a.acknowledged.is_some()),
            "the remote implicit-dismissal record must survive the overlay"
        );
    }

    #[test]
    fn overlay_is_idempotent() {
        let ctx = TestContext::new();
        let cal = "cal://user/1/main/";
        Journal::push(&ctx, Action::Update(queued_stale(cal, "uid-ferns"))).unwrap();

        let mut tasks = vec![fetched_dismissed(cal, "uid-ferns")];
        Journal::apply_to_tasks(&ctx, &mut tasks, cal);
        let once = tasks.clone();
        // Callers such as the GUI apply the journal again over fetch results
        // that already had it applied inside the client.
        Journal::apply_to_tasks(&ctx, &mut tasks, cal);
        assert_eq!(once, tasks, "applying the journal twice must be stable");
    }

    #[test]
    fn overlay_three_way_merges_when_fork_point_is_known() {
        let ctx = TestContext::new();
        let cal = "cal://user/1/main/";
        let queued = queued_stale(cal, "uid-ferns");

        // Record the fork point: the state the queued edit was made against.
        let mut base = task_in(cal);
        base.uid = "uid-ferns".to_string();
        base.etag = "etag-1".to_string();
        let mut base_alarm = Alarm::new_absolute(chrono::Utc::now());
        base_alarm.uid = "alarm-1".to_string();
        base.alarms = vec![base_alarm];
        Journal::modify(&ctx, |j| j.set_base("uid-ferns", base)).unwrap();

        Journal::push(&ctx, Action::Update(queued)).unwrap();

        let mut tasks = vec![fetched_dismissed(cal, "uid-ferns")];
        Journal::apply_to_tasks(&ctx, &mut tasks, cal);

        let merged = &tasks[0];
        assert!(
            merged.alarms[0].acknowledged.is_some(),
            "three-way merge must keep the remote acknowledgment"
        );
        assert_eq!(
            merged.summary, "water the ferns (edited offline)",
            "three-way merge must keep the local edit"
        );
    }

    #[test]
    fn overlay_leaves_local_calendars_untouched() {
        let ctx = TestContext::new();
        let cal = "local://local";
        let mut queued = queued_stale(cal, "uid-ferns");
        queued.etag = String::new();
        Journal::push(&ctx, Action::Update(queued.clone())).unwrap();

        let mut tasks = vec![fetched_dismissed(cal, "uid-ferns")];
        Journal::apply_to_tasks(&ctx, &mut tasks, cal);

        assert_eq!(
            tasks[0], queued,
            "local calendars keep the plain overlay (no server state to merge)"
        );
    }
}
