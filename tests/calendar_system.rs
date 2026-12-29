// SPDX-License-Identifier: GPL-3.0-or-later
//! Tests for the `calendar_system` setting: Jalali / ROC / Buddhist display
//! and input, the `@x:` prefix override, fuzzy-date rejection, and the
//! edit-buffer calendar guards.
//!
//! Like tests/date_format.rs, parsing tests build their own `ParserLexicon`
//! (with an explicit `calendar_system`) and formatters use the `_with`
//! variants, so no test races on the process-global setting. One dedicated
//! test at the end exercises the global setter and restores it.

use cfait::config::CalendarSystem;
use cfait::model::calendar;
use cfait::model::parser::ParserLexicon;
use cfait::model::{DateType, Task};
use chrono::NaiveDate;

fn lex_with(sys: CalendarSystem) -> ParserLexicon {
    let mut lex = ParserLexicon::build();
    lex.calendar_system = sys;
    lex
}

fn all_day(y: i32, m: u32, d: u32) -> DateType {
    DateType::AllDay(NaiveDate::from_ymd_opt(y, m, d).unwrap())
}

fn parse(val: &str, sys: CalendarSystem) -> Option<DateType> {
    cfait::model::parser::parse_smart_date_with_lex(val, &lex_with(sys))
}

#[test]
fn gregorian_mode_is_unchanged() {
    let lex = lex_with(CalendarSystem::Gregorian);
    assert_eq!(
        cfait::model::parser::parse_smart_date_with_lex("2026-12-28", &lex),
        Some(all_day(2026, 12, 28))
    );
    // Fuzzy month/year tokens still work in Gregorian mode.
    assert_eq!(
        cfait::model::parser::parse_smart_date_with_lex("2026-12", &lex),
        Some(DateType::Month(2026, 12))
    );
    assert_eq!(
        cfait::model::parser::parse_smart_date_with_lex("2026", &lex),
        Some(DateType::Year(2026))
    );
}

#[test]
fn jalali_input_parses_to_gregorian_storage() {
    // The issue's example: @1405-10-07 is 2026-12-28.
    assert_eq!(
        parse("1405-10-07", CalendarSystem::Jalali),
        Some(all_day(2026, 12, 28))
    );
    assert_eq!(
        parse("1405/10/07", CalendarSystem::Jalali),
        Some(all_day(2026, 12, 28))
    );
    // Nowruz boundary.
    assert_eq!(
        parse("1405-01-01", CalendarSystem::Jalali),
        Some(all_day(2026, 3, 21))
    );
    // Invalid dates in the system are rejected.
    assert_eq!(parse("1405-13-01", CalendarSystem::Jalali), None);
    assert_eq!(parse("1405-12-31", CalendarSystem::Jalali), None);
}

#[test]
fn jalali_mode_rejects_fuzzy_tokens() {
    // D2: fuzzy month/year tokens are Gregorian-anchored and rejected in
    // non-Gregorian mode (a Jalali month spans two Gregorian months).
    assert_eq!(parse("1405-10", CalendarSystem::Jalali), None);
    assert_eq!(parse("1405", CalendarSystem::Jalali), None);
    // Relative tokens stay calendar-agnostic.
    let today = chrono::Local::now().date_naive();
    assert_eq!(
        parse("today", CalendarSystem::Jalali),
        Some(DateType::AllDay(today))
    );
}

#[test]
fn roc_and_buddhist_input() {
    // ROC years are variable-width (this year is 115).
    assert_eq!(
        parse("115-12-28", CalendarSystem::Roc),
        Some(all_day(2026, 12, 28))
    );
    assert_eq!(
        parse("2569-12-28", CalendarSystem::Buddhist),
        Some(all_day(2026, 12, 28))
    );
    assert_eq!(parse("115-13-01", CalendarSystem::Roc), None);
}

