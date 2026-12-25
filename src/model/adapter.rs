// SPDX-License-Identifier: GPL-3.0-or-later
/*
File: cfait/src/model/adapter.rs

This file implements ICS <-> Task mapping for Cfait.
It primarily contains:
 - to_ics: convert Task -> VTODO/VJOURNAL ICS
 - from_ics: parse VTODO/VJOURNAL ICS -> Task
 - to_event_ics: produce companion VEVENT ICS for calendar integration
*/

use crate::model::item::{Alarm, AlarmTrigger, DateType, RawProperty, Task, TaskStatus};
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, TimeZone, Utc};
use icalendar::{Calendar, CalendarComponent, Component, Event, Todo, TodoStatus};
use std::str::FromStr;
use uuid::Uuid;

/// Convert a floating (local) datetime to UTC in the given timezone, handling
/// DST ambiguity and gaps the same way `safe_local_to_utc` does.
fn tz_naive_to_utc(ndt: NaiveDateTime, tz: chrono_tz::Tz) -> Option<DateTime<Utc>> {
    match ndt.and_local_timezone(tz) {
        chrono::LocalResult::Single(dt) | chrono::LocalResult::Ambiguous(dt, _) => {
            Some(dt.with_timezone(&Utc))
        }
        chrono::LocalResult::None => {
            // Time falls in a DST gap. Advance 1 hour (usually valid), then
            // subtract 1 hour in UTC. Same convention as safe_local_to_utc.
            let shifted = ndt + chrono::Duration::hours(1);
            match shifted.and_local_timezone(tz) {
                chrono::LocalResult::Single(dt2) | chrono::LocalResult::Ambiguous(dt2, _) => {
                    Some(dt2.with_timezone(&Utc) - chrono::Duration::hours(1))
                }
                chrono::LocalResult::None => None,
            }
        }
    }
}

/// Read the (case-insensitive, optionally quoted) TZID parameter of a property.
fn prop_tzid(prop: &icalendar::Property) -> Option<chrono_tz::Tz> {
    prop.params()
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("TZID"))
        .and_then(|(_, v)| chrono_tz::Tz::from_str(v.value().trim_matches('"')).ok())
}

