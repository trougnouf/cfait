// SPDX-License-Identifier: GPL-3.0-or-later
//! Tests for smart input processing.
/* Updated: Pass is_search = false to tokenizer calls in tests so highlighting logic treats these as input mode. */
use cfait::model::{
    Task,
    parser::{SyntaxType, expand_braces, parse_reminder_duration, tokenize_smart_input},
    validate_alias_integrity,
};
use chrono::{Duration, Local};
use std::collections::HashMap;

#[test]
fn test_brace_expansion() {
    let input = "gaming{genre={metroidvania, platform}, multiplayer{coop, online}}";
    let expanded = expand_braces(input);
    assert_eq!(expanded.len(), 4);
    assert!(expanded.contains(&"gaming:genre=metroidvania".to_string()));
    assert!(expanded.contains(&"gaming:genre=platform".to_string()));
    assert!(expanded.contains(&"gaming:multiplayer:coop".to_string()));
    assert!(expanded.contains(&"gaming:multiplayer:online".to_string()));
}

#[test]
fn test_basic_parsing() {
    let aliases = HashMap::new();
    let task = Task::new("Buy milk @@Kroger url:google.com", &aliases, None);

    assert_eq!(task.summary, "Buy milk");
    assert_eq!(task.locations, vec!["Kroger".to_string()]);
    assert_eq!(task.url, Some("https://google.com".to_string()));
}

#[test]
fn test_quoting_and_escaping() {
    let aliases = HashMap::new();
    // Input: @@"San Francisco" desc:"Line 1\"Line 2"
    // Expected Location: San Francisco
    // Expected Desc: Line 1"Line 2 (Escaped quote becomes literal quote)
    let task = Task::new(
        "@@\"San Francisco\" desc:\"Line 1\\\"Line 2\"",
        &aliases,
        None,
    );

    assert_eq!(task.locations, vec!["San Francisco".to_string()]);
    assert_eq!(task.description, "Line 1\"Line 2".to_string());
}

#[test]
fn test_alias_expansion() {
    let mut aliases = HashMap::new();
    // #shop -> expands to @@mall and adds #buy tag
    aliases.insert(
        "shop".to_string(),
        vec!["@@mall".to_string(), "#buy".to_string()],
    );

    let task = Task::new("Get shoes #shop", &aliases, None);

    // Summary strips tags that were processed
    assert_eq!(task.summary, "Get shoes");
    assert_eq!(task.locations, vec!["mall".to_string()]);
    assert!(task.categories.contains(&"shop".to_string()));
    assert!(task.categories.contains(&"buy".to_string()));
}

#[test]
fn test_alias_precedence() {
    let mut aliases = HashMap::new();
    // #home sets implicit location
    aliases.insert("home".to_string(), vec!["@@home_addr".to_string()]);

    // User explicitly adds location while using the #home tag
    let task = Task::new("@@work_addr #home", &aliases, None);

    // Both user input and alias expansion are kept
    assert_eq!(
        task.locations,
        vec!["home_addr".to_string(), "work_addr".to_string()]
    );
    assert!(task.categories.contains(&"home".to_string()));
}

#[test]
fn test_recursive_alias_expansion() {
    let mut aliases = HashMap::new();
    // #a -> #b
    // #b -> @@final_dest
    aliases.insert("a".to_string(), vec!["#b".to_string()]);
    aliases.insert("b".to_string(), vec!["@@final_dest".to_string()]);

    let task = Task::new("Go #a", &aliases, None);

    assert_eq!(task.locations, vec!["final_dest".to_string()]);
    assert!(task.categories.contains(&"a".to_string()));
    assert!(task.categories.contains(&"b".to_string()));
}

#[test]
fn test_cycle_detection_runtime() {
    let mut aliases = HashMap::new();
    // #a -> #b, #b -> #a
    aliases.insert("a".to_string(), vec!["#b".to_string()]);
    aliases.insert("b".to_string(), vec!["#a".to_string()]);

    // Should not hang or crash
    let task = Task::new("Task #a", &aliases, None);

    // Should contain both tags involved in cycle
    assert!(task.categories.contains(&"a".to_string()));
    assert!(task.categories.contains(&"b".to_string()));
}

#[test]
fn test_integrity_validation() {
    let mut aliases = HashMap::new();
    aliases.insert("a".to_string(), vec!["#b".to_string()]);

    // Valid update
    assert!(validate_alias_integrity("b", &["#c".to_string()], &aliases).is_ok());

    // Cyclic update (#b -> #a, while #a -> #b)
    let res = validate_alias_integrity("b", &["#a".to_string()], &aliases);
    assert!(res.is_err());
    assert_eq!(
        res.unwrap_err(),
        "Circular dependency: 'b' leads back to itself."
    );

    // Self reference
    let res_self = validate_alias_integrity("x", &["#x".to_string()], &aliases);
    assert!(res_self.is_err());
}

