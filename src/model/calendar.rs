// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./src/model/calendar.rs
//! Calendar system support: display and input conversion only.
//!
//! Storage and CalDAV sync always stay Gregorian (iCalendar); this module
//! only converts how dates are shown and typed in the clients. Conversion
//! for non-Gregorian systems goes through ICU4X (`icu_calendar`), which
//! implements the Solar Hijri calendar with the same leap-year corrections
//! as ICU4C 77+ (the plain 33-year cycle gets 1403/1404 wrong).
//!
//! Invariant: the parser and the formatters (`format_smart`,
//! `format_display`) both read [`calendar_system`], so a date rendered into
//! an edit buffer always parses back to the same day under the same
//! setting. The edit-buffer guards below protect the window where the
//! setting changes between rendering and saving: non-Gregorian buffers
//! carry a marker line (Gregorian buffers stay clean — no marker already
//! means Gregorian), single-line inputs use the per-uid registry, and the
//! long-lived clients (GUI, Android) additionally close edit sessions at
//! the source when the setting changes.

use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};

use chrono::NaiveDate;
use icu_calendar::Date;
use icu_calendar::cal::{Buddhist, Persian, Roc};

use crate::config::CalendarSystem;

/// The active calendar system for this process, from the `calendar_system`
/// setting. Set once at client startup and on settings changes.
static ACTIVE_CALENDAR: LazyLock<RwLock<CalendarSystem>> =
    LazyLock::new(|| RwLock::new(CalendarSystem::Gregorian));

pub fn set_calendar_system(sys: CalendarSystem) {
    {
        if let Ok(mut guard) = ACTIVE_CALENDAR.write() {
            *guard = sys;
        }
    }
    // The guard is dropped before rebuilding: `rebuild_lexicon()` takes the
    // lexicon write lock and `ParserLexicon::build()` reads this static, so
    // holding it would deadlock. Same pattern as `set_configured_date_formats`.
    crate::model::parser::rebuild_lexicon();
}

pub fn calendar_system() -> CalendarSystem {
    ACTIVE_CALENDAR
        .read()
        .map(|g| *g)
        .unwrap_or(CalendarSystem::Gregorian)
}

/// Convert a Gregorian date to (year, month, day) in `sys`.
pub fn to_system(date: NaiveDate, sys: CalendarSystem) -> (i32, u32, u32) {
    use chrono::Datelike;
    if sys == CalendarSystem::Gregorian {
        return (date.year(), date.month(), date.day());
    }
    let Ok(iso) = Date::try_new_iso(date.year(), date.month() as u8, date.day() as u8) else {
        return (date.year(), date.month(), date.day());
    };
    match sys {
        CalendarSystem::Gregorian => unreachable!(),
        CalendarSystem::Jalali => {
            let d = iso.to_calendar(Persian);
            (
                d.year().extended_year(),
                d.month().ordinal as u32,
                d.day_of_month().0 as u32,
            )
        }
        CalendarSystem::Roc => {
            let d = iso.to_calendar(Roc);
            (
                d.year().extended_year(),
                d.month().ordinal as u32,
                d.day_of_month().0 as u32,
            )
        }
        CalendarSystem::Buddhist => {
            let d = iso.to_calendar(Buddhist);
            (
                d.year().extended_year(),
                d.month().ordinal as u32,
                d.day_of_month().0 as u32,
            )
        }
    }
}