#[test]
fn prefix_override_wins_over_active_system() {
    // In Jalali mode, `@g:` forces Gregorian parsing.
    assert_eq!(
        parse("g:2026-12-28", CalendarSystem::Jalali),
        Some(all_day(2026, 12, 28))
    );
    // In Gregorian mode, `@j:` forces Jalali parsing.
    assert_eq!(
        parse("j:1405-10-07", CalendarSystem::Gregorian),
        Some(all_day(2026, 12, 28))
    );
    assert_eq!(
        parse("r:115-12-28", CalendarSystem::Gregorian),
        Some(all_day(2026, 12, 28))
    );
    assert_eq!(
        parse("b:2569-12-28", CalendarSystem::Gregorian),
        Some(all_day(2026, 12, 28))
    );
    // A prefixed fuzzy token parses under its named system (Gregorian
    // fuzzy tokens round-trip in any mode).
    assert_eq!(
        parse("g:2026-12", CalendarSystem::Jalali),
        Some(DateType::Month(2026, 12))
    );
    // Unknown prefixes are not treated as overrides.
    assert_eq!(parse("x:2026-12-28", CalendarSystem::Gregorian), None);
}

#[test]
fn format_smart_emits_active_system() {
    let due = DateType::AllDay(NaiveDate::from_ymd_opt(2026, 12, 28).unwrap());
    assert_eq!(
        due.format_smart_with(CalendarSystem::Gregorian),
        "2026-12-28"
    );
    assert_eq!(due.format_smart_with(CalendarSystem::Jalali), "1405-10-07");
    assert_eq!(due.format_smart_with(CalendarSystem::Roc), "115-12-28");
    assert_eq!(
        due.format_smart_with(CalendarSystem::Buddhist),
        "2569-12-28"
    );
    // Fuzzy dates keep their Gregorian meaning via the `@g:` prefix so they
    // round-trip in any mode.
    let fuzzy = DateType::Month(2026, 12);
    assert_eq!(
        fuzzy.format_smart_with(CalendarSystem::Gregorian),
        "2026-12"
    );
    assert_eq!(fuzzy.format_smart_with(CalendarSystem::Jalali), "g:2026-12");
    // Display carries the same marker, so a task row never shows a bare
    // Gregorian string that reads as a local-system date.
    assert_eq!(
        fuzzy.format_display_with(CalendarSystem::Gregorian),
        "2026-12"
    );
    assert_eq!(
        fuzzy.format_display_with(CalendarSystem::Jalali),
        "g:2026-12"
    );
    let fuzzy_year = DateType::Year(2026);
    assert_eq!(
        fuzzy_year.format_display_with(CalendarSystem::Gregorian),
        "2026"
    );
    assert_eq!(
        fuzzy_year.format_display_with(CalendarSystem::Jalali),
        "g:2026"
    );
}

#[test]
fn smart_string_round_trips_per_system() {
    // parse(format(x)) == x for full dates in every system.
    for sys in [
        CalendarSystem::Gregorian,
        CalendarSystem::Jalali,
        CalendarSystem::Roc,
        CalendarSystem::Buddhist,
    ] {
        let lex = lex_with(sys);
        let date = DateType::AllDay(NaiveDate::from_ymd_opt(2026, 12, 28).unwrap());
        let emitted = date.format_smart_with(sys);
        assert_eq!(
            cfait::model::parser::parse_smart_date_with_lex(&emitted, &lex),
            Some(date),
            "system {:?} emitted {}",
            sys,
            emitted
        );
        // Fuzzy dates round-trip too (via the g: prefix outside Gregorian).
        let fuzzy = DateType::Month(2026, 12);
        let emitted = fuzzy.format_smart_with(sys);
        assert_eq!(
            cfait::model::parser::parse_smart_date_with_lex(&emitted, &lex),
            Some(fuzzy),
            "system {:?} emitted {}",
            sys,
            emitted
        );
    }
}

#[test]
fn fuzzy_date_warning() {
    let jalali = lex_with(CalendarSystem::Jalali);
    let gregorian = lex_with(CalendarSystem::Gregorian);

    // Fuzzy tokens in Jalali mode produce a warning...
    assert_eq!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk @1405-10", &jalali).len(),
        1
    );
    assert_eq!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk @1405", &jalali).len(),
        1
    );
    assert_eq!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk due:1405-10", &jalali).len(),
        1
    );
    // ...but not in Gregorian mode...
    assert!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk @2026-12", &gregorian)
            .is_empty()
    );
    // ...not for full dates (they parse fine)...
    assert!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk @1405-10-07", &jalali)
            .is_empty()
    );
    // ...not for prefixed overrides...
    assert!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk @g:2026-12", &jalali)
            .is_empty()
    );
    // ...not for relative tokens...
    assert!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk @tomorrow", &jalali)
            .is_empty()
    );
    // ...and not for non-date tokens.
    assert!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk #garden !1", &jalali)
            .is_empty()
    );
}

