// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./src/model/merge.rs
use crate::model::Task;
use std::collections::HashSet;

/// A generic set-based 3-way merge for lists.
/// Formula: (Local U Server) \ (Deleted by Local) \ (Deleted by Server)
/// We use `PartialEq` and `Vec::contains` because N is very small (tags, deps) and some types lack `Hash`.
fn merge_lists<T: Clone + PartialEq>(base: &[T], local: &[T], server: &[T]) -> Vec<T> {
    let mut result = Vec::new();
    let mut union = Vec::new();

    for item in local.iter().chain(server.iter()) {
        if !union.contains(item) {
            union.push(item.clone());
        }
    }

    let deleted_by_local = |item: &T| base.contains(item) && !local.contains(item);
    let deleted_by_server = |item: &T| base.contains(item) && !server.contains(item);

    for item in union {
        if !deleted_by_local(&item) && !deleted_by_server(&item) {
            result.push(item);
        }
    }
    result
}

/// Performs a 3-way merge between a base state, a local modification, and a server state.
/// Returns Some(merged_task) if successful, or None if a hard conflict exists.
pub fn three_way_merge(base: &Task, local: &Task, server: &Task) -> Option<Task> {
    // Exhaustive destructuring to ensure compile-time errors if new fields are added to Task.
    // If you add a new field to Task, you MUST also add it here AND to the merge logic below.
    let Task {
        uid: _,
        summary: _,
        description: _,
        status: _,
        estimated_duration: _,
        estimated_duration_max: _,
        due: _,
        dtstart: _,
        alarms: _,
        exdates: _,
        priority: _,
        percent_complete: _,
        parent_uid: _,
        dependencies: _,
        related_to: _,
        etag: _,
        href: _,
        calendar_href: _,
        categories: _,
        depth: _,
        rrule: _,
        locations: _,
        url: _,
        geo: _,
        collapsed: _,
        pinned: _,
        is_note: _,
        manual_block: _,
        permanent: _,
        is_journal: _,
        flat: _,
        archived: _,
        is_event: _,
        manual_sort: _,
        sort_position: _,
        time_spent_seconds: _,
        last_started_at: _,
        sessions: _,
        unmapped_properties: _,
        sequence: _,
        raw_alarms: _,
        raw_components: _,
        create_event: _,
        goal: _,
        inline_media: _,
        media_quarantined: _,
        is_blocked: _,
        is_implicitly_blocked: _,
        is_implicitly_future: _,
        has_subtasks: _,
        has_visible_subtasks: _,
        sort_rank: _,
        effective_priority: _,
        effective_due: _,
        effective_dtstart: _,
        visible_categories: _,
        visible_locations: _,
        has_blocking_tasks: _,
        has_related_tasks: _,
        is_future_start: _,
        is_overdue: _,
        is_due_today: _,
        tree_location_count: _,
        target_collection: _,
        is_search_context: _,
        transient_is_paused: _,
        transient_recent_ts: _,
        transient_desc_tags: _,
        transient_desc_locs: _,
        cached_has_subtasks: _,
    } = local;

    let mut merged = server.clone();

    macro_rules! merge_field {
        ($field:ident) => {
            if local.$field != base.$field {
                if server.$field == base.$field {
                    merged.$field = local.$field.clone();
                } else if local.$field != server.$field {
                    return None; // Conflict cannot be resolved automatically
                }
            }
        };
    }

    // Standard properties
    merge_field!(summary);
    merge_field!(description);
    merge_field!(inline_media);
    merge_field!(status);
    merge_field!(priority);
    merge_field!(due);
    merge_field!(dtstart);
    merge_field!(estimated_duration);
    merge_field!(estimated_duration_max);
    merge_field!(rrule);
    merge_field!(percent_complete);
    merge_field!(url);
    merge_field!(geo);
    merge_field!(create_event);
    merge_field!(collapsed);
    merge_field!(pinned);
    merge_field!(is_note);
    merge_field!(manual_block);
    merge_field!(permanent);
    merge_field!(is_journal);
    merge_field!(archived);
    merge_field!(is_event);
    merge_field!(manual_sort);
    merge_field!(goal);
    merge_field!(last_started_at);

    // Hierarchy: re-parenting is a discrete "move" of the task. When both
    // sides moved it under different parents, duplicating the whole task
    // (hard conflict) is worse than picking one parent, so the newer edit
    // wins: the side with the higher SEQUENCE made the later edit in the
    // change chain; on a tie the already-committed server state wins.
    // Other single-parent semantics (unchanged local / unchanged server)
    // are covered by the branch below without ever hard-conflicting.
    if local.parent_uid != base.parent_uid
        && local.parent_uid != server.parent_uid
        && (server.parent_uid == base.parent_uid || local.sequence > server.sequence)
    {
        merged.parent_uid = local.parent_uid.clone();
    }

    // Manual sort position: two clients reordering the same sibling is not a
    // data conflict — the newer move wins, and the next tree sync reassigns
    // positions from the markdown order anyway.
    if local.sort_position != base.sort_position
        && local.sort_position != server.sort_position
        && (server.sort_position == base.sort_position || local.sequence > server.sequence)
    {
        merged.sort_position = local.sort_position.clone();
    }

    // List properties (Set-based 3-way merge to handle deletions correctly)
    merged.categories = merge_lists(&base.categories, &local.categories, &server.categories);
    merged.categories.sort();

    merged.locations = merge_lists(&base.locations, &local.locations, &server.locations);
    merged.locations.sort();

    merged.dependencies = merge_lists(
        &base.dependencies,
        &local.dependencies,
        &server.dependencies,
    );
    merged.related_to = merge_lists(&base.related_to, &local.related_to, &server.related_to);
    merged.exdates = merge_lists(&base.exdates, &local.exdates, &server.exdates);

    merged.sessions = merge_lists(&base.sessions, &local.sessions, &server.sessions);
    merged.sessions.sort_by_key(|s| s.start);

    // Smart merge for time tracking (accumulate offline time from both clients)
    if local.time_spent_seconds != base.time_spent_seconds
        || server.time_spent_seconds != base.time_spent_seconds
    {
        let local_diff = local
            .time_spent_seconds
            .saturating_sub(base.time_spent_seconds);
        let server_diff = server
            .time_spent_seconds
            .saturating_sub(base.time_spent_seconds);
        merged.time_spent_seconds = base.time_spent_seconds + local_diff + server_diff;
    }

    // Smart merge for Alarms (UID-based merge to handle `acknowledged` timing discrepancies safely)
    let mut merged_alarms = Vec::new();
    let mut all_alarm_uids = HashSet::new();
    for a in &base.alarms {
        all_alarm_uids.insert(&a.uid);
    }
    for a in &local.alarms {
        all_alarm_uids.insert(&a.uid);
    }
    for a in &server.alarms {
        all_alarm_uids.insert(&a.uid);
    }

    // Two alarms that differ only in `acknowledged` express the same intent:
    // an acknowledged alarm is inert, so a delete-vs-acknowledge disagreement
    // (e.g. one client snoozed an alarm away while another merely dismissed
    // it) is not a conflict.
    let differs_only_in_acknowledged = |a: &crate::model::Alarm, b: &crate::model::Alarm| {
        let mut a = a.clone();
        let mut b = b.clone();
        a.acknowledged = None;
        b.acknowledged = None;
        a == b
    };

    // A server-only snooze whose chain root has a newer active snooze locally
    // was snoozed away on this side; keeping it would resurrect a reminder the
    // user already pushed past, and the alarm would fire twice.
    let superseded_by_local_snooze = |sv: &crate::model::Alarm| {
        sv.is_snooze()
            && sv.related_to_uid.is_some()
            && local.alarms.iter().any(|a| {
                a.is_snooze() && a.acknowledged.is_none() && a.related_to_uid == sv.related_to_uid
            })
    };

    for uid in all_alarm_uids {
        let b = base.alarms.iter().find(|a| &a.uid == uid);
        let l = local.alarms.iter().find(|a| &a.uid == uid);
        let s = server.alarms.iter().find(|a| &a.uid == uid);

        let resolved = match (l, b, s) {
            (Some(lv), Some(bv), Some(sv)) => {
                if lv == bv {
                    Some(sv.clone())
                } else if sv == bv {
                    Some(lv.clone())
                } else if lv == sv {
                    Some(sv.clone())
                } else {
                    // Both modified.
                    let mut merged_alarm = sv.clone();
                    // Safely merge `acknowledged` by taking the earliest timestamp
                    if lv.acknowledged != bv.acknowledged && sv.acknowledged != bv.acknowledged {
                        merged_alarm.acknowledged = match (lv.acknowledged, sv.acknowledged) {
                            (Some(lt), Some(st)) => Some(lt.min(st)),
                            (Some(lt), None) => Some(lt),
                            (None, Some(st)) => Some(st),
                            (None, None) => None,
                        };
                    } else if lv.acknowledged != bv.acknowledged {
                        merged_alarm.acknowledged = lv.acknowledged;
                    }

                    // Check if any other core fields differ
                    if differs_only_in_acknowledged(lv, sv) {
                        Some(merged_alarm)
                    } else {
                        return None; // Hard conflict on trigger/description/etc.
                    }
                }
            }
            (Some(lv), None, None) => Some(lv.clone()),
            (None, None, Some(sv)) => {
                if superseded_by_local_snooze(sv) {
                    None
                } else {
                    Some(sv.clone())
                }
            }
            (None, Some(_), None) => None, // Deleted on both
            (None, Some(bv), Some(sv)) => {
                if sv == bv || differs_only_in_acknowledged(sv, bv) {
                    None
                } else {
                    return None; /* Deleted locally, modified server */
                }
            }
            (Some(lv), Some(bv), None) => {
                if lv == bv || differs_only_in_acknowledged(lv, bv) {
                    None
                } else {
                    return None; /* Modified locally, deleted server */
                }
            }
            (Some(lv), None, Some(sv)) => {
                // Highly unlikely: same UID generated concurrently. Try to merge safely.
                if lv == sv {
                    Some(sv.clone())
                } else {
                    let mut merged_alarm = sv.clone();
                    merged_alarm.acknowledged = match (lv.acknowledged, sv.acknowledged) {
                        (Some(lt), Some(st)) => Some(lt.min(st)),
                        (Some(lt), None) => Some(lt),
                        (None, Some(st)) => Some(st),
                        (None, None) => None,
                    };
                    let mut test_lv = lv.clone();
                    let mut test_sv = sv.clone();
                    test_lv.acknowledged = None;
                    test_sv.acknowledged = None;
                    if test_lv != test_sv {
                        return None;
                    }
                    Some(merged_alarm)
                }
            }
            _ => None,
        };

        if let Some(a) = resolved {
            merged_alarms.push(a);
        }
    }
    // The UID set iterates non-deterministically; sort so the merge output
    // (and the ICS it serializes to) is reproducible for a given input triple.
    merged_alarms.sort_by(|a, b| a.uid.cmp(&b.uid));
    merged.alarms = merged_alarms;

    // Unmapped properties
    if local.unmapped_properties != base.unmapped_properties {
        let mut merged_props = Vec::new();
        let mut all_keys = HashSet::new();
        for p in &local.unmapped_properties {
            all_keys.insert(&p.key);
        }
        for p in &base.unmapped_properties {
            all_keys.insert(&p.key);
        }
        for p in &server.unmapped_properties {
            all_keys.insert(&p.key);
        }

        for key in all_keys {
            let l = local.unmapped_properties.iter().find(|p| &p.key == key);
            let b = base.unmapped_properties.iter().find(|p| &p.key == key);
            let s = server.unmapped_properties.iter().find(|p| &p.key == key);

            let chosen = match (l, b, s) {
                (Some(l_val), Some(b_val), Some(s_val)) => {
                    if l_val != b_val {
                        if s_val == b_val {
                            Some(l_val)
                        } else if l_val != s_val {
                            return None; // Conflict cannot be resolved automatically
                        } else {
                            Some(l_val)
                        }
                    } else {
                        Some(s_val)
                    }
                }
                (Some(l_val), Some(b_val), None) => {
                    if l_val == b_val {
                        None // Server deleted it, local left it unchanged
                    } else {
                        return None; /* Modified locally, deleted on server */
                    }
                }
                (Some(l_val), None, Some(_)) => Some(l_val),
                (Some(l_val), None, None) => Some(l_val),
                (None, Some(b_val), Some(s_val)) => {
                    if s_val == b_val {
                        None // Local deleted it, server left it unchanged
                    } else {
                        return None; /* Deleted locally, modified on server */
                    }
                }
                (None, Some(_), None) => None,
                (None, None, Some(s_val)) => Some(s_val),
                (None, None, None) => None,
            };

            if let Some(prop) = chosen {
                merged_props.push((*prop).clone());
            }
        }
        merged_props.sort_unstable_by(|a, b| a.key.cmp(&b.key).then(a.value.cmp(&b.value)));
        merged.unmapped_properties = merged_props;
    }

    Some(merged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RawProperty;
    use std::collections::HashMap;

    fn prop(key: &str, value: &str) -> RawProperty {
        RawProperty {
            key: key.to_string(),
            value: value.to_string(),
            params: vec![],
        }
    }

    #[test]
    fn test_three_way_merge_preserves_new_fields() {
        let mut base = Task::new("Base Task", &HashMap::new(), None);
        base.locations.push("Old Loc".to_string());
        base.url = None;

        // Local client changed Location
        let mut local = base.clone();
        local.locations = vec!["New Loc".to_string()];

        // Server client changed Summary
        let mut server = base.clone();
        server.summary = "Server Title Change".to_string();

        let merged = three_way_merge(&base, &local, &server).expect("Should merge successfully");

        assert_eq!(
            merged.summary, "Server Title Change",
            "Failed to keep server's summary change"
        );
        assert_eq!(
            merged.locations,
            vec!["New Loc".to_string()],
            "Failed to keep local's location change"
        );
    }

    #[test]
    fn test_three_way_merge_server_deletion_of_unmapped_property_not_resurrected() {
        let mut base = Task::new("Base Task", &HashMap::new(), None);
        base.unmapped_properties = vec![prop("X-OLD", "stale")];

        // Local adds a new property, server deletes the old one
        let mut local = base.clone();
        local.unmapped_properties = vec![prop("X-OLD", "stale"), prop("X-NEW", "fresh")];
        let mut server = base.clone();
        server.unmapped_properties = vec![];

        let merged = three_way_merge(&base, &local, &server).expect("Should merge successfully");
        assert_eq!(
            merged.unmapped_properties,
            vec![prop("X-NEW", "fresh")],
            "Server's deletion of an unchanged property must not be resurrected"
        );
    }

    #[test]
    fn test_three_way_merge_local_deletion_of_unmapped_property_not_resurrected() {
        let mut base = Task::new("Base Task", &HashMap::new(), None);
        base.unmapped_properties = vec![prop("X-OLD", "stale")];

        // Local deletes the old property, server adds a new one
        let mut local = base.clone();
        local.unmapped_properties = vec![];
        let mut server = base.clone();
        server.unmapped_properties = vec![prop("X-OLD", "stale"), prop("X-NEW", "fresh")];

        let merged = three_way_merge(&base, &local, &server).expect("Should merge successfully");
        assert_eq!(
            merged.unmapped_properties,
            vec![prop("X-NEW", "fresh")],
            "Local's deletion of an unchanged property must not be resurrected"
        );
    }

    #[test]
    fn test_three_way_merge_modify_delete_unmapped_property_is_hard_conflict() {
        let mut base = Task::new("Base Task", &HashMap::new(), None);
        base.unmapped_properties = vec![prop("X-OLD", "original")];

        // Local modified it, server deleted it
        let mut local = base.clone();
        local.unmapped_properties = vec![prop("X-OLD", "tweaked")];
        let mut server = base.clone();
        server.unmapped_properties = vec![];
        assert!(
            three_way_merge(&base, &local, &server).is_none(),
            "Modify locally + delete on server is a hard conflict"
        );

        // Local deleted it, server modified it
        let mut local2 = base.clone();
        local2.unmapped_properties = vec![];
        let mut server2 = base.clone();
        server2.unmapped_properties = vec![prop("X-OLD", "tweaked")];
        assert!(
            three_way_merge(&base, &local2, &server2).is_none(),
            "Delete locally + modify on server is a hard conflict"
        );
    }

    #[test]
    fn test_reparent_conflict_resolves_to_newest_relationship() {
        let mut base = Task::new("Repot the fern", &HashMap::new(), None);
        base.parent_uid = Some("old-parent".to_string());

        // Local moved the task under the balcony garden project, the server
        // (another device) moved it under the living room one.
        let mut local = base.clone();
        local.parent_uid = Some("balcony-garden".to_string());
        local.sequence += 2;
        let mut server = base.clone();
        server.parent_uid = Some("living-room".to_string());
        server.sequence += 1;

        let merged = three_way_merge(&base, &local, &server)
            .expect("Re-parenting on both sides must merge, not duplicate");
        assert_eq!(
            merged.parent_uid.as_deref(),
            Some("balcony-garden"),
            "The higher-sequence (newer) edit must win the parent"
        );

        // Reverse recency: the server made the later edit in the chain.
        let mut local_stale = base.clone();
        local_stale.parent_uid = Some("balcony-garden".to_string());
        local_stale.sequence += 1;
        let mut server_new = base.clone();
        server_new.parent_uid = Some("living-room".to_string());
        server_new.sequence += 2;

        let merged = three_way_merge(&base, &local_stale, &server_new)
            .expect("Re-parenting on both sides must merge, not duplicate");
        assert_eq!(
            merged.parent_uid.as_deref(),
            Some("living-room"),
            "The server's newer parent must win over the staler local one"
        );
    }

    #[test]
    fn test_reparent_conflict_tie_keeps_server_parent() {
        let mut base = Task::new("Repot the fern", &HashMap::new(), None);
        base.parent_uid = Some("old-parent".to_string());

        let mut local = base.clone();
        local.parent_uid = Some("balcony-garden".to_string());
        local.sequence += 1;
        let mut server = base.clone();
        server.parent_uid = Some("living-room".to_string());
        server.sequence += 1;

        let merged = three_way_merge(&base, &local, &server)
            .expect("Equal-sequence re-parenting must still merge, not duplicate");
        assert_eq!(
            merged.parent_uid.as_deref(),
            Some("living-room"),
            "On a sequence tie the already-committed server parent must be kept"
        );
    }

    #[test]
    fn test_reparent_only_local_changed_keeps_local_parent() {
        let mut base = Task::new("Repot the fern", &HashMap::new(), None);
        base.parent_uid = Some("old-parent".to_string());

        let mut local = base.clone();
        local.parent_uid = Some("balcony-garden".to_string());
        let server = base.clone();

        let merged =
            three_way_merge(&base, &local, &server).expect("Unopposed local move must merge");
        assert_eq!(merged.parent_uid.as_deref(), Some("balcony-garden"));
    }

    fn alarm(uid: &str, trigger: chrono::DateTime<chrono::Utc>) -> crate::model::Alarm {
        let mut a = crate::model::Alarm::new_absolute(trigger);
        a.uid = uid.to_string();
        a
    }

    fn snooze_alarm(
        uid: &str,
        root: &str,
        trigger: chrono::DateTime<chrono::Utc>,
    ) -> crate::model::Alarm {
        let mut a = alarm(uid, trigger);
        a.related_to_uid = Some(root.to_string());
        a.relation_type = Some("SNOOZE".to_string());
        a.description = Some("Snoozed".to_string());
        a
    }

    fn acknowledged(mut a: crate::model::Alarm) -> crate::model::Alarm {
        a.acknowledged = Some(chrono::Utc::now());
        a
    }

    #[test]
    fn test_merge_snooze_race_delete_local_vs_acknowledge_server_is_not_a_conflict() {
        // Base: the original alarm was acknowledged and snoozed once (S1).
        let t0 = chrono::Utc::now() - chrono::Duration::minutes(60);
        let t1 = t0 + chrono::Duration::minutes(5);
        let t2 = t0 + chrono::Duration::minutes(10);
        let mut base = Task::new("Donate blood", &HashMap::new(), None);
        base.alarms = vec![acknowledged(alarm("a0", t0)), snooze_alarm("s1", "a0", t1)];

        // Local snoozed S1 away: S1 is gone, a newer snooze S2 is active.
        let mut local = base.clone();
        local.alarms = vec![acknowledged(alarm("a0", t0)), snooze_alarm("s2", "a0", t2)];

        // Server (another client) merely acknowledged S1 — the same snooze.
        let mut server = base.clone();
        server.alarms[1].acknowledged = Some(chrono::Utc::now());

        let merged = three_way_merge(&base, &local, &server).expect(
            "Local snooze-away + server acknowledge of the same alarm must merge, \
             not hard-conflict into a Conflict Copy",
        );
        assert!(
            !merged.alarms.iter().any(|a| a.uid == "s1"),
            "The snoozed-away alarm must stay gone: {:?}",
            merged.alarms
        );
        assert!(
            merged
                .alarms
                .iter()
                .any(|a| a.uid == "s2" && a.acknowledged.is_none()),
            "The newer local snooze must survive: {:?}",
            merged.alarms
        );
    }

    #[test]
    fn test_merge_does_not_resurrect_snoozed_away_alarm_from_server() {
        // Base: original alarm only.
        let t0 = chrono::Utc::now() - chrono::Duration::minutes(60);
        let t1 = t0 + chrono::Duration::minutes(5);
        let t2 = t0 + chrono::Duration::minutes(10);
        let mut base = Task::new("Donate blood", &HashMap::new(), None);
        base.alarms = vec![alarm("a0", t0)];

        // Local snoozed twice: A0 acknowledged, S1 snoozed away, S2 active.
        let mut local = base.clone();
        local.alarms = vec![acknowledged(alarm("a0", t0)), snooze_alarm("s2", "a0", t2)];

        // Server still holds the intermediate state with S1 active.
        let mut server = base.clone();
        server.alarms = vec![acknowledged(alarm("a0", t0)), snooze_alarm("s1", "a0", t1)];

        let merged = three_way_merge(&base, &local, &server)
            .expect("A superseded snooze must merge, not resurrect");
        assert!(
            !merged.alarms.iter().any(|a| a.uid == "s1"),
            "The snoozed-away alarm must not be resurrected: {:?}",
            merged.alarms
        );
        assert!(
            merged
                .alarms
                .iter()
                .any(|a| a.uid == "s2" && a.acknowledged.is_none()),
            "The newer local snooze must survive: {:?}",
            merged.alarms
        );
    }

    #[test]
    fn test_merge_keeps_server_snooze_when_local_has_no_newer_snooze() {
        // Base: original alarm only.
        let t0 = chrono::Utc::now() - chrono::Duration::minutes(60);
        let t1 = t0 + chrono::Duration::minutes(5);
        let mut base = Task::new("Donate blood", &HashMap::new(), None);
        base.alarms = vec![alarm("a0", t0)];

        // Local only acknowledged the original alarm (dismissed, no snooze).
        let mut local = base.clone();
        local.alarms = vec![acknowledged(alarm("a0", t0))];

        // Server (another client) snoozed it.
        let mut server = base.clone();
        server.alarms = vec![acknowledged(alarm("a0", t0)), snooze_alarm("s1", "a0", t1)];

        let merged =
            three_way_merge(&base, &local, &server).expect("An unopposed server snooze must merge");
        assert!(
            merged
                .alarms
                .iter()
                .any(|a| a.uid == "s1" && a.acknowledged.is_none()),
            "The other client's snooze must be kept: {:?}",
            merged.alarms
        );
    }
}