/// Parse (year, month, day) in `sys` into a Gregorian date. Returns None
/// when the date doesn't exist in that system (e.g. Jalali month 13).
pub fn from_system(year: i32, month: u32, day: u32, sys: CalendarSystem) -> Option<NaiveDate> {
    if sys == CalendarSystem::Gregorian {
        return NaiveDate::from_ymd_opt(year, month, day);
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let iso = match sys {
        CalendarSystem::Gregorian => unreachable!(),
        CalendarSystem::Jalali => Date::try_new_persian(year, month as u8, day as u8)
            .ok()?
            .to_calendar(icu_calendar::Iso),
        CalendarSystem::Roc => Date::try_new_roc(year, month as u8, day as u8)
            .ok()?
            .to_calendar(icu_calendar::Iso),
        CalendarSystem::Buddhist => Date::try_new_buddhist(year, month as u8, day as u8)
            .ok()?
            .to_calendar(icu_calendar::Iso),
    };
    NaiveDate::from_ymd_opt(
        iso.year().extended_year(),
        iso.month().ordinal as u32,
        iso.day_of_month().0 as u32,
    )
}

/// Format a date as it appears in smart strings and displays under `sys`.
/// Gregorian keeps the canonical zero-padded `%Y-%m-%d`; other systems use
/// an unpadded year (ROC years are commonly 2-3 digits) with zero-padded
/// month and day. The parser accepts both padded and unpadded years in
/// non-Gregorian mode, so this always round-trips.
pub fn format_ymd(date: NaiveDate, sys: CalendarSystem) -> String {
    if sys == CalendarSystem::Gregorian {
        return date.format("%Y-%m-%d").to_string();
    }
    let (y, m, d) = to_system(date, sys);
    format!("{}-{:02}-{:02}", y, m, d)
}

/// Number of days in the given system month. Non-Gregorian months are
/// found by probing the largest valid day (all supported systems have
/// 28-31 day months).
pub fn days_in_month(sys: CalendarSystem, year: i32, month: u32) -> u32 {
    if sys == CalendarSystem::Gregorian {
        let Some(first) = NaiveDate::from_ymd_opt(year, month, 1) else {
            return 30;
        };
        let next = if month == 12 {
            NaiveDate::from_ymd_opt(year + 1, 1, 1)
        } else {
            NaiveDate::from_ymd_opt(year, month + 1, 1)
        };
        return next.map(|n| (n - first).num_days() as u32).unwrap_or(31);
    }
    (28..=31)
        .rev()
        .find(|d| from_system(year, month, *d, sys).is_some())
        .unwrap_or(28)
}

/// The system (year, month) containing `date`, plus the canonical date of
/// that system month's first day.
pub fn system_month_of(date: NaiveDate, sys: CalendarSystem) -> (i32, u32, NaiveDate) {
    let (y, m, _) = to_system(date, sys);
    let first = from_system(y, m, 1, sys).unwrap_or(date);
    (y, m, first)
}

/// The canonical first day of the system month `delta` months away from the
/// system month containing `date` (negative delta goes back).
pub fn shift_system_month(date: NaiveDate, sys: CalendarSystem, delta: i32) -> NaiveDate {
    let (y, m, _) = to_system(date, sys);
    let total = y * 12 + (m as i32 - 1) + delta;
    let ny = total.div_euclid(12);
    let nm = (total.rem_euclid(12) + 1) as u32;
    from_system(ny, nm, 1, sys).unwrap_or(date)
}

/// Grid column offset (0-6) of `date`'s weekday under the given week start.
/// Weekdays are calendar-agnostic: all supported systems share the 7-day
/// week, so this works on the canonical date directly.
pub fn week_start_offset(date: NaiveDate, first: crate::config::FirstDayOfWeek) -> usize {
    use chrono::Datelike;
    let wd = date.weekday().num_days_from_monday() as usize; // Mon=0 .. Sun=6
    (wd + 7 - week_header_rotation(first)) % 7
}

/// Rotation applied to a Monday-first weekday header list ([mo..su]) so it
/// starts on the configured first day of week.
pub fn week_header_rotation(first: crate::config::FirstDayOfWeek) -> usize {
    match first {
        crate::config::FirstDayOfWeek::Monday => 0,
        crate::config::FirstDayOfWeek::Saturday => 5,
        crate::config::FirstDayOfWeek::Sunday => 6,
    }
}

/// Parse a year-first numeric date (`Y-M-D` or `Y/M/D`) with a
/// variable-width year (1-6 digits) and 1-2 digit month/day. Used for
/// non-Gregorian input, where years aren't always 4 digits (ROC years are
/// commonly 2-3 digits). Returns None for anything else, so relative
/// tokens are unaffected.
pub fn parse_ymd(val: &str) -> Option<(i32, u32, u32)> {
    let sep = if val.contains('-') {
        '-'
    } else if val.contains('/') {
        '/'
    } else {
        return None;
    };
    let parts: Vec<&str> = val.split(sep).collect();
    if parts.len() != 3 {
        return None;
    }
    let (ys, ms, ds) = (parts[0], parts[1], parts[2]);
    if ys.is_empty() || ys.len() > 6 || !ys.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if ms.is_empty() || ms.len() > 2 || !ms.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if ds.is_empty() || ds.len() > 2 || !ds.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((ys.parse().ok()?, ms.parse().ok()?, ds.parse().ok()?))
}

/// The single-letter prefix code selecting a calendar system in date input
/// (e.g. `@j:1405-10-07` parses as Jalali regardless of the active setting).
pub fn prefix_code(sys: CalendarSystem) -> &'static str {
    match sys {
        CalendarSystem::Gregorian => "g",
        CalendarSystem::Jalali => "j",
        CalendarSystem::Roc => "r",
        CalendarSystem::Buddhist => "b",
    }
}