#[test]
fn test_geo_and_description() {
    let aliases = HashMap::new();
    let task = Task::new(
        "Visit geo:50.12,4.32 desc:\"View from top\"",
        &aliases,
        None,
    );

    assert_eq!(task.geo, Some("50.12,4.32".to_string()));
    assert_eq!(task.description, "View from top");
}

#[test]
fn test_alias_subtag_expansion() {
    let mut aliases = HashMap::new();
    // Alias: #cfait -> #dev
    aliases.insert("cfait".to_string(), vec!["#dev".to_string()]);

    // Input: #cfait:gui (Sub-tag of alias key)
    let task = Task::new("Task #cfait:gui", &aliases, None);

    // Expectation:
    // 1. #cfait:gui should remain (User input)
    // 2. #dev should be added (Alias match on parent 'cfait')
    assert!(task.categories.contains(&"cfait:gui".to_string()));
    assert!(task.categories.contains(&"dev".to_string()));
}

#[test]
fn test_alias_preserves_sigils() {
    let mut aliases = HashMap::new();
    // Alias: #home -> @@"123 Main St"
    aliases.insert("home".to_string(), vec!["@@\"123 Main St\"".to_string()]);

    let task = Task::new("Go #home", &aliases, None);

    assert_eq!(task.locations, vec!["123 Main St".to_string()]);
    assert!(task.categories.contains(&"home".to_string()));
}

#[test]
fn test_natural_date_parsing_in_keyword() {
    let aliases = HashMap::new();
    let t1 = Task::new("Meeting @in 2 weeks", &aliases, None);
    let now = Local::now();
    let expected = now + Duration::days(14);

    assert!(t1.due.is_some());
    let due = t1.due.unwrap();

    assert_eq!(due.to_date_naive(), expected.date_naive());

    let t2 = Task::new("Work ^in 3 days", &aliases, None);
    assert!(t2.dtstart.is_some());
    let start = t2.dtstart.unwrap();
    assert_eq!(
        start.to_date_naive(),
        (now + Duration::days(3)).date_naive()
    );

    // 3. Edge Case: "in" used as a preposition (not a date)
    let t3 = Task::new("Turn report in", &aliases, None);
    assert!(t3.due.is_none());
    assert!(t3.dtstart.is_none());
    assert_eq!(t3.summary, "Turn report in");

    // 4. Edge Case: "in" followed by non-number
    let t4 = Task::new("Go in room", &aliases, None);
    assert!(t4.due.is_none());
}

#[test]
fn test_syntax_highlighting_tokens_for_in_keyword() {
    let input = "Buy food @in 2 days #chores";
    let tokens = tokenize_smart_input(input, false);

    let due_token = tokens.iter().find(|t| t.kind == SyntaxType::DueDate);
    assert!(due_token.is_some(), "DueDate token for '@in' was not found");
    let t = due_token.unwrap();
    assert_eq!(&input[t.start..t.end], "@in 2 days");
}

#[test]
fn test_reminder_syntax_highlighting_with_time() {
    // Test rem:tomorrow 16:00
    let input = "test rem:tomorrow 16:00";
    let tokens = tokenize_smart_input(input, false);

    let reminder_token = tokens.iter().find(|t| t.kind == SyntaxType::Reminder);
    assert!(
        reminder_token.is_some(),
        "Reminder token for 'rem:tomorrow 16:00' was not found"
    );
    let t = reminder_token.unwrap();
    assert_eq!(
        &input[t.start..t.end],
        "rem:tomorrow 16:00",
        "Reminder should include both date and time"
    );
}

#[test]
fn test_reminder_syntax_highlighting_with_full_date() {
    // Test rem:2025-12-27 09:00
    let input = "meeting rem:2025-12-27 09:00";
    let tokens = tokenize_smart_input(input, false);

    let reminder_token = tokens.iter().find(|t| t.kind == SyntaxType::Reminder);
    assert!(
        reminder_token.is_some(),
        "Reminder token for 'rem:2025-12-27 09:00' was not found"
    );
    let t = reminder_token.unwrap();
    assert_eq!(
        &input[t.start..t.end],
        "rem:2025-12-27 09:00",
        "Reminder should include full date and time"
    );
}

#[test]
fn test_reminder_syntax_highlighting_rem_in() {
    // Test rem:in 5m
    let input = "Pizza rem:in 5m";
    let tokens = tokenize_smart_input(input, false);

    let reminder_token = tokens.iter().find(|t| t.kind == SyntaxType::Reminder);
    assert!(
        reminder_token.is_some(),
        "Reminder token for 'rem:in 5m' was not found"
    );
    let t = reminder_token.unwrap();
    assert_eq!(
        &input[t.start..t.end],
        "rem:in 5m",
        "Reminder should include 'in' keyword and duration"
    );
}

