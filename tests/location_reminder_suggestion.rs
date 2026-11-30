// SPDX-License-Identifier: GPL-3.0-or-later
//! Location-reminder autocomplete: after `rem:@@place` names a known location,
//! the `:leave` and `:Nm` radius modifiers are offered; while a modifier is
//! being typed after `:`, it is completed (or appended to if already complete).
use cfait::context::TestContext;
use cfait::model::autocomplete::suggest;
use cfait::store::TaskStore;
use std::collections::HashMap;
use std::sync::Arc;

fn aliases() -> HashMap<String, Vec<String>> {
    HashMap::from([
        ("@@store".to_string(), vec!["#groceries".to_string()]),
        ("@@work".to_string(), vec!["#job".to_string()]),
        ("@@store2".to_string(), vec!["#groceries".to_string()]),
    ])
}

fn suggest_at(input: &str) -> Option<(std::ops::Range<usize>, Vec<String>)> {
    let store = TaskStore::new(Arc::new(TestContext::new()));
    suggest(input, input.len(), &store, &aliases(), &[], &[])
        .map(|(range, suggs)| (range, suggs.into_iter().map(|s| s.replacement).collect()))
}

#[test]
fn partial_location_still_suggests_locations() {
    let (range, values) = suggest_at("rem:@@st").expect("partial place must suggest locations");
    assert_eq!(range, 0..8);
    assert_eq!(
        values,
        vec!["rem:@@store".to_string(), "rem:@@store2".to_string()]
    );
}

#[test]
fn complete_location_offers_modifiers_first_then_longer_matches() {
    let (_, values) = suggest_at("rem:@@store").expect("complete place must offer modifiers");
    assert_eq!(
        values,
        vec![
            "rem:@@store:leave".to_string(),
            "rem:@@store:100m".to_string(),
            "rem:@@store:300m".to_string(),
            "rem:@@store:500m".to_string(),
            "rem:@@store:1000m".to_string(),
            // the exact match itself is a no-op and dropped; longer matches stay
            "rem:@@store2".to_string(),
        ]
    );
}

#[test]
fn colon_after_complete_location_lists_all_modifiers() {
    let (_, values) = suggest_at("rem:@@work:").expect("bare colon must list modifiers");
    assert_eq!(
        values,
        vec![
            "rem:@@work:leave".to_string(),
            "rem:@@work:100m".to_string(),
            "rem:@@work:300m".to_string(),
            "rem:@@work:500m".to_string(),
            "rem:@@work:1000m".to_string(),
        ]
    );
}

#[test]
fn partial_leave_modifier_is_completed() {
    let (_, values) = suggest_at("rem:@@work:le").expect("partial leave must complete");
    assert_eq!(values, vec!["rem:@@work:leave".to_string()]);
}

#[test]
fn bare_digits_are_a_complete_radius_and_get_leave_appended() {
    // `parse_meters` accepts bare digits as meters, so `5` is a complete 5 m
    // radius, not a prefix of `500m`.
    let (_, values) = suggest_at("rem:@@work:5").expect("complete radius must append leave");
    assert_eq!(values, vec!["rem:@@work:5:leave".to_string()]);
}

#[test]
fn complete_leave_appends_radius() {
    let (_, values) = suggest_at("rem:@@work:leave").expect("complete leave must append radius");
    assert_eq!(
        values,
        vec![
            "rem:@@work:leave:100m".to_string(),
            "rem:@@work:leave:300m".to_string(),
            "rem:@@work:leave:500m".to_string(),
            "rem:@@work:leave:1000m".to_string(),
        ]
    );
}

#[test]
fn complete_radius_appends_leave() {
    let (_, values) = suggest_at("rem:@@work:500m").expect("complete radius must append leave");
    assert_eq!(values, vec!["rem:@@work:500m:leave".to_string()]);
}

#[test]
fn both_modifiers_set_offers_nothing_new() {
    assert!(suggest_at("rem:@@work:leave:500m").is_none());
    assert!(suggest_at("rem:@@work:500m:leave").is_none());
}

#[test]
fn multiple_locations_offer_modifiers_when_all_known() {
    let (_, values) =
        suggest_at("rem:@@store|work").expect("known place list must offer modifiers");
    assert_eq!(
        values,
        vec![
            "rem:@@store|work:leave".to_string(),
            "rem:@@store|work:100m".to_string(),
            "rem:@@store|work:300m".to_string(),
            "rem:@@store|work:500m".to_string(),
            "rem:@@store|work:1000m".to_string(),
        ]
    );
}

#[test]
fn unknown_location_gets_no_modifier_suggestions() {
    assert!(suggest_at("rem:@@nowhere").is_none());
}

#[test]
fn loc_prefix_reminders_also_offer_modifiers() {
    let (_, values) = suggest_at("rem:loc:work").expect("rem:loc: must offer modifiers too");
    assert!(
        values.contains(&"rem:loc:work:leave".to_string()),
        "expected leave modifier in {:?}",
        values
    );
}