#[test]
fn implausible_year_warning() {
    let jalali = lex_with(CalendarSystem::Jalali);
    let gregorian = lex_with(CalendarSystem::Gregorian);
    let roc = lex_with(CalendarSystem::Roc);
    let buddhist = lex_with(CalendarSystem::Buddhist);

    // Gregorian-habit date in Jalali mode: parses "successfully" as Jalali
    // year 2026 (Gregorian 2647) — the warning must fire.
    assert_eq!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk @2026-12-28", &jalali).len(),
        1
    );
    // The issue reporter's original trap, mirrored: Jalali-habit date in
    // Gregorian mode lands in 1405 CE.
    assert_eq!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk @1405-10-07", &gregorian)
            .len(),
        1
    );
    // Plausible dates never warn.
    assert!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk @1405-10-07", &jalali)
            .is_empty()
    );
    assert!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk @2026-12-28", &gregorian)
            .is_empty()
    );
    assert!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk @115-12-28", &roc).is_empty()
    );
    assert!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk @2569-12-28", &buddhist)
            .is_empty()
    );
    // Cross-system habit dates warn in ROC/Buddhist mode too.
    assert_eq!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk @2026-12-28", &roc).len(),
        1
    );
    assert_eq!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk @2026-12-28", &buddhist)
            .len(),
        1
    );
    // An explicit system prefix opts out (deliberate choice).
    assert!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk @g:2026-12-28", &jalali)
            .is_empty()
    );
    // Relative tokens are unaffected.
    assert!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk @tomorrow", &gregorian)
            .is_empty()
    );
    // done:/rem: tokens carry dates under the active system too.
    assert_eq!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk done:2026-12-28", &jalali)
            .len(),
        1
    );
    assert_eq!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk rem:2026-12-28", &jalali)
            .len(),
        1
    );
    assert!(
        cfait::model::parser::smart_input_warnings_with_lex("Buy milk done:1405-10-07", &jalali)
            .is_empty()
    );
    // Two distinct implausible years co-fire (the footer must grow to fit).
    assert_eq!(
        cfait::model::parser::smart_input_warnings_with_lex(
            "Buy milk @2026-12-28 @3000-01-01",
            &jalali
        )
        .len(),
        2
    );
}

#[test]
fn jump_to_date_year_warning() {
    let jalali = lex_with(CalendarSystem::Jalali);
    let gregorian = lex_with(CalendarSystem::Gregorian);

    // Bare date inputs get the same advisory check as smart-input tokens.
    assert_eq!(
        cfait::model::parser::single_date_input_warnings_with_lex("2026-12-28", &jalali).len(),
        1
    );
    assert_eq!(
        cfait::model::parser::single_date_input_warnings_with_lex("1405-10-07", &gregorian).len(),
        1
    );
    // Plausible dates, relative tokens, and explicit prefixes never warn.
    assert!(
        cfait::model::parser::single_date_input_warnings_with_lex("1405-10-07", &jalali).is_empty()
    );
    assert!(
        cfait::model::parser::single_date_input_warnings_with_lex("2026-12-28", &gregorian)
            .is_empty()
    );
    assert!(cfait::model::parser::single_date_input_warnings_with_lex("today", &jalali).is_empty());
    assert!(
        cfait::model::parser::single_date_input_warnings_with_lex("g:2026-12-28", &jalali)
            .is_empty()
    );
    // The opt-out is explicit for '@'-prefixed input too, not incidental.
    assert!(
        cfait::model::parser::single_date_input_warnings_with_lex("@g:2026-12-28", &jalali)
            .is_empty()
    );
}

