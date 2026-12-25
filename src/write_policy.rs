// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./src/write_policy.rs
//! Write policy: the single guard every server or local write must pass.
//!
//! Two inputs feed the same check, so future read-only collections reuse the
//! quarantine mechanism instead of growing new code paths:
//!
//! - item level: [`Task::media_quarantined`] - an attachment beyond the
//!   configured ceiling was dropped at ingest, so writing this item would
//!   overwrite the server copy with a stripped description (data loss);
//! - collection level: [`WritePolicy::read_only_collections`] - hrefs of
//!   collections that must never be written (external read-only collections,
//!   today empty).
//!
//! The guard belongs at the lowest common layer (the CalDAV client's
//! put/delete and `TaskController::persist_changes`) so no write path -
//! user edit, automatic rank update, trash move - can bypass it. Reads are
//! never affected.

use std::collections::HashSet;
use std::fmt;

use crate::model::item::Task;

/// Why a write was refused. The message is shown to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadOnlyReason {
    /// An attachment exceeded `max_attachment_bytes` and was not retained.
    MediaOverLimit,
    /// The item's collection is read-only.
    CollectionReadOnly,
}

impl fmt::Display for ReadOnlyReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadOnlyReason::MediaOverLimit => write!(
                f,
                "attachment exceeds max_attachment_bytes; raise the limit or edit this item in another client"
            ),
            ReadOnlyReason::CollectionReadOnly => {
                write!(f, "this collection is read-only")
            }
        }
    }
}

/// Inputs to the write guard. `read_only_collections` is empty today and
/// fills in when external read-only collections land.
#[derive(Debug, Default)]
pub struct WritePolicy {
    pub read_only_collections: HashSet<String>,
}

/// Check whether `task` may be written, given the policy.
pub fn check_write(task: &Task, policy: &WritePolicy) -> Result<(), ReadOnlyReason> {
    if task.media_quarantined {
        return Err(ReadOnlyReason::MediaOverLimit);
    }
    if policy
        .read_only_collections
        .iter()
        .any(|href| task.calendar_href.starts_with(href.as_str()))
    {
        return Err(ReadOnlyReason::CollectionReadOnly);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(href: &str, quarantined: bool) -> Task {
        let mut task = Task::new("Water the ferns", &Default::default(), None);
        task.calendar_href = href.to_string();
        task.media_quarantined = quarantined;
        task
    }

    #[test]
    fn quarantined_items_are_refused() {
        let policy = WritePolicy::default();
        assert_eq!(
            check_write(&task("cal", true), &policy),
            Err(ReadOnlyReason::MediaOverLimit)
        );
        assert!(check_write(&task("cal", false), &policy).is_ok());
    }

    #[test]
    fn read_only_collections_are_refused_by_href_prefix() {
        let policy = WritePolicy {
            read_only_collections: HashSet::from(["https://cal/shared/".to_string()]),
        };
        assert_eq!(
            check_write(&task("https://cal/shared/x.ics", false), &policy),
            Err(ReadOnlyReason::CollectionReadOnly)
        );
        assert!(check_write(&task("https://cal/mine/x.ics", false), &policy).is_ok());
    }
}