pub fn system_from_prefix(code: &str) -> Option<CalendarSystem> {
    match code.to_ascii_lowercase().as_str() {
        "g" => Some(CalendarSystem::Gregorian),
        "j" => Some(CalendarSystem::Jalali),
        "r" => Some(CalendarSystem::Roc),
        "b" => Some(CalendarSystem::Buddhist),
        _ => None,
    }
}

/// Plausible year range for a system's current era, used by the advisory
/// implausible-year input warning. The ranges are wide margins around the
/// current era (2026 CE / 1405 SH / 115 ROC / 2569 BE) so legitimate
/// past/future planning never trips them; a numeric year outside the range
/// almost always means a date typed out of another system's habit (e.g.
/// `@2026-12-28` in Jalali mode lands in Gregorian 2647). Advisory only —
/// parsing itself is unchanged. Note the Buddhist and Gregorian ranges
/// overlap in 4-digit years, so that pair cannot be distinguished by range
/// alone; the Buddhist range is narrowed to its own era's planning horizon.
pub fn year_plausible(year: i32, sys: CalendarSystem) -> bool {
    match sys {
        CalendarSystem::Gregorian => (1900..=2200).contains(&year),
        CalendarSystem::Jalali => (1200..=1600).contains(&year),
        CalendarSystem::Roc => (1..=300).contains(&year),
        CalendarSystem::Buddhist => (2400..=2700).contains(&year),
    }
}

/// Marker line appended to long-lived (multi-line) edit buffers rendered
/// under a non-Gregorian system, recording that system. Gregorian buffers
/// stay untagged: Gregorian is the storage format and the universal
/// default, so "no marker" already reads as Gregorian and Gregorian users
/// never see a marker line. Saves through `sync_tree_from_markdown` refuse
/// a tagged buffer whose marker doesn't match the active system, so a
/// setting changed mid-edit can never misparse dates. Untagged buffers
/// pass through and parse under the active system — correct for the
/// single-process clients (TUI/CLI), which fix the system at startup, and
/// for freshly typed text; the long-lived clients (GUI, Android) prevent
/// stale buffers at the source instead: the GUI closes edit sessions when
/// the calendar changes, and Android checks the inline-edit registry below
/// on every save. Single-line buffers (the smart input field) can't carry
/// a marker line; those use the inline-edit registry in all clients.
const EDIT_MARKER_PREFIX: &str = "<!-- cfait-calendar:";

pub fn edit_marker() -> String {
    edit_marker_with(calendar_system())
}

/// [`edit_marker`] with an explicit system (for tests).
pub fn edit_marker_with(sys: CalendarSystem) -> String {
    format!("{} {} -->", EDIT_MARKER_PREFIX, sys.name())
}

/// Append the calendar marker to an edit buffer.
pub fn tag_edit_buffer(buffer: String) -> String {
    tag_edit_buffer_with(buffer, calendar_system())
}