#[test]
fn markdown_buffer_guard() {
    // A buffer rendered under Jalali is refused once the active system is
    // Gregorian, and stripped of its marker either way.
    let tagged = calendar::tag_edit_buffer_with(
        "- [ ] Buy milk @1405-10-07".to_string(),
        CalendarSystem::Jalali,
    );
    assert!(calendar::check_markdown_buffer_with(&tagged, CalendarSystem::Jalali).is_ok());
    assert!(calendar::check_markdown_buffer_with(&tagged, CalendarSystem::Gregorian).is_err());
    let cleaned = calendar::check_markdown_buffer_with(&tagged, CalendarSystem::Jalali).unwrap();
    assert!(!cleaned.contains("cfait-calendar"));
    // Untagged buffers pass through byte-identical.
    let raw = "- [ ] Buy milk @2026-12-28\r\n";
    assert_eq!(
        calendar::check_markdown_buffer_with(raw, CalendarSystem::Jalali).unwrap(),
        raw
    );
    // Gregorian buffers are never tagged, so Gregorian users never see a
    // marker line in an editor.
    let greg = calendar::tag_edit_buffer_with(
        "- [ ] Buy milk @2026-12-28".to_string(),
        CalendarSystem::Gregorian,
    );
    assert_eq!(greg, "- [ ] Buy milk @2026-12-28");
    // The verify-only guard (used before partial parses) shares the
    // mismatch semantics.
    assert!(calendar::verify_markdown_buffer_with(&tagged, CalendarSystem::Jalali).is_ok());
    assert!(calendar::verify_markdown_buffer_with(&tagged, CalendarSystem::Gregorian).is_err());
    assert!(calendar::verify_markdown_buffer_with(&greg, CalendarSystem::Jalali).is_ok());
}

/// The only test in this file touching the process-global setting.
/// Restores the default afterwards so later tests are unaffected.
#[test]
fn global_setter_drives_parser_and_formatting() {
    calendar::set_calendar_system(CalendarSystem::Jalali);

    // The global lexicon picks the system up (setter rebuilds it).
    assert_eq!(
        cfait::model::parser::parse_smart_date("1405-10-07"),
        Some(all_day(2026, 12, 28))
    );
    // End to end: the smart input line applies a Jalali due date.
    let mut task = Task::new("Buy milk", &Default::default(), None);
    task.apply_smart_input("Buy milk @1405-10-07", &Default::default(), None);
    assert_eq!(task.due, Some(all_day(2026, 12, 28)));
    // And formats back out as Jalali.
    let due = task.due.unwrap();
    assert_eq!(due.format_smart(), "1405-10-07");
    // The tokenizer recognizes the Jalali date as a due-date token.
    let tokens = cfait::model::parser::tokenize_smart_input("Buy milk @1405-10-07", false);
    assert!(
        tokens
            .iter()
            .any(|t| t.kind == cfait::model::parser::SyntaxType::DueDate)
    );

    // Prefix override works through the global path too.
    assert_eq!(
        cfait::model::parser::parse_smart_date("g:2026-12-28"),
        Some(all_day(2026, 12, 28))
    );

    // Jump-to-date fields parse under the active system too.
    assert_eq!(
        cfait::model::parser::parse_single_date_input("1405-10-07"),
        Some(NaiveDate::from_ymd_opt(2026, 12, 28).unwrap())
    );
    assert_eq!(
        cfait::model::parser::parse_single_date_input("1404-01-01"),
        Some(NaiveDate::from_ymd_opt(2025, 3, 21).unwrap())
    );
    assert_eq!(
        cfait::model::parser::parse_single_date_input("g:2026-12-28"),
        Some(NaiveDate::from_ymd_opt(2026, 12, 28).unwrap())
    );

    // Journal entry matching is system-independent: daily-note summaries are
    // stored as the Gregorian date string (their synced identity), so the
    // entry is found for its date under any active system, and the displayed
    // title derives from the date rather than the stored summary.
    let ctx = std::sync::Arc::new(cfait::context::TestContext::new());
    let mut store = cfait::store::TaskStore::new(ctx);
    let date = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
    let mut entry = Task::new("", &Default::default(), None);
    entry.is_journal = true;
    entry.calendar_href = "cal1".to_string();
    entry.dtstart = Some(DateType::AllDay(date));
    entry.summary = calendar::format_ymd(date, CalendarSystem::Gregorian);
    assert_eq!(entry.summary, "2026-12-28");
    store.add_task(entry);
    // Active system is Jalali here: matching must still find the note.
    let found = store.get_journal_entry("cal1", date);
    assert!(found.is_some(), "daily note not matched under Jalali mode");
    assert_eq!(found.unwrap().summary, "2026-12-28");

    // Restore the default so later tests in this process are unaffected.
    calendar::set_calendar_system(CalendarSystem::Gregorian);
    assert_eq!(
        cfait::model::parser::parse_smart_date("2026-12-28"),
        Some(all_day(2026, 12, 28))
    );
}
