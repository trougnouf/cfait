// SPDX-License-Identifier: GPL-3.0-or-later
//! Regression tests for input parsing bugs.
use cfait::model::parser::{parse_smart_date, split_input_respecting_quotes};
use cfait::model::{AlarmTrigger, DateType, Task};
use chrono::{Local, Timelike};
use std::collections::HashMap;

#[test]
fn test_smart_date_month_parsing() {
    // Valid YYYY-MM month token
    assert_eq!(
        parse_smart_date("2024-01"),
        Some(DateType::Month(2024, 1)),
        "YYYY-MM should parse as a month"
    );
    // 7-byte tokens with a multibyte char used to panic (byte slice on a
    // char boundary); they must simply not parse as a month.
    assert_eq!(
        parse_smart_date("202é-1"),
        None,
        "garbled month must not panic"
    );
    assert_eq!(
        parse_smart_date("é202-1"),
        None,
        "garbled month must not panic"
    );
}

#[test]
fn test_mixed_text_and_reminder_syntax() {
    // Input: "rem today rem:today 15:02"
    // Expectation:
    //   Summary: "rem today"
    //   Alarm: Absolute at 15:02 today

    let aliases = HashMap::new();
    let t = Task::new("rem today rem:today 15:02", &aliases, None);

    assert_eq!(
        t.summary, "rem today",
        "Bare 'rem' and 'today' should be text, not escaped"
    );

    assert_eq!(t.alarms.len(), 1, "Should have 1 alarm");
    match t.alarms[0].trigger {
        AlarmTrigger::Absolute(dt) => {
            let local = dt.with_timezone(&Local);
            assert_eq!(local.hour(), 15);
            assert_eq!(local.minute(), 2);
            assert_eq!(local.date_naive(), Local::now().date_naive());
        }
        _ => panic!("Expected absolute trigger"),
    }
}

// --- Inline Tags Tests (##tag and @@@location) ---

#[test]
fn test_double_hash_inline_tag() {
    let aliases = HashMap::new();

    // Test: "Apply ##CDV suggestions on ##JDDC"
    // Should save as:
    // - Title: "Apply CDV suggestions on JDDC"
    // - Tags: ["CDV", "JDDC"]
    let t = Task::new("Apply ##CDV suggestions on ##JDDC", &aliases, None);

    assert_eq!(t.summary, "Apply CDV suggestions on JDDC");
    assert_eq!(t.categories, vec!["CDV", "JDDC"]);
}

#[test]
fn test_triple_at_inline_location() {
    let aliases = HashMap::new();

    // Test: "Fix @@@Office printer"
    // Should save as:
    // - Title: "Fix Office printer"
    // - Location: "Office"
    let t = Task::new("Fix @@@Office printer", &aliases, None);

    assert_eq!(t.summary, "Fix Office printer");
    assert_eq!(t.locations, vec!["Office".to_string()]);
}

#[test]
fn test_mixed_inline_and_regular_tags() {
    let aliases = HashMap::new();

    // Test: "Apply ##CDV suggestions #urgent"
    // Should save as:
    // - Title: "Apply CDV suggestions"
    // - Tags: ["CDV", "urgent"]
    let t = Task::new("Apply ##CDV suggestions #urgent", &aliases, None);

    assert_eq!(t.summary, "Apply CDV suggestions");
    assert!(t.categories.contains(&"CDV".to_string()));
    assert!(t.categories.contains(&"urgent".to_string()));
}

#[test]
fn test_mixed_inline_and_regular_locations() {
    let aliases = HashMap::new();

    // Test: "Visit @@@Home and @@Office"
    // Should save as:
    // - Title: "Visit Home and"
    // - Locations: ["Home", "Office"] (both locations are kept)
    let t = Task::new("Visit @@@Home and @@Office", &aliases, None);

    assert_eq!(t.summary, "Visit Home and");
    assert_eq!(t.locations, vec!["Home".to_string(), "Office".to_string()]);
}

#[test]
fn test_inline_tag_with_hierarchy() {
    let aliases = HashMap::new();

    // Test: "Apply ##work:urgent task"
    // Should save as:
    // - Title: "Apply work:urgent task"
    // - Tags: ["work:urgent"]
    let t = Task::new("Apply ##work:urgent task", &aliases, None);

    assert_eq!(t.summary, "Apply work:urgent task");
    assert_eq!(t.categories, vec!["work:urgent"]);
}