/// [`tag_edit_buffer`] with an explicit system (for tests).
/// The marker line is newline-terminated so text appended to the buffer
/// (e.g. by an external editor) lands on its own line and the marker stays
/// detectable. Gregorian buffers are returned unchanged.
pub fn tag_edit_buffer_with(buffer: String, sys: CalendarSystem) -> String {
    if sys == CalendarSystem::Gregorian {
        return buffer;
    }
    let marker = edit_marker_with(sys);
    if buffer.is_empty() {
        format!("{}\n", marker)
    } else {
        format!("{}\n{}\n", buffer, marker)
    }
}

/// Strip calendar marker lines from buffer text, returning the system the
/// marker recorded (if any) and the cleaned text.
pub fn extract_edit_marker(text: &str) -> (Option<CalendarSystem>, String) {
    let mut system = None;
    let mut kept: Vec<&str> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix(EDIT_MARKER_PREFIX)
            && let Some(name) = rest.trim_end().strip_suffix("-->")
            && let Ok(sys) = name.trim().parse::<CalendarSystem>()
        {
            system = Some(sys);
            continue;
        }
        kept.push(line);
    }
    (system, kept.join("\n"))
}

/// Check a markdown edit buffer against the active calendar system.
/// Returns the cleaned text (marker stripped) or an error message when the
/// buffer was rendered under a different system; the caller shows the
/// message and aborts the save. Untagged buffers pass through untouched
/// and parse under the active system (see the marker docs above for why
/// that is safe).
pub fn check_markdown_buffer(text: &str) -> Result<String, String> {
    check_markdown_buffer_with(text, calendar_system())
}

/// [`check_markdown_buffer`] with an explicit active system (for tests, so
/// they never mutate the process global).
pub fn check_markdown_buffer_with(text: &str, active: CalendarSystem) -> Result<String, String> {
    let (system, cleaned) = extract_edit_marker(text);
    match system {
        Some(sys) if sys != active => {
            Err(rust_i18n::t!("error_calendar_changed_mid_edit").to_string())
        }
        Some(_) => Ok(cleaned),
        // No marker: pass the text through untouched (line endings and
        // trailing newlines preserved) so pre-feature buffers behave exactly
        // as before.
        None => Ok(text.to_string()),
    }
}

/// Check a markdown edit buffer's marker against the active calendar
/// system without stripping anything. For callers that parse parts of the
/// buffer themselves before handing the remainder to
/// `sync_tree_from_markdown` (which re-checks and strips): the guard must
/// run before ANY parsing, not only before the tree sync.
pub fn verify_markdown_buffer(text: &str) -> Result<(), String> {
    verify_markdown_buffer_with(text, calendar_system())
}

/// [`verify_markdown_buffer`] with an explicit active system (for tests).
pub fn verify_markdown_buffer_with(text: &str, active: CalendarSystem) -> Result<(), String> {
    let (system, _) = extract_edit_marker(text);
    match system {
        Some(sys) if sys != active => {
            Err(rust_i18n::t!("error_calendar_changed_mid_edit").to_string())
        }
        _ => Ok(()),
    }
}

/// Single-line edit buffers (the smart input field) can't carry a marker
/// line, so clients record the rendering system here, keyed by task uid.
static INLINE_EDIT_CALENDARS: LazyLock<RwLock<HashMap<String, CalendarSystem>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

/// Record the system an inline edit buffer for `uid` was rendered under.
pub fn record_inline_edit(uid: &str) {
    record_inline_edit_with(uid, calendar_system());
}

/// [`record_inline_edit`] with an explicit system (for tests).
pub fn record_inline_edit_with(uid: &str, sys: CalendarSystem) {
    if let Ok(mut guard) = INLINE_EDIT_CALENDARS.write() {
        guard.insert(uid.to_string(), sys);
    }
}

pub fn clear_inline_edit(uid: &str) {
    if let Ok(mut guard) = INLINE_EDIT_CALENDARS.write() {
        guard.remove(uid);
    }
}

/// Err(message) when the inline buffer for `uid` was rendered under a
/// different system than the active one; the caller shows the message and
/// aborts the save.
pub fn check_inline_edit(uid: &str) -> Result<(), String> {
    check_inline_edit_with(uid, calendar_system())
}