/// Convert a floating datetime UNTIL in an RRULE to UTC using the DTSTART
/// timezone. Date-only and already-UTC UNTILs are left untouched.
fn fix_floating_until(rrule: &str, tz: Option<chrono_tz::Tz>) -> String {
    let Some(tz) = tz else {
        return rrule.to_string();
    };
    rrule
        .split(';')
        .map(|part| {
            if let Some(until_val) = part.strip_prefix("UNTIL=")
                && until_val.contains('T')
                && !until_val.ends_with('Z')
                && let Ok(ndt) = NaiveDateTime::parse_from_str(until_val, "%Y%m%dT%H%M%S")
                && let Some(utc) = tz_naive_to_utc(ndt, tz)
            {
                format!("UNTIL={}", utc.format("%Y%m%dT%H%M%SZ"))
            } else {
                part.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// List of property keys we explicitly handle when mapping to/from ICS.
const HANDLED_KEYS: &[&str] = &[
    "UID",
    "SUMMARY",
    "DESCRIPTION",
    "STATUS",
    "PRIORITY",
    "DUE",
    "DTSTART",
    "RRULE",
    "DURATION",
    "X-ESTIMATED-DURATION",
    "PERCENT-COMPLETE",
    "CATEGORIES",
    "RELATED-TO",
    "SEQUENCE",
    "PRODID",
    "VERSION",
    "CALSCALE",
    "RECURRENCE-ID",
    "LOCATION",
    "URL",
    "GEO",
    "X-CFAIT-CREATE-EVENT",
    "X-CFAIT-GOAL",
    "X-TIME-SPENT",
    "X-LAST-START",
    "X-CFAIT-SESSION",
    "EXDATE",
    "X-CFAIT-ESTIMATED-DURATION-MAX",
    "X-CFAIT-FUZZY-START",
    "X-CFAIT-FUZZY-DUE",
    "X-CFAIT-COLLAPSED",
    "X-CFAIT-PINNED",
    "X-CFAIT-KIND",
    "X-CFAIT-BLOCKED",
    "X-CFAIT-PERMANENT",
    "X-CFAIT-FLAT",
    "X-CFAIT-ARCHIVED",
    "X-CFAIT-MANUAL-SORT",
    "X-CFAIT-SORT-POSITION",
    "X-CFAIT-LOC-ALARM",
];

/// Return the description to serialize into ICS, re-injecting original `data:`
/// URI payloads for any `cfait-media://UUID` placeholders that survive in the
/// edited description. Placeholders that the user deleted are not re-injected.
///
/// Fails when a spilled payload cannot be read back: the save must abort
/// rather than serialize a stripped description over the server copy.
fn description_for_ics(task: &Task) -> Result<String, String> {
    if task.inline_media.is_empty() {
        return Ok(task.description.clone());
    }
    let marker = "cfait-media://";
    let mut out = String::new();
    let mut rest = task.description.as_str();
    while let Some(pos) = rest.find(marker) {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + marker.len()..];
        let end = after
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .unwrap_or(after.len());
        if end == 0 {
            out.push_str(marker);
            rest = after;
            continue;
        }
        let uuid = &after[..end];
        if let Some(payload) = task.inline_media.get(uuid) {
            match payload.payload_string() {
                Ok(s) => out.push_str(&s),
                Err(e) => {
                    return Err(format!(
                        "media payload {uuid} could not be read back ({e}); save aborted to avoid overwriting the server copy with a stripped description"
                    ));
                }
            }
        } else {
            out.push_str(marker);
            out.push_str(uuid);
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Insert `content` immediately before the last occurrence of `marker`
/// (e.g. `END:VTODO`) in a serialized ICS string. Returns a copy of the
/// input unchanged if the marker is missing.
fn insert_before(ics: &str, marker: &str, content: &str) -> String {
    match ics.rfind(marker) {
        Some(idx) => {
            let (start, end) = ics.split_at(idx);
            let mut buffer = String::with_capacity(ics.len() + content.len());
            buffer.push_str(start);
            buffer.push_str(content);
            buffer.push_str(end);
            buffer
        }
        None => ics.to_string(),
    }
}

/// Route a single RELATED-TO line into the parent/dependency/sibling
/// buckets. RELTYPE=DEPENDS-ON goes to dependencies, RELTYPE=SIBLING to
/// related_to, and the first untyped relation becomes the parent; later
/// untyped ones also go to related_to (the server may strip RELTYPE).
fn route_related_to(
    line: &str,
    line_upper: &str,
    parent_uid: &mut Option<String>,
    dependencies: &mut Vec<String>,
    related_to: &mut Vec<String>,
) {
    if !line_upper.starts_with("RELATED-TO") {
        return;
    }
    let Some((raw_key, val)) = line.split_once(':') else {
        return;
    };

    let mut is_dep = false;
    let mut is_sibling = false;
    for param in raw_key.split(';').skip(1) {
        let param_u = param.to_uppercase();
        if param_u.contains("RELTYPE") {
            if param_u.contains("DEPENDS-ON") {
                is_dep = true;
            } else if param_u.contains("SIBLING") {
                is_sibling = true;
            }
        }
    }

    let value = val.trim().to_string();
    if is_dep {
        if !dependencies.contains(&value) {
            dependencies.push(value);
        }
    } else if is_sibling {
        if !related_to.contains(&value) {
            related_to.push(value);
        }
    } else if parent_uid.is_none() {
        *parent_uid = Some(value);
    } else if !related_to.contains(&value) {
        related_to.push(value);
    }
}

pub struct IcsAdapter;

impl IcsAdapter {
    fn date_type_to_property(name: &str, dt: &DateType) -> icalendar::Property {
        match dt {
            DateType::AllDay(d) => {
                let d = if name == "DTEND" {
                    *d + chrono::Duration::days(1)
                } else {
                    *d
                };
                let mut p = icalendar::Property::new(name, d.format("%Y%m%d").to_string());
                p.add_parameter("VALUE", "DATE");
                p
            }
            DateType::Specific(t) => {
                icalendar::Property::new(name, t.format("%Y%m%dT%H%M%SZ").to_string())
            }
            DateType::Month(y, m) => {
                let d = if name == "DTEND" {
                    let next_m = if *m == 12 { 1 } else { *m + 1 };
                    let next_y = if *m == 12 { *y + 1 } else { *y };
                    NaiveDate::from_ymd_opt(next_y, next_m, 1).unwrap()
                } else if name == "DUE" {
                    let next_m = if *m == 12 { 1 } else { *m + 1 };
                    let next_y = if *m == 12 { *y + 1 } else { *y };
                    NaiveDate::from_ymd_opt(next_y, next_m, 1)
                        .unwrap()
                        .pred_opt()
                        .unwrap()
                } else {
                    NaiveDate::from_ymd_opt(*y, *m, 1).unwrap()
                };
                let mut p = icalendar::Property::new(name, d.format("%Y%m%d").to_string());
                p.add_parameter("VALUE", "DATE");
                p
            }
            DateType::Year(y) => {
                let d = if name == "DTEND" {
                    NaiveDate::from_ymd_opt(y + 1, 1, 1).unwrap()
                } else if name == "DUE" {
                    NaiveDate::from_ymd_opt(*y, 12, 31).unwrap()
                } else {
                    NaiveDate::from_ymd_opt(*y, 1, 1).unwrap()
                };
                let mut p = icalendar::Property::new(name, d.format("%Y%m%d").to_string());
                p.add_parameter("VALUE", "DATE");
                p
            }
        }
    }

    fn fix_rrule_until(rrule: &str, is_time: bool) -> String {
        let parts: Vec<&str> = rrule.split(';').collect();
        let mut new_parts = Vec::new();
        for part in parts {
            if let Some(until_val) = part.strip_prefix("UNTIL=") {
                if is_time {
                    if until_val.len() == 8 && !until_val.contains('T') {
                        new_parts.push(format!("UNTIL={}T235959Z", until_val));
                    } else if until_val.contains('T') && !until_val.ends_with('Z') {
                        new_parts.push(format!("UNTIL={}Z", until_val));
                    } else {
                        new_parts.push(part.to_string());
                    }
                } else {
                    if let Some(t_idx) = until_val.find('T') {
                        new_parts.push(format!("UNTIL={}", &until_val[..t_idx]));
                    } else {
                        new_parts.push(part.to_string());
                    }
                }
            } else {
                new_parts.push(part.to_string());
            }
        }
        new_parts.join(";")
    }

    pub fn to_ics(task: &Task) -> Result<String, String> {
        let desc = description_for_ics(task)?;
        if task.is_journal {
            let mut buffer = String::new();
            buffer.push_str("BEGIN:VCALENDAR\r\n");
            buffer.push_str("VERSION:2.0\r\n");
            buffer.push_str("PRODID:-//Cfait//Cfait//EN\r\n");
            buffer.push_str("BEGIN:VJOURNAL\r\n");

            let mut append_folded = |prop: &str| {
                let mut byte_count = 0;
                for c in prop.chars() {
                    let len = c.len_utf8();
                    if byte_count + len > 75 && byte_count > 0 {
                        buffer.push_str("\r\n ");
                        byte_count = 1;
                    }
                    buffer.push(c);
                    byte_count += len;
                }
                buffer.push_str("\r\n");
            };

            let escaped_uid = task
                .uid
                .replace('\\', "\\\\")
                .replace(',', "\\,")
                .replace(';', "\\;");
            append_folded(&format!("UID:{}", escaped_uid));

            let escaped_summary = task
                .summary
                .replace('\\', "\\\\")
                .replace(',', "\\,")
                .replace(';', "\\;")
                .replace('\n', "\\n");
            append_folded(&format!("SUMMARY:{}", escaped_summary));

            let escaped_desc = desc
                .replace('\\', "\\\\")
                .replace(',', "\\,")
                .replace(';', "\\;")
                .replace('\n', "\\n");
            append_folded(&format!("DESCRIPTION:{}", escaped_desc));

            append_folded(&format!("SEQUENCE:{}", task.sequence));
            append_folded(&format!("DTSTAMP:{}", Utc::now().format("%Y%m%dT%H%M%SZ")));

            if let Some(DateType::AllDay(d)) = &task.dtstart {
                append_folded(&format!("DTSTART;VALUE=DATE:{}", d.format("%Y%m%d")));
            } else if let Some(DateType::Specific(dt)) = &task.dtstart {
                append_folded(&format!("DTSTART:{}", dt.format("%Y%m%dT%H%M%SZ")));
            }

            if !task.categories.is_empty() {
                let escaped_cats: Vec<String> = task
                    .categories
                    .iter()
                    .map(|c: &String| {
                        c.replace('\\', "\\\\")
                            .replace(',', "\\,")
                            .replace(';', "\\;")
                    })
                    .collect();
                append_folded(&format!("CATEGORIES:{}", escaped_cats.join(",")));
            }

            if let Some(p_uid) = &task.parent_uid {
                append_folded(&format!("RELATED-TO;RELTYPE=PARENT:{}", p_uid));
            }
            for dep in &task.dependencies {
                append_folded(&format!("RELATED-TO;RELTYPE=DEPENDS-ON:{}", dep));
            }
            for rel in &task.related_to {
                append_folded(&format!("RELATED-TO;RELTYPE=SIBLING:{}", rel));
            }
            if !task.locations.is_empty() {
                let escaped_locations = task
                    .locations
                    .iter()
                    .map(|l: &String| {
                        l.replace('\\', "\\\\")
                            .replace(',', "\\,")
                            .replace(';', "\\;")
                            .replace('\n', "\\n")
                    })
                    .collect::<Vec<String>>()
                    .join(" | ");
                append_folded(&format!("LOCATION:{}", escaped_locations));
            }
            if let Some(u) = &task.url {
                append_folded(&format!("URL:{}", u));
            }
            if let Some(g) = &task.geo {
                append_folded(&format!("GEO:{}", g.replace(',', ";")));
            }

            if task.collapsed {
                append_folded("X-CFAIT-COLLAPSED:TRUE");
            }
            if task.pinned {
                append_folded("X-CFAIT-PINNED:TRUE");
            }
            if task.is_note && !task.is_journal {
                append_folded("X-CFAIT-KIND:NOTE");
            }
            if task.archived {
                append_folded("X-CFAIT-ARCHIVED:TRUE");
            }
            if task.manual_sort {
                append_folded("X-CFAIT-MANUAL-SORT:TRUE");
            }
            if !task.sort_position.is_empty() {
                append_folded(&format!("X-CFAIT-SORT-POSITION:{}", task.sort_position));
            }

            buffer.push_str("END:VJOURNAL\r\n");
            buffer.push_str("END:VCALENDAR\r\n");
            return Ok(buffer);
        }

        if task.is_event {
            // Fallback carrier for settings when the server does not support
            // custom WebDAV properties: a CANCELLED event anchored at the Unix
            // epoch. Most clients filter past events by time range, so it is
            // effectively invisible.
            let mut event = Event::new();
            event.add_property("UID", &task.uid);
            event.summary(&task.summary);
            if !desc.is_empty() {
                event.description(&desc);
            }
            event.timestamp(Utc::now());
            event.add_property("SEQUENCE", task.sequence.to_string());
            event.add_property("STATUS", "CANCELLED");
            event.add_property("DTSTART", "19700101T000000Z");
            event.add_property("DTEND", "19700101T000001Z");
            if !task.categories.is_empty() {
                event.add_property("CATEGORIES", task.categories.join(","));
            }
            let mut calendar = Calendar::new();
            calendar.push(event);
            return Ok(calendar.to_string());
        }

        let mut todo = Todo::new();
        todo.add_property("UID", &task.uid);
        todo.summary(&task.summary);
        if !desc.is_empty() {
            todo.description(&desc);
        }
        todo.timestamp(Utc::now());
        todo.add_property("SEQUENCE", task.sequence.to_string());

        if !task.locations.is_empty() {
            todo.add_property("LOCATION", task.locations.join(" | "));
        }
        if let Some(u) = &task.url {
            todo.add_property("URL", u);
        }
        if let Some(g) = &task.geo {
            let geo_val: String = g.replace(',', ";");
            todo.add_property("GEO", &geo_val);
        }

        match task.status {
            TaskStatus::NeedsAction => todo.status(TodoStatus::NeedsAction),
            TaskStatus::InProcess => todo.status(TodoStatus::InProcess),
            TaskStatus::Completed => todo.status(TodoStatus::Completed),
            TaskStatus::Cancelled => todo.status(TodoStatus::Cancelled),
        };
        if let Some(pc) = task.percent_complete {
            todo.percent_complete(pc);
        }

        // --- STRICT RFC 5545 COMPLIANCE FOR DATES ---
        let mut emit_dtstart = task.dtstart.clone();
        let mut emit_due = task.due.clone();

        if let (Some(start), Some(due)) = (&emit_dtstart, &emit_due) {
            let start_is_time = matches!(start, DateType::Specific(_));
            let due_is_time = matches!(due, DateType::Specific(_));

            if start_is_time != due_is_time {
                let midnight = chrono::NaiveTime::from_hms_opt(0, 0, 0).unwrap();
                if !start_is_time {
                    emit_dtstart =
                        Some(DateType::Specific(start.to_utc_with_default_time(midnight)));
                }
                if !due_is_time {
                    emit_due = Some(DateType::Specific(due.to_utc_with_default_time(midnight)));
                }
            }
        }

        // RFC 5545 3.6.1.1/3.8.5.3: DTSTART is REQUIRED for VTODO and is
        // the anchor of any RRULE. Items created before the parser fix (or
        // imported from elsewhere) may carry a recurrence without a start;
        // anchor it to the due date so strict parsers accept the item.
        // The synthetic anchor is marked X-CFAIT-ANCHORED-START (unless the
        // task already carries the marker) so that, once re-parsed, the item
        // is still not treated as having an explicit future start.
        if task.rrule.is_some() && emit_dtstart.is_none() {
            emit_dtstart = emit_due
                .clone()
                .or_else(|| Some(DateType::AllDay(chrono::Local::now().date_naive())));
            if !task
                .unmapped_properties
                .iter()
                .any(|p| p.key == "X-CFAIT-ANCHORED-START")
            {
                todo.add_property("X-CFAIT-ANCHORED-START", "TRUE");
            }
        }

        let dtstart_is_time = emit_dtstart
            .as_ref()
            .map(|d| matches!(d, DateType::Specific(_)))
            .or_else(|| {
                emit_due
                    .as_ref()
                    .map(|d| matches!(d, DateType::Specific(_)))
            })
            .unwrap_or(false);

        let default_utc_time = if let Some(DateType::Specific(dt)) = &emit_dtstart {
            dt.time()
        } else if let Some(DateType::Specific(dt)) = &emit_due {
            dt.time()
        } else {
            chrono::NaiveTime::from_hms_opt(0, 0, 0).unwrap()
        };

        if let Some(dt) = &emit_dtstart {
            todo.append_property(Self::date_type_to_property("DTSTART", dt));
            match dt {
                DateType::Month(y, m) => {
                    todo.add_property("X-CFAIT-FUZZY-START", format!("{:04}-{:02}", y, m));
                }
                DateType::Year(y) => {
                    todo.add_property("X-CFAIT-FUZZY-START", format!("{:04}", y));
                }
                _ => {}
            }
        }

        if let Some(dt) = &emit_due {
            todo.append_property(Self::date_type_to_property("DUE", dt));
            match dt {
                DateType::Month(y, m) => {
                    todo.add_property("X-CFAIT-FUZZY-DUE", format!("{:04}-{:02}", y, m));
                }
                DateType::Year(y) => {
                    todo.add_property("X-CFAIT-FUZZY-DUE", format!("{:04}", y));
                }
                _ => {}
            }
        }

        if let Some(mins) = task.estimated_duration {
            let is_all_day_start = emit_dtstart
                .as_ref()
                .map(|dt| matches!(dt, DateType::AllDay(_)))
                .unwrap_or(false);

            if emit_due.is_some() || is_all_day_start {
                todo.add_property("X-ESTIMATED-DURATION", format!("PT{}M", mins));
            } else {
                todo.add_property("DURATION", format!("PT{}M", mins));
            }
        }

        // Written independently: a max without a min must survive a round trip
        if let Some(max) = task.estimated_duration_max {
            todo.add_property("X-CFAIT-ESTIMATED-DURATION-MAX", format!("PT{}M", max));
        }

        if task.priority > 0 {
            let prio = if task.priority > 9 { 9 } else { task.priority };
            todo.priority(prio.into());
        }
        if let Some(rrule) = &task.rrule {
            let fixed_rrule = Self::fix_rrule_until(rrule, dtstart_is_time);
            todo.add_property("RRULE", &fixed_rrule);
        }

        for ex in &task.exdates {
            let is_time = matches!(ex, DateType::Specific(_));
            if dtstart_is_time && !is_time {
                let date = ex.to_date_naive();
                let dt = Utc.from_utc_datetime(&date.and_time(default_utc_time));
                todo.append_multi_property(icalendar::Property::new(
                    "EXDATE",
                    dt.format("%Y%m%dT%H%M%SZ").to_string(),
                ));
            } else if !dtstart_is_time && is_time {
                let date = ex.to_date_naive();
                let mut p = icalendar::Property::new("EXDATE", date.format("%Y%m%d").to_string());
                p.add_parameter("VALUE", "DATE");
                todo.append_multi_property(p);
            } else {
                match ex {
                    DateType::AllDay(d) => {
                        let mut p =
                            icalendar::Property::new("EXDATE", d.format("%Y%m%d").to_string());
                        p.add_parameter("VALUE", "DATE");
                        todo.append_multi_property(p);
                    }
                    DateType::Specific(dt) => {
                        todo.append_multi_property(icalendar::Property::new(
                            "EXDATE",
                            dt.format("%Y%m%dT%H%M%SZ").to_string(),
                        ));
                    }
                    DateType::Month(y, m) => {
                        let d = NaiveDate::from_ymd_opt(*y, *m, 1).unwrap();
                        let mut p =
                            icalendar::Property::new("EXDATE", d.format("%Y%m%d").to_string());
                        p.add_parameter("VALUE", "DATE");
                        todo.append_multi_property(p);
                    }
                    DateType::Year(y) => {
                        let d = NaiveDate::from_ymd_opt(*y, 1, 1).unwrap();
                        let mut p =
                            icalendar::Property::new("EXDATE", d.format("%Y%m%d").to_string());
                        p.add_parameter("VALUE", "DATE");
                        todo.append_multi_property(p);
                    }
                }
            }
        }

        if let Some(p_uid) = &task.parent_uid {
            let p_uid_str: String = p_uid.as_str().into();
            let mut prop = icalendar::Property::new("RELATED-TO", &p_uid_str);
            prop.add_parameter("RELTYPE", "PARENT");
            todo.append_multi_property(prop);
        }
        for dep_uid in &task.dependencies {
            let mut prop = icalendar::Property::new("RELATED-TO", dep_uid);
            prop.add_parameter("RELTYPE", "DEPENDS-ON");
            todo.append_multi_property(prop);
        }
        for related_uid in &task.related_to {
            let mut prop = icalendar::Property::new("RELATED-TO", related_uid);
            prop.add_parameter("RELTYPE", "SIBLING");
            todo.append_multi_property(prop);
        }

        if let Some(create_event) = task.create_event {
            todo.add_property(
                "X-CFAIT-CREATE-EVENT",
                if create_event { "TRUE" } else { "FALSE" },
            );
        }

        if task.collapsed {
            todo.add_property("X-CFAIT-COLLAPSED", "TRUE");
        }
        if task.pinned {
            todo.add_property("X-CFAIT-PINNED", "TRUE");
        }
        if task.is_note && !task.is_journal {
            todo.add_property("X-CFAIT-KIND", "NOTE");
        }
        if task.manual_block {
            todo.add_property("X-CFAIT-BLOCKED", "TRUE");
        }
        if task.permanent {
            todo.add_property("X-CFAIT-PERMANENT", "TRUE");
        }
        if task.flat {
            todo.add_property("X-CFAIT-FLAT", "TRUE");
        }
        if task.archived {
            todo.add_property("X-CFAIT-ARCHIVED", "TRUE");
        }
        if task.manual_sort {
            todo.add_property("X-CFAIT-MANUAL-SORT", "TRUE");
        }
        if !task.sort_position.is_empty() {
            todo.add_property("X-CFAIT-SORT-POSITION", task.sort_position.as_str());
        }

        if let Some(goal) = &task.goal {
            let type_str = if goal.goal_type == crate::config::GoalType::Duration {
                "duration"
            } else {
                "count"
            };
            let unit_str = match goal.interval.unit {
                crate::config::IntervalUnit::Days => "d",
                crate::config::IntervalUnit::Weeks => "w",
                crate::config::IntervalUnit::Months => "m",
                crate::config::IntervalUnit::Years => "y",
            };
            todo.add_property(
                "X-CFAIT-GOAL",
                format!(
                    "{}:{}/{}{}",
                    type_str, goal.target, goal.interval.amount, unit_str
                ),
            );
        }

        // Emit time-tracking properties (if present)
        if task.time_spent_seconds > 0 {
            todo.add_property("X-TIME-SPENT", task.time_spent_seconds.to_string());
        }
        if let Some(ts) = task.last_started_at {
            todo.add_property("X-LAST-START", ts.to_string());
        }

        for raw in &task.unmapped_properties {
            if raw.key == "DTSTAMP" {
                continue;
            }
            let mut prop = icalendar::Property::new(&raw.key, &raw.value);
            for (k, v) in &raw.params {
                prop.add_parameter(k, v);
            }
            todo.append_property(prop);
        }

        let mut calendar = Calendar::new();
        calendar.push(todo);
        let mut ics = calendar.to_string();

        // Safely serialize work sessions to the server
        if !task.sessions.is_empty() {
            let mut session_lines = String::new();
            for session in &task.sessions {
                session_lines.push_str(&format!(
                    "X-CFAIT-SESSION:{}/{}\r\n",
                    session.start, session.end
                ));
            }
            ics = insert_before(&ics, "END:VTODO", &session_lines);
        }

        if !task.categories.is_empty() {
            let escaped_cats: Vec<String> = task
                .categories
                .iter()
                .map(|c: &String| {
                    c.replace('\\', "\\\\")
                        .replace(',', "\\,")
                        .replace(';', "\\;")
                        .replace('\n', "\\n")
                        .replace('\r', "")
                })
                .collect();
            let cat_line = format!("CATEGORIES:{}\r\n", escaped_cats.join(","));
            ics = insert_before(&ics, "END:VTODO", &cat_line);
        }

        if !task.alarms.is_empty() {
            let mut alarm_lines = String::new();
            let mut loc_alarm_lines = String::new();

            for alarm in &task.alarms {
                // Location reminders have no RFC 5545 VALARM trigger; they are
                // stored as X-CFAIT-LOC-ALARM properties on the VTODO instead,
                // so third-party clients never misfire them.
                if matches!(alarm.trigger, AlarmTrigger::Location { .. }) {
                    if let Ok(json) = serde_json::to_string(alarm) {
                        let escaped = json
                            .replace('\\', "\\\\")
                            .replace(',', "\\,")
                            .replace(';', "\\;")
                            .replace('\n', "\\n")
                            .replace('\r', "");
                        loc_alarm_lines.push_str(&format!("X-CFAIT-LOC-ALARM:{}\r\n", escaped));
                    }
                    continue;
                }
                alarm_lines.push_str("BEGIN:VALARM\r\n");

                let safe_uid = alarm.uid.replace(['\n', '\r'], "");
                alarm_lines.push_str(&format!("UID:{}\r\n", safe_uid));

                let safe_action = alarm.action.replace(['\n', '\r'], "");
                alarm_lines.push_str(&format!("ACTION:{}\r\n", safe_action));

                if let Some(desc) = &alarm.description {
                    let safe_desc = desc
                        .replace('\\', "\\\\")
                        .replace(',', "\\,")
                        .replace(';', "\\;")
                        .replace('\n', "\\n")
                        .replace('\r', "");
                    alarm_lines.push_str(&format!("DESCRIPTION:{}\r\n", safe_desc));
                } else {
                    alarm_lines.push_str("DESCRIPTION:Reminder\r\n");
                }

                match alarm.trigger {
                    AlarmTrigger::Relative(mins) => {
                        let sign = if mins < 0 { "-" } else { "" };
                        alarm_lines.push_str(&format!("TRIGGER:{}PT{}M\r\n", sign, mins.abs()));
                    }
                    AlarmTrigger::Absolute(dt) => {
                        alarm_lines.push_str(&format!(
                            "TRIGGER;VALUE=DATE-TIME:{}\r\n",
                            dt.format("%Y%m%dT%H%M%SZ")
                        ));
                    }
                    // Handled above as X-CFAIT-LOC-ALARM; never emitted as VALARM.
                    AlarmTrigger::Location { .. } => {}
                }

                if let Some(ack) = alarm.acknowledged {
                    let ack_str: String = ack.format("%Y%m%dT%H%M%SZ").to_string();
                    alarm_lines.push_str(&format!("ACKNOWLEDGED:{}\r\n", ack_str));
                }

                if let Some(rel) = &alarm.related_to_uid {
                    let safe_rel = rel.replace(['\n', '\r'], "");
                    if let Some(rtype) = &alarm.relation_type {
                        let safe_rtype = rtype.replace(['\n', '\r'], "");
                        alarm_lines.push_str(&format!(
                            "RELATED-TO;RELTYPE={}:{}\r\n",
                            safe_rtype, safe_rel
                        ));
                    } else {
                        alarm_lines.push_str(&format!("RELATED-TO:{}\r\n", safe_rel));
                    }
                }

                alarm_lines.push_str("END:VALARM\r\n");
            }
            ics = insert_before(&ics, "END:VTODO", &alarm_lines);
            if !loc_alarm_lines.is_empty() {
                ics = insert_before(&ics, "END:VTODO", &loc_alarm_lines);
            }
        }

        if !task.raw_components.is_empty() {
            let mut extra = String::new();
            for raw in &task.raw_components {
                extra.push_str(raw);
                if !raw.ends_with('\n') {
                    extra.push_str("\r\n");
                }
            }
            ics = insert_before(&ics, "END:VCALENDAR", &extra);
        }

        Ok(ics)
    }

    pub fn from_ics(
        raw_ics: &str,
        etag: String,
        href: String,
        calendar_href: String,
    ) -> Result<Task, String> {
        // Helper to extract a property value from a raw component string.
        // Property names are case-insensitive per RFC 5545.
        fn extract_prop(raw: &str, prop_name: &str) -> Option<String> {
            let name = prop_name.to_ascii_uppercase();
            for line in raw.lines() {
                let upper = line.to_ascii_uppercase();
                if let Some(rest) = upper.strip_prefix(&name) {
                    // Handle both "PROP:value" and "PROP;PARAM=val:value" formats
                    // Make sure it's followed by either : or ; to avoid partial matches
                    if rest.starts_with(':') || rest.starts_with(';') {
                        return Some(
                            line.find(':')
                                .map(|idx| line[idx + 1..].to_string())
                                .unwrap_or_default(),
                        );
                    }
                }
            }
            None
        }

        let calendar: Calendar = raw_ics.parse().map_err(|e| format!("Parse: {}", e))?;

        let unescape_ics = |s: &str| -> String {
            let mut out = String::with_capacity(s.len());
            let mut chars = s.chars();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    match chars.next() {
                        Some('n') | Some('N') => out.push('\n'),
                        Some(',') => out.push(','),
                        Some(';') => out.push(';'),
                        Some('\\') => out.push('\\'),
                        Some(other) => {
                            out.push('\\');
                            out.push(other);
                        }
                        None => out.push('\\'),
                    }
                } else {
                    out.push(c);
                }
            }
            out
        };

        let split_ics_list = |s: &str| -> Vec<String> {
            let mut items = Vec::new();
            let mut current = String::new();
            let mut chars = s.chars();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    if let Some(next) = chars.next() {
                        if next == 'n' || next == 'N' {
                            current.push('\n');
                        } else if next == ',' {
                            current.push(',');
                        } else if next == ';' {
                            current.push(';');
                        } else if next == '\\' {
                            current.push('\\');
                        } else {
                            current.push('\\');
                            current.push(next);
                        }
                    } else {
                        current.push('\\');
                    }
                } else if c == ',' {
                    items.push(current.trim().to_string());
                    current.clear();
                } else {
                    current.push(c);
                }
            }
            if !current.trim().is_empty() {
                items.push(current.trim().to_string());
            }
            items
        };

        let mut master_todo: Option<&Todo> = None;
        let mut master_journal_raw: Option<String> = None;
        let mut master_event: Option<&Event> = None;
        let mut raw_components: Vec<String> = Vec::new();

        for component in &calendar.components {
            match component {
                CalendarComponent::Todo(t) => {
                    if t.properties()
                        .keys()
                        .any(|k| k.eq_ignore_ascii_case("RECURRENCE-ID"))
                    {
                        raw_components.push(t.to_string());
                    } else if master_todo.is_none() && master_journal_raw.is_none() {
                        master_todo = Some(t);
                    } else {
                        raw_components.push(t.to_string());
                    }
                }
                CalendarComponent::Event(e) => {
                    // The settings fallback carrier is a VEVENT with a fixed
                    // UID; recognize it so it can be parsed as a Task.
                    let is_settings_event = e
                        .properties()
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("UID"))
                        .map(|(_, p)| p.value().eq_ignore_ascii_case(crate::config::SETTINGS_UID))
                        .unwrap_or(false);
                    if is_settings_event && master_event.is_none() {
                        master_event = Some(e);
                    } else {
                        raw_components.push(e.to_string());
                    }
                }
                CalendarComponent::Venue(v) => raw_components.push(v.to_string()),
                CalendarComponent::Other(o) => {
                    let comp_str = o.to_string();
                    if comp_str.contains("BEGIN:VJOURNAL") {
                        if master_todo.is_none() && master_journal_raw.is_none() {
                            master_journal_raw = Some(comp_str);
                        } else {
                            raw_components.push(comp_str);
                        }
                    } else {
                        raw_components.push(comp_str);
                    }
                }
                _ => {}
            }
        }

        if let Some(journal_raw) = master_journal_raw {
            let unfolded = icalendar::parser::unfold(&journal_raw);

            let uid = extract_prop(&unfolded, "UID").unwrap_or_default();
            let summary = extract_prop(&unfolded, "SUMMARY")
                .map(|s| unescape_ics(&s))
                .unwrap_or_default();
            let description = extract_prop(&unfolded, "DESCRIPTION")
                .map(|s| unescape_ics(&s))
                .unwrap_or_default();
            let (description, inline_media) = {
                let mut media = std::collections::HashMap::new();
                let stripped = crate::model::parser::strip_data_uris(&description, &mut media);
                (stripped, media)
            };
            let sequence = extract_prop(&unfolded, "SEQUENCE")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);

            let dtstart = if let Some(dtstart_str) = extract_prop(&unfolded, "DTSTART") {
                let clean_value = dtstart_str
                    .split_once(':')
                    .map(|x| x.1)
                    .unwrap_or(dtstart_str.trim());
                if clean_value.len() == 8 || clean_value.starts_with("VALUE=DATE:") {
                    let date_val = clean_value.trim_start_matches("VALUE=DATE:");
                    NaiveDate::parse_from_str(date_val, "%Y%m%d")
                        .ok()
                        .map(DateType::AllDay)
                } else if clean_value.ends_with('Z') {
                    NaiveDateTime::parse_from_str(clean_value, "%Y%m%dT%H%M%SZ")
                        .ok()
                        .map(|d| DateType::Specific(Utc.from_utc_datetime(&d)))
                } else {
                    // Floating datetime: interpret in the device local zone,
                    // same as the VTODO path
                    NaiveDateTime::parse_from_str(clean_value, "%Y%m%dT%H%M%S")
                        .ok()
                        .map(|d| {
                            DateType::Specific(crate::model::item::safe_local_to_utc(
                                d.date(),
                                d.time(),
                            ))
                        })
                }
            } else {
                None
            };

            let categories = if let Some(cats_str) = extract_prop(&unfolded, "CATEGORIES") {
                split_ics_list(&cats_str)
            } else {
                Vec::new()
            };

            let mut parent_uid = None;
            let mut dependencies = Vec::new();
            let mut related_to = Vec::new();

            for line in unfolded.lines() {
                let line_upper = line.to_uppercase();
                route_related_to(
                    line,
                    &line_upper,
                    &mut parent_uid,
                    &mut dependencies,
                    &mut related_to,
                );
            }

            let locations = extract_prop(&unfolded, "LOCATION")
                .map(|s| {
                    unescape_ics(&s)
                        .split('|')
                        .map(|l| l.trim().to_string())
                        .filter(|l| !l.is_empty())
                        .collect::<Vec<String>>()
                })
                .unwrap_or_default();

            // URL is a URI type: it is never escaped in ICS, so use it as-is.
            let url = extract_prop(&unfolded, "URL").map(|s| {
                if !s.is_empty() && !s.contains("://") && !s.starts_with("mailto:") {
                    format!("https://{}", s)
                } else {
                    s
                }
            });

            let geo = extract_prop(&unfolded, "GEO").map(|s| s.replace(';', ","));

            let collapsed = extract_prop(&unfolded, "X-CFAIT-COLLAPSED")
                .map(|v| v.trim().to_uppercase() == "TRUE")
                .unwrap_or(false);
            let pinned = extract_prop(&unfolded, "X-CFAIT-PINNED")
                .map(|v| v.trim().to_uppercase() == "TRUE")
                .unwrap_or(false);
            let archived = extract_prop(&unfolded, "X-CFAIT-ARCHIVED")
                .map(|v| v.trim().to_uppercase() == "TRUE")
                .unwrap_or(false);
            let manual_sort = extract_prop(&unfolded, "X-CFAIT-MANUAL-SORT")
                .map(|v| v.trim().to_uppercase() == "TRUE")
                .unwrap_or(false);
            let sort_position = extract_prop(&unfolded, "X-CFAIT-SORT-POSITION")
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .unwrap_or_default();

            return Ok(Task {
                uid,
                summary,
                description,
                status: TaskStatus::NeedsAction,
                estimated_duration: None,
                estimated_duration_max: None,
                due: None,
                dtstart,
                alarms: Vec::new(),
                exdates: Vec::new(),
                priority: 0,
                percent_complete: None,
                parent_uid,
                dependencies,
                related_to,
                etag,
                href,
                calendar_href,
                categories,
                depth: 0,
                rrule: None,
                locations,
                url,
                geo,
                collapsed,
                pinned,
                is_note: false, // journals are never notes, even if a stray X-CFAIT-KIND:NOTE is present
                manual_block: false,
                permanent: false,
                is_journal: true,
                flat: false,
                archived,
                is_event: false,
                manual_sort,
                sort_position,
                time_spent_seconds: 0,
                last_started_at: None,
                sessions: Vec::new(),
                unmapped_properties: Vec::new(),
                sequence,
                raw_alarms: Vec::new(),
                raw_components,
                create_event: None,
                goal: None,
                inline_media,
                media_quarantined: false,
                target_collection: None,
                is_blocked: false,
                is_implicitly_blocked: false,
                is_implicitly_future: false,
                has_subtasks: false,
                has_visible_subtasks: false,
                sort_rank: 0,
                effective_priority: 0,
                effective_due: None,
                effective_dtstart: None,
                visible_categories: Vec::new(),
                visible_locations: Vec::new(),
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
            });
        }

        if let Some(event) = master_event {
            let get_ev_prop = |key: &str| -> Option<String> {
                event
                    .properties()
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(key))
                    .map(|(_, p)| p.value().to_string())
            };

            let uid = get_ev_prop("UID").unwrap_or_default();
            let summary = get_ev_prop("SUMMARY").unwrap_or_default();
            let description = get_ev_prop("DESCRIPTION").unwrap_or_default();
            let sequence = get_ev_prop("SEQUENCE")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let mut categories = get_ev_prop("CATEGORIES")
                .map(|s| split_ics_list(&s))
                .unwrap_or_default();
            // The parser routes CATEGORIES (multi-valued per RFC 5545) into
            // multi_properties(), so it is not visible via properties().
            if categories.is_empty() {
                for (key, props) in event.multi_properties() {
                    if key.eq_ignore_ascii_case("CATEGORIES") {
                        for p in props {
                            categories.extend(split_ics_list(p.value()));
                        }
                    }
                }
            }
            let dtstart = get_ev_prop("DTSTART").and_then(|v| {
                NaiveDateTime::parse_from_str(&v, "%Y%m%dT%H%M%SZ")
                    .ok()
                    .map(|d| DateType::Specific(Utc.from_utc_datetime(&d)))
            });
            let status = get_ev_prop("STATUS")
                .map(|s| {
                    if s.eq_ignore_ascii_case("CANCELLED") {
                        TaskStatus::Cancelled
                    } else {
                        TaskStatus::NeedsAction
                    }
                })
                .unwrap_or(TaskStatus::Cancelled);

            return Ok(Task {
                uid,
                summary,
                description,
                status,
                estimated_duration: None,
                estimated_duration_max: None,
                due: None,
                dtstart,
                alarms: Vec::new(),
                exdates: Vec::new(),
                priority: 0,
                percent_complete: None,
                parent_uid: None,
                dependencies: Vec::new(),
                related_to: Vec::new(),
                etag,
                href,
                calendar_href,
                categories,
                depth: 0,
                rrule: None,
                locations: Vec::new(),
                url: None,
                geo: None,
                collapsed: false,
                pinned: false,
                is_note: false,
                manual_block: false,
                permanent: false,
                is_journal: false,
                flat: false,
                archived: false,
                is_event: true,
                manual_sort: false,
                sort_position: String::new(),
                time_spent_seconds: 0,
                last_started_at: None,
                sessions: Vec::new(),
                unmapped_properties: Vec::new(),
                sequence,
                raw_alarms: Vec::new(),
                raw_components,
                create_event: None,
                goal: None,
                inline_media: std::collections::HashMap::new(),
                media_quarantined: false,
                target_collection: None,
                is_blocked: false,
                is_implicitly_blocked: false,
                is_implicitly_future: false,
                has_subtasks: false,
                has_visible_subtasks: false,
                sort_rank: 0,
                effective_priority: 0,
                effective_due: None,
                effective_dtstart: None,
                visible_categories: Vec::new(),
                visible_locations: Vec::new(),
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
            });
        }

        let todo = master_todo.ok_or("No Master VTODO or VJOURNAL found in ICS".to_string())?;

        // Property and parameter names are case-insensitive per RFC 5545, so
        // lookups compare case-insensitively to survive servers that emit
        // lowercase keys.
        let get_prop_ref = |key: &str| -> Option<&icalendar::Property> {
            todo.properties()
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, p)| p)
        };
        let get_multi_ref = |key: &str| -> Option<&Vec<icalendar::Property>> {
            todo.multi_properties()
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v)
        };
        let get_prop =
            |key: &str| -> Option<String> { get_prop_ref(key).map(|p| p.value().to_string()) };

        // The crate already unescapes Text properties on parse, so values
        // arrive in their final form; unescaping again would corrupt
        // literal backslash sequences (e.g. `\n` in a recipe note).
        let summary = get_prop("SUMMARY").unwrap_or_default();
        let uid = get_prop("UID").unwrap_or_else(|| {
            // UID is REQUIRED per RFC 5545; fall back deterministically so a
            // malformed object can't shadow other tasks in the same calendar
            format!("cfait-nouid-{}-{}", href, summary)
        });
        let description = get_prop("DESCRIPTION").unwrap_or_default();
        let (description, inline_media) = {
            let mut media = std::collections::HashMap::new();
            let stripped = crate::model::parser::strip_data_uris(&description, &mut media);
            (stripped, media)
        };

        let status = if let Some(val) = get_prop("STATUS") {
            match val.trim().to_uppercase().as_str() {
                "COMPLETED" => TaskStatus::Completed,
                "IN-PROCESS" => TaskStatus::InProcess,
                "CANCELLED" => TaskStatus::Cancelled,
                _ => TaskStatus::NeedsAction,
            }
        } else {
            TaskStatus::NeedsAction
        };

        let priority = get_prop("PRIORITY")
            .and_then(|v| v.parse::<u8>().ok())
            .map(|p| if p > 9 { 9 } else { p })
            .unwrap_or(0);
        let sequence = get_prop("SEQUENCE")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(0);
        let percent_complete = get_prop("PERCENT-COMPLETE").and_then(|v| v.parse::<u8>().ok());

        let locations = get_prop("LOCATION")
            .map(|s| {
                s.split('|')
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<String>>()
            })
            .unwrap_or_default();
        // URL is a URI type: it is never escaped in ICS, so use it as-is.
        let url = get_prop("URL").map(|s| {
            if !s.is_empty() && !s.contains("://") && !s.starts_with("mailto:") {
                format!("https://{}", s)
            } else {
                s
            }
        });
        let geo = get_prop("GEO").map(|s| s.replace(';', ","));

        let create_event =
            get_prop("X-CFAIT-CREATE-EVENT").and_then(|v| match v.trim().to_uppercase().as_str() {
                "TRUE" | "1" | "YES" => Some(true),
                "FALSE" | "0" | "NO" => Some(false),
                _ => None,
            });

        let collapsed = get_prop("X-CFAIT-COLLAPSED")
            .map(|v| v.trim().to_uppercase() == "TRUE")
            .unwrap_or(false);

        let pinned = get_prop("X-CFAIT-PINNED")
            .map(|v| v.trim().to_uppercase() == "TRUE")
            .unwrap_or(false);

        let is_note = get_prop("X-CFAIT-KIND")
            .map(|v| v.trim().to_uppercase() == "NOTE")
            .unwrap_or(false);

        let mut manual_block = get_prop("X-CFAIT-BLOCKED")
            .map(|v| v.trim().to_uppercase() == "TRUE")
            .unwrap_or(false);

        let mut permanent = get_prop("X-CFAIT-PERMANENT")
            .map(|v| v.trim().to_uppercase() == "TRUE")
            .unwrap_or(false);

        let flat = get_prop("X-CFAIT-FLAT")
            .map(|v| v.trim().to_uppercase() == "TRUE")
            .unwrap_or(false);

        let archived = get_prop("X-CFAIT-ARCHIVED")
            .map(|v| v.trim().to_uppercase() == "TRUE")
            .unwrap_or(false);

        let manual_sort = get_prop("X-CFAIT-MANUAL-SORT")
            .map(|v| v.trim().to_uppercase() == "TRUE")
            .unwrap_or(false);

        let sort_position = get_prop("X-CFAIT-SORT-POSITION")
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_default();

        let mut goal = None;
        if let Some(prop) = get_prop_ref("X-CFAIT-GOAL")
            && let Some((t_str, rest)) = prop.value().split_once(':')
            && let Some((target_str, interval_str)) = rest.split_once('/')
        {
            let goal_type = if t_str == "duration" {
                crate::config::GoalType::Duration
            } else {
                crate::config::GoalType::Count
            };
            let target = target_str.parse().unwrap_or(0);
            let (amount, unit, _) = crate::model::parser::parse_amount_and_unit(
                interval_str,
                None,
                false,
            )
            .unwrap_or((1, "w".to_string(), 0));
            let interval_unit = match unit.as_str() {
                "d" | "day" | "days" => crate::config::IntervalUnit::Days,
                "m" | "mo" | "month" | "months" => crate::config::IntervalUnit::Months,
                "y" | "year" | "years" => crate::config::IntervalUnit::Years,
                _ => crate::config::IntervalUnit::Weeks,
            };
            goal = Some(crate::config::Goal {
                goal_type,
                target,
                interval: crate::config::Interval {
                    amount,
                    unit: interval_unit,
                },
            });
        }

        let fuzzy_due = get_prop("X-CFAIT-FUZZY-DUE");
        let fuzzy_start = get_prop("X-CFAIT-FUZZY-START");

        let parse_date_type =
            |prop: &icalendar::Property, fuzzy: Option<String>| -> Option<DateType> {
                let val = prop.value();

                // Check if it's a standard date first (byte slice via get() so
                // a non-ASCII value can't panic on a char boundary)
                let standard_date = val
                    .get(0..8)
                    .and_then(|s| NaiveDate::parse_from_str(s, "%Y%m%d").ok());

                // Stale Detection: Only use fuzzy metadata if it matches the actual property value
                if let Some(f) = fuzzy
                    && let Some(sd) = standard_date
                {
                    if f.len() == 7 && f == sd.format("%Y-%m").to_string() {
                        return Some(DateType::Month(sd.year(), sd.month()));
                    } else if f.len() == 4 && f == sd.format("%Y").to_string() {
                        return Some(DateType::Year(sd.year()));
                    }
                }

                // Fallback to standard parsing
                let is_date_param = prop.params().iter().any(|(k, v)| {
                    k.eq_ignore_ascii_case("VALUE") && v.value().eq_ignore_ascii_case("DATE")
                });
                if is_date_param || val.len() == 8 {
                    NaiveDate::parse_from_str(val, "%Y%m%d")
                        .ok()
                        .map(DateType::AllDay)
                } else if val.ends_with('Z') {
                    NaiveDateTime::parse_from_str(val, "%Y%m%dT%H%M%SZ")
                        .ok()
                        .map(|d| DateType::Specific(Utc.from_utc_datetime(&d)))
                } else if let Some(tz) = prop_tzid(prop) {
                    // Floating datetime in a named zone: convert with DST handling
                    NaiveDateTime::parse_from_str(val, "%Y%m%dT%H%M%S")
                        .ok()
                        .and_then(|d| tz_naive_to_utc(d, tz))
                        .map(DateType::Specific)
                } else {
                    NaiveDateTime::parse_from_str(val, "%Y%m%dT%H%M%S")
                        .ok()
                        .map(|d| {
                            DateType::Specific(crate::model::item::safe_local_to_utc(
                                d.date(),
                                d.time(),
                            ))
                        })
                }
            };

        let due = get_prop_ref("DUE").and_then(|p| parse_date_type(p, fuzzy_due));
        let dtstart = get_prop_ref("DTSTART").and_then(|p| parse_date_type(p, fuzzy_start));
        let dtstart_tzid = get_prop_ref("DTSTART").and_then(prop_tzid);
        let rrule = get_prop("RRULE").map(|rr| fix_floating_until(&rr, dtstart_tzid));

        let mut exdates = Vec::new();
        if let Some(multi_props) = get_multi_ref("EXDATE") {
            for prop in multi_props {
                let is_date = prop.params().iter().any(|(k, v)| {
                    k.eq_ignore_ascii_case("VALUE") && v.value().eq_ignore_ascii_case("DATE")
                });
                let tz = prop_tzid(prop);
                let val_str = prop.value();
                for part in val_str.split(',') {
                    let part = part.trim();
                    if part.is_empty() {
                        continue;
                    }

                    if is_date || part.len() == 8 {
                        if let Ok(d) = NaiveDate::parse_from_str(part, "%Y%m%d") {
                            exdates.push(DateType::AllDay(d));
                        }
                    } else if part.ends_with('Z') {
                        if let Ok(dt) = NaiveDateTime::parse_from_str(part, "%Y%m%dT%H%M%SZ") {
                            exdates.push(DateType::Specific(Utc.from_utc_datetime(&dt)));
                        }
                    } else if let Some(tz) = tz
                        && let Ok(dt) = NaiveDateTime::parse_from_str(part, "%Y%m%dT%H%M%S")
                    {
                        if let Some(utc) = tz_naive_to_utc(dt, tz) {
                            exdates.push(DateType::Specific(utc));
                        }
                    } else if let Ok(dt) = NaiveDateTime::parse_from_str(part, "%Y%m%dT%H%M%S") {
                        exdates.push(DateType::Specific(crate::model::item::safe_local_to_utc(
                            dt.date(),
                            dt.time(),
                        )));
                    }
                }
            }
        }

        let parse_ics_duration = |val: &str| -> i32 {
            let mut minutes: i32 = 0;
            let mut num_buf = String::new();
            let mut in_time = false;
            for c in val.chars() {
                match c {
                    'P' | 'p' => {}
                    'T' | 't' => {
                        in_time = true;
                    }
                    d if d.is_ascii_digit() => {
                        num_buf.push(d);
                    }
                    unit if !num_buf.is_empty() => {
                        if let Ok(n) = num_buf.parse::<i32>() {
                            match unit {
                                'W' => minutes += n * 7 * 24 * 60,
                                'D' => minutes += n * 24 * 60,
                                'H' if in_time => minutes += n * 60,
                                'M' if in_time => minutes += n,
                                // Round seconds up to the nearest minute so a
                                // PT30S trigger doesn't fire immediately
                                'S' if in_time => minutes += (n + 59) / 60,
                                _ => {}
                            }
                        }
                        num_buf.clear();
                    }
                    _ => {}
                }
            }
            minutes
        };

        let parse_dur = |val: &str| -> Option<u32> {
            let mut minutes = 0u32;
            let mut num_buf = String::new();
            let mut in_time = false;
            for c in val.chars() {
                if c == 'T' {
                    in_time = true;
                } else if c.is_numeric() {
                    num_buf.push(c);
                } else if !num_buf.is_empty() {
                    let n = num_buf.parse::<u32>().unwrap_or(0);
                    match c {
                        'D' => minutes += n * 24 * 60,
                        'H' if in_time => minutes += n * 60,
                        'M' if in_time => minutes += n,
                        'W' => minutes += n * 7 * 24 * 60,
                        _ => {}
                    }
                    num_buf.clear();
                }
            }
            if minutes > 0 { Some(minutes) } else { None }
        };

        let mut estimated_duration =
            get_prop_ref("X-ESTIMATED-DURATION").and_then(|p| parse_dur(p.value()));

        if estimated_duration.is_none() {
            estimated_duration = get_prop_ref("DURATION").and_then(|p| parse_dur(p.value()));
        }

        let estimated_duration_max =
            get_prop_ref("X-CFAIT-ESTIMATED-DURATION-MAX").and_then(|p| parse_dur(p.value()));

        // CATEGORIES is read from the master VTODO's raw lines: the crate
        // unescapes Text properties on parse, so a literal comma inside a
        // category would be indistinguishable from the list separator.
        let unfolded = icalendar::parser::unfold(raw_ics);
        let mut categories = Vec::new();
        {
            let mut in_vtodo = false;
            let mut block_is_override = false;
            for line in unfolded.lines() {
                let lu = line.trim().to_ascii_uppercase();
                if lu == "BEGIN:VTODO" {
                    in_vtodo = true;
                    block_is_override = false;
                } else if lu == "END:VTODO" {
                    in_vtodo = false;
                    if !block_is_override {
                        break; // first non-override block is the master
                    }
                } else if in_vtodo && !block_is_override {
                    if lu.starts_with("RECURRENCE-ID") {
                        block_is_override = true;
                    } else if let Some(val) = extract_prop(line, "CATEGORIES") {
                        categories.extend(split_ics_list(&val));
                    }
                }
            }
        }

        // MIGRATION: Convert legacy `#blocked` tags into the native property
        if categories.iter().any(|c| c.eq_ignore_ascii_case("blocked")) {
            categories.retain(|c| !c.eq_ignore_ascii_case("blocked"));
            manual_block = true;
        }
        // MIGRATION: Convert legacy `#permanent` tags into the native property
        if categories
            .iter()
            .any(|c| c.eq_ignore_ascii_case("permanent"))
        {
            categories.retain(|c| !c.eq_ignore_ascii_case("permanent"));
            permanent = true;
        }

        categories.sort();
        categories.dedup();

        let mut parent_uid = None;
        let mut dependencies = Vec::new();
        let mut related_to = Vec::new();

        // Manually parse sessions from unfolded text to ensure we catch all of them
        // regardless of how icalendar crate groups X- properties.
        let mut manual_sessions = Vec::new();
        // Location reminders (X-CFAIT-LOC-ALARM, one JSON-encoded Alarm per line).
        let mut loc_alarm_raw: Vec<String> = Vec::new();

        let mut in_vtodo = false;
        let mut in_valarm = false;
        let mut current_is_override = false;

        for line in unfolded.lines() {
            let line = line.trim();
            let line_upper = line.to_uppercase(); // Use uppercase for safe checking

            if line_upper == "BEGIN:VTODO" {
                in_vtodo = true;
                current_is_override = false;
                continue;
            }
            if line_upper == "END:VTODO" {
                in_vtodo = false;
                continue;
            }
            if line_upper == "BEGIN:VALARM" {
                in_valarm = true;
                continue;
            }
            if line_upper == "END:VALARM" {
                in_valarm = false;
                continue;
            }

            if in_vtodo && !in_valarm {
                // A VTODO carrying RECURRENCE-ID is an override of a single
                // occurrence; its relations and sessions must not leak into
                // the master task.
                if line_upper.starts_with("RECURRENCE-ID") {
                    current_is_override = true;
                    continue;
                }
                if current_is_override {
                    continue;
                }
                // Case-insensitive checks
                route_related_to(
                    line,
                    &line_upper,
                    &mut parent_uid,
                    &mut dependencies,
                    &mut related_to,
                );

                // Manual session parsing
                if line_upper.starts_with("X-CFAIT-SESSION:")
                    && let Some((_, val)) = line.split_once(':')
                {
                    // Un-escape comma in case a previous version escaped it, and fallback to slash
                    let clean_val = val.replace("\\,", ",");
                    let parts = if clean_val.contains('/') {
                        clean_val.split_once('/')
                    } else {
                        clean_val.split_once(',')
                    };

                    if let Some((s_str, e_str)) = parts
                        && let (Ok(start), Ok(end)) =
                            (s_str.trim().parse::<i64>(), e_str.trim().parse::<i64>())
                    {
                        manual_sessions.push(crate::model::item::WorkSession { start, end });
                    }
                }

                if line_upper.starts_with("X-CFAIT-LOC-ALARM:")
                    && let Some((_, val)) = line.split_once(':')
                {
                    loc_alarm_raw.push(val.to_string());
                }
            }
        }

        let mut unmapped_properties = Vec::new();
        let to_raw = |prop: &icalendar::Property| -> RawProperty {
            let mut params = Vec::new();
            for (k, param) in prop.params().iter() {
                params.push((k.clone(), param.value().to_string()));
            }
            if !params.is_empty() {
                params.sort_unstable();
            }
            RawProperty {
                key: prop.key().to_string(),
                value: prop.value().to_string(),
                params,
            }
        };

        for (key, prop) in todo.properties() {
            if !HANDLED_KEYS.contains(&key.to_uppercase().as_str()) {
                unmapped_properties.push(to_raw(prop));
            }
        }
        for (key, props) in todo.multi_properties() {
            if !HANDLED_KEYS.contains(&key.to_uppercase().as_str()) {
                for prop in props {
                    unmapped_properties.push(to_raw(prop));
                }
            }
        }
        if !unmapped_properties.is_empty() {
            unmapped_properties
                .sort_unstable_by(|a, b| a.key.cmp(&b.key).then(a.value.cmp(&b.value)));
        }

        let mut alarms = Vec::new();
        let mut in_alarm = false;
        let mut in_master = false;
        let mut master_is_override = false;
        let mut current_alarm_lines: Vec<String> = Vec::new();

        // Iterate the unfolded copy so line-folded alarm properties (RFC 5545
        // folds lines over 75 octets) are reassembled before parsing.
        for line in unfolded.lines() {
            let trim = line.trim();
            let trim_upper = trim.to_uppercase();
            // Track the enclosing component so alarms from sibling overrides
            // or companion VEVENTs don't leak into the master task
            if trim_upper == "BEGIN:VTODO" || trim_upper == "BEGIN:VJOURNAL" {
                in_master = true;
                master_is_override = false;
            } else if trim_upper == "END:VTODO" || trim_upper == "END:VJOURNAL" {
                in_master = false;
            } else if in_master && trim_upper.starts_with("RECURRENCE-ID") {
                master_is_override = true;
            }
            if trim_upper == "BEGIN:VALARM" {
                in_alarm = in_master && !master_is_override;
                continue;
            }
            if trim_upper == "END:VALARM" {
                let was_collecting = in_alarm;
                in_alarm = false;
                if !was_collecting {
                    // Alarm belongs to a sibling override or companion
                    // component; its lines were never collected.
                    continue;
                }
                let mut alarm = Alarm {
                    uid: Uuid::new_v4().to_string(),
                    action: "DISPLAY".to_string(),
                    trigger: AlarmTrigger::Relative(0),
                    description: None,
                    acknowledged: None,
                    related_to_uid: None,
                    relation_type: None,
                };

                for l in &current_alarm_lines {
                    if let Some((key, val)) = l.split_once(':') {
                        let k_upper = key.split(';').next().unwrap_or(key).to_uppercase();
                        match k_upper.as_str() {
                            "UID" => alarm.uid = val.trim().to_string(),
                            "ACTION" => alarm.action = val.trim().to_string(),
                            // Raw line, so it still carries ICS escapes
                            // (to_ics writes them); unescape to match.
                            "DESCRIPTION" => alarm.description = Some(unescape_ics(val.trim())),
                            "TRIGGER" => {
                                if val.contains('T') && !val.contains('P') {
                                    if let Ok(dt) =
                                        NaiveDateTime::parse_from_str(val.trim(), "%Y%m%dT%H%M%SZ")
                                    {
                                        alarm.trigger =
                                            AlarmTrigger::Absolute(Utc.from_utc_datetime(&dt));
                                    }
                                } else {
                                    let v_trim = val.trim();
                                    let is_neg = v_trim.starts_with('-');
                                    let abs_mins = parse_ics_duration(if is_neg {
                                        &v_trim[1..]
                                    } else {
                                        v_trim
                                    });
                                    alarm.trigger = AlarmTrigger::Relative(if is_neg {
                                        -abs_mins
                                    } else {
                                        abs_mins
                                    });
                                }
                            }
                            "ACKNOWLEDGED" => {
                                if let Ok(dt) =
                                    NaiveDateTime::parse_from_str(val.trim(), "%Y%m%dT%H%M%SZ")
                                {
                                    alarm.acknowledged = Some(Utc.from_utc_datetime(&dt));
                                }
                            }
                            "RELATED-TO" => {
                                alarm.related_to_uid = Some(val.trim().to_string());
                                if key.contains("RELTYPE=SNOOZE") {
                                    alarm.relation_type = Some("SNOOZE".to_string());
                                }
                            }
                            _ => {}
                        }
                    }
                }
                alarms.push(alarm);
                current_alarm_lines.clear();
                continue;
            }
            if in_alarm {
                current_alarm_lines.push(line.to_string());
            }
        }

        // Location reminders: one JSON-encoded Alarm per X-CFAIT-LOC-ALARM line.
        for raw in loc_alarm_raw {
            if let Ok(alarm) = serde_json::from_str::<Alarm>(&unescape_ics(&raw)) {
                alarms.push(alarm);
            }
        }

        // Parse time-tracking fields from properties
        let time_spent_seconds = get_prop("X-TIME-SPENT")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);

        let last_started_at = get_prop("X-LAST-START").and_then(|v| v.parse::<i64>().ok());

        // Sort & dedup manually parsed sessions
        manual_sessions.sort_by_key(|s| s.start);
        manual_sessions.dedup();

        Ok(Task {
            uid,
            summary,
            description,
            status,
            estimated_duration,
            estimated_duration_max,
            due,
            dtstart,
            alarms,
            exdates,
            priority,
            percent_complete,
            parent_uid,
            dependencies,
            related_to,
            etag,
            href,
            calendar_href,
            categories,
            depth: 0,
            rrule,
            locations,
            url,
            geo,
            collapsed,
            pinned,
            is_note,
            manual_block,
            permanent,
            is_journal: false,
            flat,
            archived,
            is_event: false,
            manual_sort,
            sort_position,
            time_spent_seconds,
            last_started_at,
            sessions: manual_sessions, // Use manual parsing result
            unmapped_properties,
            sequence,
            raw_alarms: Vec::new(),
            raw_components,
            create_event,
            goal,
            inline_media,
            media_quarantined: false,
            target_collection: None,
            is_blocked: false,
            is_implicitly_blocked: false,
            is_implicitly_future: false,
            has_subtasks: false,
            has_visible_subtasks: false,
            sort_rank: 0,
            effective_priority: 0,
            effective_due: None,
            effective_dtstart: None,
            visible_categories: Vec::new(),
            visible_locations: Vec::new(),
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
        })
    }

    pub fn to_event_ics(task: &Task) -> Vec<(String, String)> {
        // Journals and the settings carrier (is_event) never spawn companion events.
        if task.is_journal || task.is_event {
            return vec![];
        }

        let mut results = Vec::new();
        let base_uid = format!("evt-{}", task.uid);

        let has_sessions = !task.sessions.is_empty();

        // Helper function to split Month/Year DateTypes into boundary AllDay dates
        // Returns (start_boundary, due_boundary) as AllDay dates
        fn split_fuzzy_date(dt: &DateType) -> (DateType, DateType) {
            match dt {
                DateType::Month(_, _) | DateType::Year(_) => (
                    DateType::AllDay(dt.to_date_naive()),
                    DateType::AllDay(dt.end_date_naive()),
                ),
                _ => (dt.clone(), dt.clone()),
            }
        }

        // 1. GENERATE WORK SESSIONS (The "Past" blocks for time tracking)
        // These are always generated if present into separate ICS files.
        for (index, session) in task.sessions.iter().enumerate() {
            let start_utc =
                chrono::DateTime::from_timestamp(session.start, 0).unwrap_or_else(Utc::now);
            let end_utc = chrono::DateTime::from_timestamp(session.end, 0).unwrap_or_else(Utc::now);

            // Skip invalid sessions
            if end_utc <= start_utc {
                continue;
            }

            let suffix = format!("-session-{}", index);
            let uid = format!("{}{}", base_uid, suffix);

            let mut session_event = Event::new();
            session_event.add_property("UID", &uid);
            session_event.summary(&format!("⚙ {}", task.summary));
            session_event.timestamp(Utc::now());
            session_event.add_property("STATUS", "CONFIRMED");
            session_event.add_property("SEQUENCE", task.sequence.to_string());

            let duration_mins = (end_utc - start_utc).num_minutes();
            let desc = format!(
                "Work session recorded by Cfait.\nDuration: {}m",
                duration_mins
            );
            session_event.description(&desc);

            session_event.add_property("DTSTART", start_utc.format("%Y%m%dT%H%M%SZ").to_string());
            session_event.add_property("DTEND", end_utc.format("%Y%m%dT%H%M%SZ").to_string());

            let mut calendar = Calendar::new();
            calendar.push(session_event);

            results.push((suffix, calendar.to_string()));
        }

        // 2. GENERATE MAIN EVENT (Planning or Completed)
        if task.status == TaskStatus::Completed && !has_sessions {
            // Completed event: show when it was completed as a short event.
            let explicit_completion = task.completion_date().or_else(|| {
                task.unmapped_properties
                    .iter()
                    .find(|p| p.key == "LAST-MODIFIED")
                    .and_then(|p| {
                        NaiveDateTime::parse_from_str(&p.value, "%Y%m%dT%H%M%SZ")
                            .ok()
                            .map(|ndt| Utc.from_utc_datetime(&ndt))
                    })
            });

            if let Some(completed_at) = explicit_completion {
                let duration_mins = if task.time_spent_seconds > 0 && !has_sessions {
                    (task.time_spent_seconds / 60).max(1) as i64
                } else {
                    task.estimated_duration.unwrap_or(60) as i64
                };
                let start_at = completed_at - chrono::Duration::minutes(duration_mins);

                let ics = Self::make_single_event_ics(
                    task,
                    "",
                    DateType::Specific(start_at),
                    DateType::Specific(completed_at),
                );
                results.push(("".to_string(), ics));
            } else if let Some(due) = &task.due {
                let start_dt = match due {
                    DateType::AllDay(d) => DateType::AllDay(*d),
                    DateType::Specific(dt) => {
                        let duration_mins = if task.time_spent_seconds > 0 && !has_sessions {
                            (task.time_spent_seconds / 60).max(1) as i64
                        } else {
                            task.estimated_duration.unwrap_or(60) as i64
                        };
                        DateType::Specific(*dt - chrono::Duration::minutes(duration_mins))
                    }
                    DateType::Month(_, _) | DateType::Year(_) => {
                        let (_, due_boundary) = split_fuzzy_date(due);
                        due_boundary
                    }
                };
                let end_dt = match due {
                    DateType::Month(_, _) | DateType::Year(_) => {
                        let (_, due_boundary) = split_fuzzy_date(due);
                        due_boundary
                    }
                    _ => due.clone(),
                };
                let ics = Self::make_single_event_ics(task, "", start_dt, end_dt);
                results.push(("".to_string(), ics));
            } else if let Some(start) = &task.dtstart {
                let start_dt = match start {
                    DateType::Month(_, _) | DateType::Year(_) => {
                        let (start_boundary, _) = split_fuzzy_date(start);
                        start_boundary
                    }
                    _ => start.clone(),
                };
                let end_dt = match start {
                    DateType::AllDay(d) => DateType::AllDay(*d),
                    DateType::Specific(dt) => {
                        let duration_mins = if task.time_spent_seconds > 0 && !has_sessions {
                            (task.time_spent_seconds / 60).max(1) as i64
                        } else {
                            task.estimated_duration.unwrap_or(60) as i64
                        };
                        DateType::Specific(*dt + chrono::Duration::minutes(duration_mins))
                    }
                    DateType::Month(_, _) | DateType::Year(_) => {
                        let (start_boundary, _) = split_fuzzy_date(start);
                        start_boundary
                    }
                };
                let ics = Self::make_single_event_ics(task, "", start_dt, end_dt);
                results.push(("".to_string(), ics));
            }
        } else if (task.due.is_some() || task.dtstart.is_some())
            && task.status != TaskStatus::Completed
        {
            // Calculate duration to use (Estimate or Spent or Default 1h)
            let has_explicit_duration =
                task.estimated_duration.is_some() || (task.time_spent_seconds > 0 && !has_sessions);

            let duration_mins = if task.time_spent_seconds > 0 && !has_sessions {
                (task.time_spent_seconds / 60).max(1) as i64
            } else {
                task.estimated_duration.unwrap_or(60) as i64
            };

            match (&task.dtstart, &task.due) {
                (Some(s), Some(d)) => {
                    if has_explicit_duration {
                        // CASE A: Start + Due + Estimate/Spent
                        // If duration is present, we honor it specifically.
                        // We anchor to the DUE date (work back from deadline), or START date?
                        // Standard practice for 'scheduled work' is Start -> Start+Dur.
                        // Standard practice for 'deadline' is Due.
                        // If both exist + duration, usually implies "Scheduled block".
                        // Let's anchor to START if available, otherwise DUE?
                        // The prompt implied current behavior anchors to DUE.
                        // Let's keep that for now unless specific requirement changed.
                        match d {
                            DateType::AllDay(date) => {
                                results.push((
                                    "".to_string(),
                                    Self::make_single_event_ics(
                                        task,
                                        "",
                                        DateType::AllDay(*date),
                                        DateType::AllDay(*date),
                                    ),
                                ));
                            }
                            DateType::Specific(dt) => {
                                let start_val = *dt - chrono::Duration::minutes(duration_mins);
                                results.push((
                                    "".to_string(),
                                    Self::make_single_event_ics(
                                        task,
                                        "",
                                        DateType::Specific(start_val),
                                        DateType::Specific(*dt),
                                    ),
                                ));
                            }
                            DateType::Month(_, _) | DateType::Year(_) => {
                                let (s_start_boundary, _) = split_fuzzy_date(s);
                                let (_, d_due_boundary) = split_fuzzy_date(d);
                                results.push((
                                    "-start".to_string(),
                                    Self::make_single_event_ics(
                                        task,
                                        "-start",
                                        s_start_boundary.clone(),
                                        s_start_boundary,
                                    ),
                                ));
                                results.push((
                                    "-due".to_string(),
                                    Self::make_single_event_ics(
                                        task,
                                        "-due",
                                        d_due_boundary.clone(),
                                        d_due_boundary,
                                    ),
                                ));
                            }
                        }
                    } else {
                        // CASE B: Start + Due, NO Estimate
                        let s_date = s.to_date_naive();
                        let d_date = d.to_date_naive();
                        let diff = d_date - s_date;

                        if diff.num_days() <= 1 {
                            // <= 1 day apart -> Span length
                            let (final_start, final_end) = match (&s, &d) {
                                (DateType::AllDay(_), DateType::Specific(dt)) => (
                                    DateType::Specific(s.to_start_comparison_time()),
                                    DateType::Specific(*dt),
                                ),
                                (DateType::Specific(dt), DateType::AllDay(_)) => (
                                    DateType::Specific(*dt),
                                    DateType::Specific(d.to_comparison_time()),
                                ),
                                _ => (s.clone(), d.clone()),
                            };
                            results.push((
                                "".to_string(),
                                Self::make_single_event_ics(task, "", final_start, final_end),
                            ));
                        } else {
                            // > 1 day apart -> Two separate 1-day/1-hour events
                            // For Month/Year types, split into boundary dates
                            let (s_start, _s_end) = split_fuzzy_date(s);
                            let (_d_start, d_end) = split_fuzzy_date(d);

                            let start_event_end = match s {
                                DateType::AllDay(date) => DateType::AllDay(*date),
                                DateType::Specific(dt) => {
                                    DateType::Specific(*dt + chrono::Duration::hours(1))
                                }
                                DateType::Month(_, _) | DateType::Year(_) => s_start.clone(),
                            };
                            let due_event_start = match d {
                                DateType::AllDay(date) => DateType::AllDay(*date),
                                DateType::Specific(dt) => {
                                    DateType::Specific(*dt - chrono::Duration::hours(1))
                                }
                                DateType::Month(_, _) | DateType::Year(_) => d_end.clone(),
                            };

                            // For Month/Year, use the boundary dates
                            let final_start =
                                if matches!(s, DateType::Month(_, _) | DateType::Year(_)) {
                                    s_start.clone()
                                } else {
                                    s.clone()
                                };
                            let final_due =
                                if matches!(d, DateType::Month(_, _) | DateType::Year(_)) {
                                    d_end.clone()
                                } else {
                                    d.clone()
                                };

                            results.push((
                                "-start".to_string(),
                                Self::make_single_event_ics(
                                    task,
                                    "-start",
                                    final_start,
                                    start_event_end,
                                ),
                            ));
                            results.push((
                                "-due".to_string(),
                                Self::make_single_event_ics(
                                    task,
                                    "-due",
                                    due_event_start,
                                    final_due,
                                ),
                            ));
                        }
                    }
                }
                (Some(s), None) => {
                    // Start Only: Start -> Start + Duration
                    // For Month/Year, split into boundary dates
                    let (start_boundary, due_boundary) = split_fuzzy_date(s);

                    match s {
                        DateType::AllDay(d) => {
                            results.push((
                                "".to_string(),
                                Self::make_single_event_ics(
                                    task,
                                    "",
                                    DateType::AllDay(*d),
                                    DateType::AllDay(*d),
                                ),
                            ));
                        }
                        DateType::Specific(dt) => {
                            results.push((
                                "".to_string(),
                                Self::make_single_event_ics(
                                    task,
                                    "",
                                    DateType::Specific(*dt),
                                    DateType::Specific(
                                        *dt + chrono::Duration::minutes(duration_mins),
                                    ),
                                ),
                            ));
                        }
                        DateType::Month(_, _) | DateType::Year(_) => {
                            results.push((
                                "-start".to_string(),
                                Self::make_single_event_ics(
                                    task,
                                    "-start",
                                    start_boundary.clone(),
                                    start_boundary,
                                ),
                            ));
                            results.push((
                                "-due".to_string(),
                                Self::make_single_event_ics(
                                    task,
                                    "-due",
                                    due_boundary.clone(),
                                    due_boundary,
                                ),
                            ));
                        }
                    }
                }
                (None, Some(d)) => {
                    // Due Only: Due - Duration -> Due
                    // For Month/Year, split into boundary dates
                    let (start_boundary, due_boundary) = split_fuzzy_date(d);

                    match d {
                        DateType::AllDay(d) => {
                            results.push((
                                "".to_string(),
                                Self::make_single_event_ics(
                                    task,
                                    "",
                                    DateType::AllDay(*d),
                                    DateType::AllDay(*d),
                                ),
                            ));
                        }
                        DateType::Specific(dt) => {
                            results.push((
                                "".to_string(),
                                Self::make_single_event_ics(
                                    task,
                                    "",
                                    DateType::Specific(
                                        *dt - chrono::Duration::minutes(duration_mins),
                                    ),
                                    DateType::Specific(*dt),
                                ),
                            ));
                        }
                        DateType::Month(_, _) | DateType::Year(_) => {
                            results.push((
                                "-start".to_string(),
                                Self::make_single_event_ics(
                                    task,
                                    "-start",
                                    start_boundary.clone(),
                                    start_boundary,
                                ),
                            ));
                            results.push((
                                "-due".to_string(),
                                Self::make_single_event_ics(
                                    task,
                                    "-due",
                                    due_boundary.clone(),
                                    due_boundary,
                                ),
                            ));
                        }
                    }
                }
                (None, None) => {}
            }
        }

        results
    }

    fn make_single_event_ics(
        task: &Task,
        suffix: &str,
        start_dt: DateType,
        end_dt: DateType,
    ) -> String {
        let base_uid = format!("evt-{}", task.uid);
        let uid = format!("{}{}", base_uid, suffix);

        let mut event = Event::new();
        event.add_property("UID", &uid);
        event.add_property("X-CFAIT-TASK-UID", &task.uid);

        let mut summary = match suffix {
            "-start" => format!("{} (start)", task.summary),
            "-due" => format!("{} (due)", task.summary),
            _ => task.summary.clone(),
        };

        if task.status == crate::model::TaskStatus::Completed {
            summary = format!("🗹 {}", summary);
        }

        event.summary(&summary);

        event.timestamp(Utc::now());
        event.add_property("SEQUENCE", task.sequence.to_string());

        let mut event_desc = String::new();
        if !task.description.is_empty() {
            event_desc.push_str(&task.description);
            event_desc.push_str("\n\n");
        }
        // Keep symbols (emoji/check) in code, but localize the human-readable text.
        event_desc.push_str(&format!("⚠️ {}\n", rust_i18n::t!("ics_event_auto_created")));
        if task.status == TaskStatus::Completed {
            event_desc.push_str(&format!(
                "✓ {}\n",
                rust_i18n::t!("ics_event_task_completed")
            ));
        } else {
            event_desc.push_str(&format!("{}\n", rust_i18n::t!("ics_event_auto_updated")));
            event_desc.push_str(&format!("{}\n", rust_i18n::t!("ics_event_changes_lost")));
        }
        event.description(&event_desc);

        if !task.locations.is_empty() {
            event.add_property("LOCATION", task.locations.join(" | "));
        }
        if let Some(url) = &task.url {
            event.add_property("URL", url);
        }
        let is_time = matches!(start_dt, DateType::Specific(_));

        let default_utc_time = match &start_dt {
            DateType::Specific(dt) => dt.time(),
            _ => chrono::NaiveTime::from_hms_opt(0, 0, 0).unwrap(),
        };

        if let Some(rrule) = &task.rrule {
            // Strip RRULE from events that represent a specific completed instance
            // so they don't incorrectly repeat on the calendar view.
            if task.status != TaskStatus::Completed {
                let fixed_rrule = Self::fix_rrule_until(rrule, is_time);
                event.add_property("RRULE", &fixed_rrule);

                // --- FIX 6: Copy EXDATEs to the calendar event so skipped instances disappear ---
                for ex in &task.exdates {
                    let ex_is_time = matches!(ex, DateType::Specific(_));
                    if is_time && !ex_is_time {
                        let date = ex.to_date_naive();
                        let dt = Utc.from_utc_datetime(&date.and_time(default_utc_time));
                        event.append_multi_property(icalendar::Property::new(
                            "EXDATE",
                            dt.format("%Y%m%dT%H%M%SZ").to_string(),
                        ));
                    } else if !is_time && ex_is_time {
                        let mut p = icalendar::Property::new(
                            "EXDATE",
                            ex.to_date_naive().format("%Y%m%d").to_string(),
                        );
                        p.add_parameter("VALUE", "DATE");
                        event.append_multi_property(p);
                    } else {
                        match ex {
                            DateType::AllDay(d) => {
                                let mut p = icalendar::Property::new(
                                    "EXDATE",
                                    d.format("%Y%m%d").to_string(),
                                );
                                p.add_parameter("VALUE", "DATE");
                                event.append_multi_property(p);
                            }
                            DateType::Specific(dt) => {
                                event.append_multi_property(icalendar::Property::new(
                                    "EXDATE",
                                    dt.format("%Y%m%dT%H%M%SZ").to_string(),
                                ));
                            }
                            DateType::Month(y, m) => {
                                let d = NaiveDate::from_ymd_opt(*y, *m, 1).unwrap();
                                let mut p = icalendar::Property::new(
                                    "EXDATE",
                                    d.format("%Y%m%d").to_string(),
                                );
                                p.add_parameter("VALUE", "DATE");
                                event.append_multi_property(p);
                            }
                            DateType::Year(y) => {
                                let d = NaiveDate::from_ymd_opt(*y, 1, 1).unwrap();
                                let mut p = icalendar::Property::new(
                                    "EXDATE",
                                    d.format("%Y%m%d").to_string(),
                                );
                                p.add_parameter("VALUE", "DATE");
                                event.append_multi_property(p);
                            }
                        }
                    }
                }
                // --------------------------------------------------------------------------------
            }
        }

        match task.status {
            TaskStatus::Cancelled => {
                event.add_property("STATUS", "CANCELLED");
            }
            _ => {
                event.add_property("STATUS", "CONFIRMED");
            }
        }

        event.append_property(Self::date_type_to_property("DTSTART", &start_dt));
        event.append_property(Self::date_type_to_property("DTEND", &end_dt));

        let mut calendar = Calendar::new();
        calendar.push(event);
        calendar.to_string()
    }
}