#[test]
fn test_reminder_syntax_highlighting_with_space() {
    // Test rem: tomorrow 16:00 (space after colon)
    let input = "test rem: tomorrow 16:00";
    let tokens = tokenize_smart_input(input, false);

    let reminder_token = tokens.iter().find(|t| t.kind == SyntaxType::Reminder);
    assert!(
        reminder_token.is_some(),
        "Reminder token for 'rem: tomorrow 16:00' was not found"
    );
    let t = reminder_token.unwrap();
    assert_eq!(
        &input[t.start..t.end],
        "rem: tomorrow 16:00",
        "Reminder with space after colon should include date and time"
    );
}

#[test]
fn test_reminder_syntax_highlighting_compound_duration() {
    // Compound durations sum into one reminder when parsed; the highlighted
    // span must cover them whole so clients can list and remove them whole.
    for (input, expected) in [
        ("Pizza rem:in 2h 20m", "rem:in 2h 20m"),
        ("Pizza rem:2h 30m", "rem:2h 30m"),
        ("Pizza rem: 2h 30m", "rem: 2h 30m"),
        ("Pizza rem:in 2h30m", "rem:in 2h30m"),
        ("Pizza rem:in 2 hours", "rem:in 2 hours"),
    ] {
        let tokens = tokenize_smart_input(input, false);
        let t = tokens
            .iter()
            .find(|t| t.kind == SyntaxType::Reminder)
            .unwrap_or_else(|| panic!("no Reminder token for {input:?}"));
        assert_eq!(&input[t.start..t.end], expected, "span for {input:?}");
    }
}

#[test]
fn test_reminder_syntax_highlighting_duration_stops_at_other_words() {
    let input = "Pizza rem:2h 30m with basil";
    let tokens = tokenize_smart_input(input, false);
    let t = tokens
        .iter()
        .find(|t| t.kind == SyntaxType::Reminder)
        .expect("no Reminder token");
    assert_eq!(&input[t.start..t.end], "rem:2h 30m");
}

#[test]
fn test_reminder_syntax_highlighting_time_only() {
    // Test rem:today (just time)
    let input = "call rem:14:30";
    let tokens = tokenize_smart_input(input, false);

    let reminder_token = tokens.iter().find(|t| t.kind == SyntaxType::Reminder);
    assert!(
        reminder_token.is_some(),
        "Reminder token for 'rem:14:30' was not found"
    );
    let t = reminder_token.unwrap();
    assert_eq!(&input[t.start..t.end], "rem:14:30");
}

#[test]
fn test_is_archived_token() {
    let aliases = HashMap::new();
    let task = Task::new("Old garden notes is:page is:archived", &aliases, None);
    assert_eq!(task.summary, "Old garden notes");
    assert!(task.is_journal);
    assert!(task.archived);

    // The token round-trips through the smart string.
    let smart = task.to_smart_string();
    assert!(smart.contains("is:archived"), "got: {smart}");
    let reparsed = Task::new(&smart, &aliases, None);
    assert!(reparsed.is_journal);
    assert!(reparsed.archived);

    // Removing the token un-archives on re-edit.
    let mut edited = task.clone();
    edited.apply_smart_input("Old garden notes is:page", &aliases, None);
    assert!(!edited.archived);
    assert_eq!(edited.summary, "Old garden notes");
}

#[test]
fn test_is_archived_search_filter() {
    let mut store =
        cfait::store::TaskStore::new(std::sync::Arc::new(cfait::context::TestContext::new()));
    let mut archived_page = Task::new("Old notes is:page is:archived", &HashMap::new(), None);
    archived_page.uid = "archived-page".to_string();
    let mut plain_page = Task::new("Fresh notes is:page", &HashMap::new(), None);
    plain_page.uid = "plain-page".to_string();
    store.add_task(archived_page);
    store.add_task(plain_page);

    let archived = store.get_task_ref("archived-page").unwrap();
    let plain = store.get_task_ref("plain-page").unwrap();
    assert!(archived.matches_search_term("is:archived", &store));
    assert!(!plain.matches_search_term("is:archived", &store));
}

#[test]
fn test_parse_reminder_duration() {
    assert_eq!(parse_reminder_duration("2h 30m"), Some(150));
    assert_eq!(parse_reminder_duration("2h30m"), Some(150));
    assert_eq!(parse_reminder_duration("90m"), Some(90));
    assert_eq!(parse_reminder_duration("2 hours"), Some(120));
    assert_eq!(parse_reminder_duration("1d"), Some(1440));
    // Any unrecognized token rejects the whole input (strict, unlike the
    // lenient smart-input parser which would leak the tail into the summary).
    assert_eq!(parse_reminder_duration(""), None);
    assert_eq!(parse_reminder_duration("banana"), None);
    assert_eq!(parse_reminder_duration("2h banana"), None);
    assert_eq!(parse_reminder_duration("2h 30"), None);
    assert_eq!(parse_reminder_duration("in 2h"), None);
}