/// [`check_inline_edit`] with an explicit active system (for tests).
pub fn check_inline_edit_with(uid: &str, active: CalendarSystem) -> Result<(), String> {
    let recorded = INLINE_EDIT_CALENDARS
        .read()
        .ok()
        .and_then(|g| g.get(uid).copied());
    match recorded {
        Some(sys) if sys != active => {
            Err(rust_i18n::t!("error_calendar_changed_mid_edit").to_string())
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn greg(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn jalali_round_trip_issue_example() {
        // The example from the feature request: 1405-10-07 Jalali is
        // 2026-12-28 Gregorian.
        let (y, m, d) = to_system(greg(2026, 12, 28), CalendarSystem::Jalali);
        assert_eq!((y, m, d), (1405, 10, 7));
        assert_eq!(
            from_system(1405, 10, 7, CalendarSystem::Jalali),
            Some(greg(2026, 12, 28))
        );
    }

    #[test]
    fn jalali_new_year_boundary() {
        // Nowruz: 1405-01-01 is 2026-03-21.
        let (y, m, d) = to_system(greg(2026, 3, 21), CalendarSystem::Jalali);
        assert_eq!((y, m, d), (1405, 1, 1));
        assert_eq!(
            from_system(1405, 1, 1, CalendarSystem::Jalali),
            Some(greg(2026, 3, 21))
        );
        // The day before is still 1404 Esfand.
        let (y, m, _d) = to_system(greg(2026, 3, 20), CalendarSystem::Jalali);
        assert_eq!((y, m), (1404, 12));
    }

    #[test]
    fn jalali_leap_year_1403() {
        // 1403 was a leap year on the ground (Esfand had 30 days); the plain
        // 33-year cycle gets this wrong, ICU4X's correction table does not.
        // 1404-01-01 is 2025-03-21, so 1403-12-30 is 2025-03-20.
        assert_eq!(
            from_system(1403, 12, 30, CalendarSystem::Jalali),
            Some(greg(2025, 3, 20))
        );
        assert_eq!(
            to_system(greg(2025, 3, 20), CalendarSystem::Jalali),
            (1403, 12, 30)
        );
    }

    #[test]
    fn jalali_rejects_invalid_dates() {
        assert_eq!(from_system(1405, 13, 1, CalendarSystem::Jalali), None);
        assert_eq!(from_system(1405, 0, 1, CalendarSystem::Jalali), None);
        // Esfand has 29 or 30 days; the 31st never exists.
        assert_eq!(from_system(1405, 12, 31, CalendarSystem::Jalali), None);
    }

    #[test]
    fn roc_and_buddhist_are_year_offsets() {
        assert_eq!(
            to_system(greg(2026, 12, 28), CalendarSystem::Roc),
            (115, 12, 28)
        );
        assert_eq!(
            from_system(115, 12, 28, CalendarSystem::Roc),
            Some(greg(2026, 12, 28))
        );
        assert_eq!(
            to_system(greg(2026, 12, 28), CalendarSystem::Buddhist),
            (2569, 12, 28)
        );
        assert_eq!(
            from_system(2569, 12, 28, CalendarSystem::Buddhist),
            Some(greg(2026, 12, 28))
        );
    }

    #[test]
    fn format_ymd_round_trips_through_parse_ymd() {
        for sys in [
            CalendarSystem::Gregorian,
            CalendarSystem::Jalali,
            CalendarSystem::Roc,
            CalendarSystem::Buddhist,
        ] {
            for date in [greg(2026, 12, 28), greg(2026, 3, 21), greg(2025, 3, 20)] {
                let s = format_ymd(date, sys);
                let (y, m, d) = parse_ymd(&s).expect("formatted date must parse");
                assert_eq!(
                    from_system(y, m, d, sys),
                    Some(date),
                    "system {:?} string {}",
                    sys,
                    s
                );
            }
        }
    }

    #[test]
    fn parse_ymd_accepts_variable_width_years() {
        assert_eq!(parse_ymd("115-12-28"), Some((115, 12, 28)));
        assert_eq!(parse_ymd("1405-10-07"), Some((1405, 10, 7)));
        assert_eq!(parse_ymd("1405/10/7"), Some((1405, 10, 7)));
        assert_eq!(parse_ymd("2026-12-28"), Some((2026, 12, 28)));
        assert_eq!(parse_ymd("today"), None);
        assert_eq!(parse_ymd("3d"), None);
        assert_eq!(parse_ymd("1405-10"), None);
        assert_eq!(parse_ymd("12:00"), None);
    }

    #[test]
    fn marker_round_trip() {
        let tagged = tag_edit_buffer_with(
            "- [ ] Buy milk @1405-10-07".to_string(),
            CalendarSystem::Jalali,
        );
        let (sys, cleaned) = extract_edit_marker(&tagged);
        assert_eq!(sys, Some(CalendarSystem::Jalali));
        assert_eq!(cleaned, "- [ ] Buy milk @1405-10-07");
        assert!(check_markdown_buffer_with(&tagged, CalendarSystem::Jalali).is_ok());
        assert!(check_markdown_buffer_with(&tagged, CalendarSystem::Gregorian).is_err());
        // Untagged buffers (pre-feature or foreign text) pass through.
        assert!(
            check_markdown_buffer_with("- [ ] Buy milk @2026-12-28", CalendarSystem::Jalali)
                .is_ok()
        );
        // Gregorian buffers stay clean: no marker is added, so Gregorian
        // users never see one in an editor.
        let greg = tag_edit_buffer_with(
            "- [ ] Buy milk @2026-12-28".to_string(),
            CalendarSystem::Gregorian,
        );
        assert_eq!(greg, "- [ ] Buy milk @2026-12-28");
        let (sys, _) = extract_edit_marker(&greg);
        assert_eq!(sys, None);
        // The verify-only guard shares the mismatch semantics and strips
        // nothing; untagged buffers always pass it.
        assert!(verify_markdown_buffer_with(&tagged, CalendarSystem::Jalali).is_ok());
        assert!(verify_markdown_buffer_with(&tagged, CalendarSystem::Gregorian).is_err());
        assert!(verify_markdown_buffer_with(&greg, CalendarSystem::Jalali).is_ok());
        assert!(verify_markdown_buffer_with(&greg, CalendarSystem::Gregorian).is_ok());
    }

    #[test]
    fn inline_edit_registry() {
        record_inline_edit_with("uid-1", CalendarSystem::Jalali);
        assert!(check_inline_edit_with("uid-1", CalendarSystem::Jalali).is_ok());
        assert!(check_inline_edit_with("uid-1", CalendarSystem::Roc).is_err());
        clear_inline_edit("uid-1");
        assert!(check_inline_edit_with("uid-1", CalendarSystem::Roc).is_ok());
    }

    #[test]
    fn prefix_codes() {
        assert_eq!(system_from_prefix("j"), Some(CalendarSystem::Jalali));
        assert_eq!(system_from_prefix("G"), Some(CalendarSystem::Gregorian));
        assert_eq!(system_from_prefix("x"), None);
        assert_eq!(prefix_code(CalendarSystem::Buddhist), "b");
    }

    #[test]
    fn year_plausibility_ranges() {
        use CalendarSystem::*;
        // Current-era dates never warn.
        assert!(year_plausible(2026, Gregorian));
        assert!(year_plausible(1405, Jalali));
        assert!(year_plausible(115, Roc));
        assert!(year_plausible(2569, Buddhist));
        // Cross-system habit dates warn.
        assert!(!year_plausible(2026, Jalali)); // Gregorian habit in Jalali mode
        assert!(!year_plausible(1405, Gregorian)); // the issue reporter's trap
        assert!(!year_plausible(2026, Roc));
        assert!(!year_plausible(115, Jalali));
        assert!(!year_plausible(2026, Buddhist)); // below the Buddhist horizon
        assert!(!year_plausible(2569, Gregorian));
        // Range edges.
        assert!(year_plausible(1900, Gregorian));
        assert!(!year_plausible(1899, Gregorian));
        assert!(year_plausible(2200, Gregorian));
        assert!(!year_plausible(2201, Gregorian));
        assert!(year_plausible(1200, Jalali));
        assert!(year_plausible(1600, Jalali));
        assert!(!year_plausible(1601, Jalali));
        assert!(year_plausible(1, Roc));
        assert!(!year_plausible(0, Roc));
        assert!(!year_plausible(301, Roc));
        assert!(year_plausible(2400, Buddhist));
        assert!(year_plausible(2700, Buddhist));
        assert!(!year_plausible(2701, Buddhist));
    }

    #[test]
    fn days_in_month_per_system() {
        use crate::config::CalendarSystem::*;
        // Gregorian.
        assert_eq!(days_in_month(Gregorian, 2026, 2), 28);
        assert_eq!(days_in_month(Gregorian, 2024, 2), 29);
        assert_eq!(days_in_month(Gregorian, 2026, 12), 31);
        // Jalali: months 1-6 have 31 days, 7-11 have 30, Esfand 29/30.
        assert_eq!(days_in_month(Jalali, 1405, 1), 31);
        assert_eq!(days_in_month(Jalali, 1405, 7), 30);
        assert_eq!(days_in_month(Jalali, 1405, 12), 29); // 1405 is not leap
        assert_eq!(days_in_month(Jalali, 1403, 12), 30); // 1403 is leap
        assert_eq!(days_in_month(Jalali, 1404, 12), 29); // 1404 is not leap
        // ROC/Buddhist share Gregorian month lengths.
        assert_eq!(days_in_month(Roc, 115, 2), 28);
        assert_eq!(days_in_month(Buddhist, 2569, 2), 28);
    }

    #[test]
    fn system_month_navigation() {
        use crate::config::CalendarSystem::*;
        let date = greg(2026, 12, 28);
        // Jalali: 2026-12-28 is in 1405-10; month start is 1405-10-01.
        let (y, m, first) = system_month_of(date, Jalali);
        assert_eq!((y, m), (1405, 10));
        assert_eq!(first, from_system(1405, 10, 1, Jalali).unwrap());
        // Next Jalali month (1405-11) starts 2026-12-22... verify via round trip.
        let next = shift_system_month(date, Jalali, 1);
        let (ny, nm, _) = to_system(next, Jalali);
        assert_eq!((ny, nm), (1405, 11));
        assert_eq!(to_system(next, Jalali).2, 1);
        // Prev month across the year boundary: 1405-01 minus 1 = 1404-12.
        let nowruz = greg(2026, 3, 21); // 1405-01-01
        let prev = shift_system_month(nowruz, Jalali, -1);
        let (py, pm, pd) = to_system(prev, Jalali);
        assert_eq!((py, pm, pd), (1404, 12, 1));
        // Gregorian navigation unchanged.
        let gnext = shift_system_month(date, Gregorian, 1);
        assert_eq!(gnext, greg(2027, 1, 1));
        let gprev = shift_system_month(date, Gregorian, -1);
        assert_eq!(gprev, greg(2026, 11, 1));
        // ROC: 115-12 plus one month = 116-01.
        let rnext = shift_system_month(date, Roc, 1);
        assert_eq!(to_system(rnext, Roc), (116, 1, 1));
    }

    #[test]
    fn week_start_offsets() {
        use crate::config::FirstDayOfWeek::*;
        // 2026-12-28 is a Monday.
        let monday = greg(2026, 12, 28);
        assert_eq!(week_start_offset(monday, Monday), 0);
        assert_eq!(week_start_offset(monday, Sunday), 1);
        assert_eq!(week_start_offset(monday, Saturday), 2);
        // 2026-12-27 is a Sunday.
        let sunday = greg(2026, 12, 27);
        assert_eq!(week_start_offset(sunday, Monday), 6);
        assert_eq!(week_start_offset(sunday, Sunday), 0);
        assert_eq!(week_start_offset(sunday, Saturday), 1);
        // 2026-12-26 is a Saturday.
        let saturday = greg(2026, 12, 26);
        assert_eq!(week_start_offset(saturday, Saturday), 0);
        assert_eq!(week_header_rotation(Monday), 0);
        assert_eq!(week_header_rotation(Saturday), 5);
        assert_eq!(week_header_rotation(Sunday), 6);
    }
}