#[test]
fn test_inline_location_with_hierarchy() {
    let aliases = HashMap::new();

    // Test: "Go to @@@home:garage"
    // Should save as:
    // - Title: "Go to home:garage"
    // - Location: "home:garage"
    let t = Task::new("Go to @@@home:garage", &aliases, None);

    assert_eq!(t.summary, "Go to home:garage");
    assert_eq!(t.locations, vec!["home:garage".to_string()]);
}

#[test]
fn test_single_hash_still_works() {
    let aliases = HashMap::new();

    // Test: "Apply #CDV suggestions"
    // Should save as:
    // - Title: "Apply suggestions"
    // - Tags: ["CDV"]
    let t = Task::new("Apply #CDV suggestions", &aliases, None);

    assert_eq!(t.summary, "Apply suggestions");
    assert_eq!(t.categories, vec!["CDV"]);
}

#[test]
fn test_double_at_still_works() {
    let aliases = HashMap::new();

    // Test: "Fix @@Office printer"
    // Should save as:
    // - Title: "Fix printer"
    // - Location: "Office"
    let t = Task::new("Fix @@Office printer", &aliases, None);

    assert_eq!(t.summary, "Fix printer");
    assert_eq!(t.locations, vec!["Office".to_string()]);
}

#[test]
fn test_empty_inline_tag() {
    let aliases = HashMap::new();

    // Test: "Task ##"
    // Should save as:
    // - Title: "Task" (empty tag removed entirely)
    // - Tags: []
    let t = Task::new("Task ##", &aliases, None);

    assert_eq!(t.summary, "Task");
    assert!(t.categories.is_empty());
}

#[test]
fn test_empty_inline_location() {
    let aliases = HashMap::new();

    // Test: "Task @@@"
    // Should save as:
    // - Title: "Task @@@" (empty triple-@ kept in title)
    // - Location: None
    let t = Task::new("Task @@@", &aliases, None);

    assert_eq!(t.summary, "Task @@@");
    assert!(t.locations.is_empty());
}

#[test]
fn test_quoted_inline_tag() {
    let aliases = HashMap::new();

    // Test: "Apply ##"CDV" suggestions"
    // Should save as:
    // - Title: "Apply CDV suggestions"
    // - Tags: ["CDV"]
    let t = Task::new("Apply ##\"CDV\" suggestions", &aliases, None);

    assert_eq!(t.summary, "Apply CDV suggestions");
    assert_eq!(t.categories, vec!["CDV"]);
}

#[test]
fn test_quoted_inline_location() {
    let aliases = HashMap::new();

    // Test: "Go to @@@\"My Office\""
    // Should save as:
    // - Title: "Go to My Office"
    // - Location: "My Office"
    let t = Task::new("Go to @@@\"My Office\"", &aliases, None);

    assert_eq!(t.summary, "Go to My Office");
    assert_eq!(t.locations, vec!["My Office".to_string()]);
}

#[test]
fn test_bare_keywords_not_escaped() {
    let aliases = HashMap::new();
    let t = Task::new("Meeting today or tomorrow", &aliases, None);

    // Should NOT be "Meeting \today or \tomorrow"
    assert_eq!(t.summary, "Meeting today or tomorrow");
    assert!(t.due.is_none());

    // But prefixed should work
    let t2 = Task::new("Meeting @today", &aliases, None);
    assert_eq!(t2.summary, "Meeting");
    assert!(t2.due.is_some());
}

#[test]
fn test_reminder_date_and_time_roundtrip() {
    use chrono::Duration;

    let aliases = HashMap::new();

    // 1. Parse "rem:tomorrow 16:00"
    let t = Task::new("test rem:tomorrow 16:00", &aliases, None);

    assert_eq!(t.alarms.len(), 1);
    match t.alarms[0].trigger {
        AlarmTrigger::Absolute(dt) => {
            let local = dt.with_timezone(&Local);
            let tomorrow = Local::now().date_naive() + Duration::days(1);

            assert_eq!(local.date_naive(), tomorrow, "Date should be tomorrow");
            assert_eq!(local.hour(), 16, "Time should be 16:00");
        }
        _ => panic!("Expected absolute trigger"),
    }

    // 2. Check Smart String reconstruction (The Bug Fix)
    let smart = t.to_smart_string();
    // Should reconstruct as "test rem:tomorrow 16:00" (preserving the keyword)
    assert!(
        smart.contains("rem:tomorrow 16:00"),
        "Should preserve 'tomorrow' keyword in roundtrip. Got: {}",
        smart
    );
}

#[test]
fn test_rem_in_syntax() {
    let aliases = HashMap::new();

    // Test "rem:in 5m"
    let t = Task::new("Pizza rem:in 5m", &aliases, None);

    assert_eq!(t.summary, "Pizza");
    assert_eq!(t.alarms.len(), 1);

    match t.alarms[0].trigger {
        AlarmTrigger::Absolute(dt) => {
            let now = Local::now();
            let diff = dt.with_timezone(&Local) - now;
            // Allow small execution delta (e.g. 4m 59s)
            assert!(
                diff.num_seconds() > 290 && diff.num_seconds() <= 300,
                "Should be ~5 mins from now"
            );
        }
        _ => panic!("rem:in should create Absolute alarm"),
    }

    // Test "rem: in 1 hour" (with spaces)
    let t2 = Task::new("Long task rem: in 1 hour", &aliases, None);
    assert_eq!(t2.alarms.len(), 1);
    match t2.alarms[0].trigger {
        AlarmTrigger::Absolute(dt) => {
            let now = Local::now();
            let diff = dt.with_timezone(&Local) - now;
            assert!(diff.num_minutes() >= 59 && diff.num_minutes() <= 60);
        }
        _ => panic!(),
    }
}

// --- Quote pairing tests (inch marks vs quoted phrases) ---

fn token_texts(input: &str) -> Vec<String> {
    split_input_respecting_quotes(input)
        .into_iter()
        .map(|(_, _, s)| s)
        .collect()
}

#[test]
fn test_inch_mark_does_not_swallow_later_tokens() {
    // Regression: a quote attached to a word (the inch mark in `5"`) used to
    // pair with the next quote anywhere later in the input, swallowing every
    // word in between into a single token.
    assert_eq!(
        token_texts("5\" tall and \"wide\""),
        vec!["5\"", "tall", "and", "\"wide\""]
    );
}

#[test]
fn test_inch_marks_stay_in_their_own_tokens() {
    let aliases = HashMap::new();
    let t = Task::new("Buy 6\" pots and \"large\" ones", &aliases, None);
    // The inch mark stays literal; the quoted phrase keeps its quotes in the
    // summary text (quotes are only stripped for tags/locations/desc).
    assert_eq!(t.summary, "Buy 6\" pots and \"large\" ones");
}

#[test]
fn test_two_inch_marks_without_any_quoted_phrase() {
    let aliases = HashMap::new();
    let t = Task::new("5\" and 6\" stakes for the garden", &aliases, None);
    assert_eq!(t.summary, "5\" and 6\" stakes for the garden");
}

#[test]
fn test_unterminated_quote_at_token_start_stays_literal() {
    let aliases = HashMap::new();
    let t = Task::new("I said \"wide and never closed", &aliases, None);
    assert_eq!(t.summary, "I said \"wide and never closed");
}

#[test]
fn test_quoted_phrase_with_spaces_still_one_token() {
    let aliases = HashMap::new();
    let t = Task::new("Read \"The Hobbit\" tonight", &aliases, None);
    assert_eq!(t.summary, "Read \"The Hobbit\" tonight");
    assert_eq!(
        token_texts("Read \"The Hobbit\" tonight"),
        vec!["Read", "\"The Hobbit\"", "tonight"]
    );
}

#[test]
fn test_keyword_value_and_inch_mark_together() {
    let aliases = HashMap::new();
    let t = Task::new("desc:\"water ferns\" and 5\" pots", &aliases, None);
    assert_eq!(t.description, "water ferns");
    assert_eq!(t.summary, "and 5\" pots");
}

#[test]
fn test_removing_is_blocked_unblocks_task() {
    // Deleting the is:blocked token and saving must clear manual_block,
    // the same way deleting is:pinned clears pinned
    // (https://github.com/trougnouf/cfait/issues/138).
    let aliases = HashMap::new();
    let mut task = Task::new("Paint the fence is:blocked is:pinned", &aliases, None);
    assert!(task.manual_block && task.pinned);

    task.apply_smart_input("Paint the fence", &aliases, None);

    assert!(!task.pinned);
    assert!(!task.manual_block);
}
