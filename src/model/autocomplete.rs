// SPDX-License-Identifier: GPL-3.0-or-later
use crate::model::CalendarListEntry;
use crate::model::matcher::{contains_ignore_case, starts_with_ignore_case};
use crate::model::parser::{
    LEXICON, PrefixToken, parse_meters, quote_value, split_colon_respecting_quotes,
    split_input_respecting_quotes, strip_quotes,
};
use crate::store::TaskStore;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub replacement: String,
    pub display: String,
    pub description: String,
}

/// Where the autocompleted input is used: task creation/editing (full syntax,
/// including commands and task lookups) or the search bar (search operators
/// only: tags, locations, collections, `is:*`/`has:*`, date operators).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestContext {
    Creation,
    Search,
}

pub fn suggest(
    input: &str,
    cursor_byte_idx: usize,
    store: &TaskStore,
    aliases: &HashMap<String, Vec<String>>,
    calendars: &[CalendarListEntry],
    visible_hrefs: &[String],
) -> Option<(Range<usize>, Vec<Suggestion>)> {
    suggest_impl(
        input,
        cursor_byte_idx,
        store,
        aliases,
        calendars,
        visible_hrefs,
        SuggestContext::Creation,
    )
}

/// Search-bar variant of [`suggest`]: only search-relevant operators are
/// offered (no creation commands or task lookups).
pub fn suggest_search(
    input: &str,
    cursor_byte_idx: usize,
    store: &TaskStore,
    aliases: &HashMap<String, Vec<String>>,
    calendars: &[CalendarListEntry],
    visible_hrefs: &[String],
) -> Option<(Range<usize>, Vec<Suggestion>)> {
    suggest_impl(
        input,
        cursor_byte_idx,
        store,
        aliases,
        calendars,
        visible_hrefs,
        SuggestContext::Search,
    )
}

fn suggest_impl(
    input: &str,
    cursor_byte_idx: usize,
    store: &TaskStore,
    aliases: &HashMap<String, Vec<String>>,
    calendars: &[CalendarListEntry],
    visible_hrefs: &[String],
    context: SuggestContext,
) -> Option<(Range<usize>, Vec<Suggestion>)> {
    let for_search = context == SuggestContext::Search;
    let line_start = input[..cursor_byte_idx]
        .rfind('\n')
        .map(|i| i + 1)
        .unwrap_or(0);
    let line_end = input[cursor_byte_idx..]
        .find('\n')
        .map(|i| cursor_byte_idx + i)
        .unwrap_or(input.len());
    let current_line = &input[line_start..line_end];
    let local_cursor = cursor_byte_idx - line_start;

    let parts = split_input_respecting_quotes(current_line);

    let mut current_part = None;
    for (start, end, word) in parts {
        if local_cursor >= start && local_cursor <= end {
            current_part = Some((start, end, word));
            break;
        }
    }

    let (local_start, local_end, word) = current_part?;
    let start = local_start + line_start;
    let end = local_end + line_start;
    if word.is_empty() {
        return None;
    }

    let lex_guard = LEXICON.read().unwrap();
    let lex = &*lex_guard;

    let lower = word.to_lowercase();

    // 0. Commands (creation/editing only)
    if !for_search && lower.starts_with(':') && !lower.contains(' ') && start == 0 {
        let cmds = vec![
            (":undo", "Undo last action"),
            (":redo", "Redo last undone action"),
            (":empty-trash", "Empty the local trash"),
            (":delete-all", "Delete all visible tasks"),
        ];
        let mut suggestions = Vec::new();
        for (cmd, desc) in cmds {
            if cmd.starts_with(&lower) {
                suggestions.push(Suggestion {
                    replacement: cmd.to_string(),
                    display: cmd.to_string(),
                    description: desc.to_string(),
                });
            }
        }
        if !suggestions.is_empty() {
            return Some((start..end, suggestions));
        }
    }

    // 1. Tags
    if word.starts_with('#') {
        let query = lower.trim_start_matches('#');
        if !query.is_empty() {
            let prefix_len = word.len() - word.trim_start_matches('#').len();
            let prefix = &word[..prefix_len];

            let mut tag_counts: HashMap<String, usize> = HashMap::new();

            for k in aliases.keys() {
                if let Some(clean) = k.strip_prefix('#')
                    && starts_with_ignore_case(clean, query)
                    && clean != "cfait-internal"
                {
                    tag_counts.insert(clean.to_string(), 0);
                }
            }
            for map in store.calendars.values() {
                for t in map.values() {
                    for c in &t.categories {
                        if c == "cfait-internal" {
                            continue;
                        }
                        if starts_with_ignore_case(c, query) {
                            *tag_counts.entry(c.clone()).or_insert(0) += 1;
                        }
                    }
                }
            }

            let mut tags: Vec<_> = tag_counts.into_iter().collect();
            tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

            let suggestions: Vec<_> = tags
                .into_iter()
                .take(10)
                .map(|(t, _)| Suggestion {
                    replacement: format!("{}{}", prefix, quote_value(&t)),
                    display: format!("#{}", t),
                    description: String::new(),
                })
                .collect();

            if !suggestions.is_empty() {
                return Some((start..end, suggestions));
            }
        }
    }

    // 2. Locations
    // `rem:@@...` (location reminder) suggests locations too, keeping the prefix.
    // Uses the lexicon so localized `rem:` prefixes work as well.
    let rem_loc_prefix: Option<(String, usize)> = lex
        .match_prefix(&word)
        .filter(|(_, kind, _)| *kind == PrefixToken::Reminder)
        .and_then(|(p, _, rem)| {
            let rem_lower = rem.to_lowercase();
            if rem_lower.starts_with("@@") {
                Some((format!("{}@@", p), p.len() + 2))
            } else if let Some(rest) = rem_lower.strip_prefix("loc:") {
                let _ = rest;
                Some((format!("{}{}", p, &rem[..4]), p.len() + 4))
            } else {
                None
            }
        });
    let is_loc = word.starts_with("@@")
        || rem_loc_prefix.is_some()
        || lex.match_prefix(&lower).map(|(_, k, _)| k) == Some(PrefixToken::Loc);
    if is_loc {
        let (prefix_str, query) = if let Some((rem_prefix, prefix_len)) = &rem_loc_prefix {
            let q = &word[*prefix_len..];
            (rem_prefix.as_str(), q)
        } else if let Some(stripped) = word.strip_prefix("@@") {
            ("@@", stripped)
        } else {
            let prefix_str = lex.match_prefix(&lower).map(|(p, _, _)| p).unwrap();
            let query = lex
                .extract_prefix(&word, &lower)
                .map(|(_, _, rem)| rem)
                .unwrap();
            (prefix_str, query)
        };
        let query_lower = query.to_lowercase();
        let mut loc_counts: HashMap<String, usize> = HashMap::new();
        // All known location names (lowercased), used to recognize a complete
        // `rem:@@a|b` place list even though it matches no prefix query.
        let mut known_locs: HashSet<String> = HashSet::new();

        for k in aliases.keys() {
            if let Some(clean) = k.strip_prefix("@@") {
                known_locs.insert(clean.to_lowercase());
                if starts_with_ignore_case(clean, &query_lower) {
                    loc_counts.insert(clean.to_string(), 0);
                }
            }
        }
        for map in store.calendars.values() {
            for t in map.values() {
                for l in &t.locations {
                    known_locs.insert(l.to_lowercase());
                    if starts_with_ignore_case(l, &query_lower) {
                        *loc_counts.entry(l.clone()).or_insert(0) += 1;
                    }
                }
            }
        }

        let mut loc_list: Vec<_> = loc_counts.into_iter().collect();
        loc_list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let suggestions: Vec<_> = loc_list
            .into_iter()
            .take(10)
            .map(|(l, _)| Suggestion {
                replacement: format!("{}{}", prefix_str, quote_value(&l)),
                display: format!("{}{}", prefix_str, l),
                description: String::new(),
            })
            .collect();

        // Location reminders (`rem:@@place...`): once the place part is a known
        // location (or a `:` modifier is being typed), offer `:leave` and the
        // `:Nm` radius modifiers as well.
        if let Some((rem_prefix, prefix_len)) = &rem_loc_prefix
            && let Some(combined) = location_reminder_modifier_suggestions(
                &word,
                rem_prefix,
                *prefix_len,
                &known_locs,
                &suggestions,
            )
        {
            return Some((start..end, combined));
        }

        if !suggestions.is_empty() {
            return Some((start..end, suggestions));
        }
    }

    // 3. Collections
    if let Some((PrefixToken::Collection, _, rem_original)) = lex.extract_prefix(&word, &lower) {
        let original_prefix = &word[..word.len() - rem_original.len()];
        let query_clean = crate::model::parser::strip_quotes(rem_original).to_lowercase();

        let mut matches = Vec::new();
        for cal in calendars {
            if crate::storage::is_system_calendar(&cal.href) {
                continue;
            }
            if contains_ignore_case(&cal.name, &query_clean) {
                matches.push(cal.clone());
            }
        }

        matches.sort_by(|a, b| {
            let a_starts = starts_with_ignore_case(&a.name, &query_clean);
            let b_starts = starts_with_ignore_case(&b.name, &query_clean);

            let count_a = store.calendars.get(&a.href).map_or(0, |m| m.len());
            let count_b = store.calendars.get(&b.href).map_or(0, |m| m.len());

            b_starts
                .cmp(&a_starts)
                .then_with(|| count_b.cmp(&count_a))
                .then_with(|| a.name.cmp(&b.name))
        });

        matches.truncate(10);

        let suggestions: Vec<_> = matches
            .into_iter()
            .map(|c| Suggestion {
                replacement: format!("{}{}", original_prefix, quote_value(&c.name)),
                display: c.name.clone(),
                description: String::new(),
            })
            .collect();

        if !suggestions.is_empty() {
            return Some((start..end, suggestions));
        }
    }

    // 4. Status filters (is:...) and presence filters (has:...)
    if lower.starts_with("is:")
        || lex
            .search_prefix
            .iter()
            .any(|p| !p.is_empty() && lower.starts_with(p))
        || lex
            .search_has_prefix
            .iter()
            .any(|p| !p.is_empty() && lower.starts_with(p.as_str()))
    {
        // Candidates are the values the matcher accepts: the lexicon's
        // `is:*` alias lists (defaults plus configured/localized overrides)
        // and the pinned exact token, in the order the filters are documented.
        let mut seen: HashSet<String> = HashSet::new();
        let mut candidates: Vec<(String, String)> = Vec::new();
        for (list, description) in [
            (&lex.search_is_done, "Done"),
            (&lex.search_is_started, "Started (in process)"),
            (&lex.search_is_ongoing, "Started (in process)"),
            (&lex.search_is_active, "Not done"),
            (&lex.search_is_ready, "Ready (not blocked)"),
            (&lex.search_is_blocked, "Blocked"),
            (&lex.search_is_note, "Note"),
            (&lex.search_is_page, "Wiki page"),
            (&lex.search_is_flat, "Flat document"),
            (&lex.search_is_permanent, "Permanent tracker"),
            (&lex.search_is_canceled, "Canceled"),
            (&lex.search_is_recurrent, "Recurring"),
        ] {
            for value in list {
                if seen.insert(value.clone()) {
                    candidates.push((value.clone(), description.to_string()));
                }
            }
        }
        // `is:pinned` is an exact token rather than an alias list; the exact
        // map is a HashMap, so sort its pinned keys to keep the order
        // deterministic, and slot them in where the matcher checks them.
        let mut pinned: Vec<&String> = lex
            .exact
            .iter()
            .filter(|(_, token)| **token == crate::model::parser::ExactToken::IsPinned)
            .map(|(value, _)| value)
            .collect();
        pinned.sort();
        for value in pinned {
            if seen.insert(value.clone()) {
                candidates.push((value.clone(), "Pinned".to_string()));
            }
        }
        for value in &lex.search_is_archived {
            if seen.insert(value.clone()) {
                candidates.push((value.clone(), "Archived".to_string()));
            }
        }
        for (list, description) in [
            (&lex.search_has_url, "Has a URL/link"),
            (&lex.search_has_desc, "Has a description"),
            (&lex.search_has_reminder, "Has a reminder"),
            (&lex.search_has_due, "Has a due date"),
            (&lex.search_has_start, "Has a start date"),
            (&lex.search_has_dep, "Has dependencies"),
            (&lex.search_has_time, "Has tracked time"),
            (&lex.search_has_subtasks, "Has subtasks"),
            (&lex.search_has_parent, "Has a parent"),
        ] {
            for value in list {
                if seen.insert(value.clone()) {
                    candidates.push((value.clone(), description.to_string()));
                }
            }
        }

        let suggestions: Vec<Suggestion> = candidates
            .into_iter()
            .filter(|(value, _)| starts_with_ignore_case(value, &lower))
            .map(|(value, description)| Suggestion {
                replacement: value.clone(),
                display: value,
                description,
            })
            .collect();

        if !suggestions.is_empty() {
            return Some((start..end, suggestions));
        }
    }

    // 4b. Date operators in the search bar (@today, ^next week, due:..., ...).
    // `@@` is the location prefix, handled above; bare `@`/`^` are dates.
    if for_search {
        let date_op = if lower.starts_with("@@") {
            None
        } else if let Some(stripped) = lower.strip_prefix('@') {
            Some(("@", stripped.to_string()))
        } else if let Some(stripped) = lower.strip_prefix('^') {
            Some(("^", stripped.to_string()))
        } else if let Some((kind, _, rem)) = lex.extract_prefix(&word, &lower)
            && (kind == PrefixToken::Due || kind == PrefixToken::Start)
        {
            Some((&word[..word.len() - rem.len()], rem.to_lowercase()))
        } else {
            None
        };
        if let Some((prefix_str, rem)) = date_op {
            let mut cands: Vec<String> = lex
                .exact
                .iter()
                .filter(|(k, tok)| {
                    matches!(
                        tok,
                        crate::model::parser::ExactToken::Today
                            | crate::model::parser::ExactToken::Tomorrow
                            | crate::model::parser::ExactToken::Yesterday
                            | crate::model::parser::ExactToken::Now
                            | crate::model::parser::ExactToken::Next
                            | crate::model::parser::ExactToken::In
                            | crate::model::parser::ExactToken::Weekday(_)
                            | crate::model::parser::ExactToken::Month(_)
                    ) && starts_with_ignore_case(k, &rem)
                })
                .map(|(k, _)| k.clone())
                .collect();
            cands.sort();
            let suggestions: Vec<Suggestion> = cands
                .into_iter()
                .map(|c| Suggestion {
                    replacement: format!("{}{}", prefix_str, c),
                    display: format!("{}{}", prefix_str, c),
                    description: String::new(),
                })
                .collect();
            if !suggestions.is_empty() {
                return Some((start..end, suggestions));
            }
        }
    }

    // 5. Dependencies, Relations, Parents & WikiLinks (creation/editing only)
    let mut is_task_lookup = false;
    let mut orig_prefix = "";
    let mut search_query = "";
    let mut is_wiki = false;

    if !for_search && let Some(stripped) = word.strip_prefix("[[") {
        // A completed [[wiki link]] is followed or created through the
        // context banner, not autocompleted. Without this, re-applying a
        // suggestion would keep the cursor inside the finished link and
        // trigger the same suggestions again.
        if stripped.ends_with("]]") {
            return None;
        }
        is_task_lookup = true;
        is_wiki = true;
        orig_prefix = "[[";
        search_query = stripped.trim_end_matches("]]");
    } else if !for_search
        && let Some((kind, _, rem_original)) = lex.extract_prefix(&word, &lower)
        && (kind == PrefixToken::Dependency
            || kind == PrefixToken::Rel
            || kind == PrefixToken::Parent)
    {
        is_task_lookup = true;
        orig_prefix = &word[..word.len() - rem_original.len()];
        search_query = rem_original;
    }

    if is_task_lookup {
        let query_clean = crate::model::parser::strip_quotes(search_query).to_lowercase();

        if !query_clean.is_empty() {
            let mut matches = Vec::new();
            for (href, map) in &store.calendars {
                // Only suggest tasks from collections the user can currently
                // see, so hidden collections never leak their summaries.
                if !visible_hrefs.iter().any(|v| v == href) {
                    continue;
                }
                for t in map.values() {
                    if t.status.is_done() || t.calendar_href == crate::storage::LOCAL_TRASH_HREF {
                        continue;
                    }
                    if contains_ignore_case(&t.summary, &query_clean)
                        || starts_with_ignore_case(&t.uid, &query_clean)
                    {
                        matches.push(t.clone());
                    }
                }
            }

            matches.sort_by(|a, b| {
                let a_starts = starts_with_ignore_case(&a.summary, &query_clean);
                let b_starts = starts_with_ignore_case(&b.summary, &query_clean);
                b_starts
                    .cmp(&a_starts)
                    .then_with(|| a.summary.cmp(&b.summary))
            });
            matches.dedup_by(|a, b| a.uid == b.uid);
            matches.truncate(10);

            // Two visible tasks can share a summary. A plain `parent:"sum"`
            // reference would then be ambiguous at save time, so mark those
            // rows with their collection name and insert their short UID,
            // which resolves uniquely.
            let duplicate_summaries: HashSet<String> = {
                let mut counts: HashMap<String, usize> = HashMap::new();
                for t in &matches {
                    *counts.entry(t.summary.to_lowercase()).or_default() += 1;
                }
                counts
                    .into_iter()
                    .filter(|(_, count)| *count > 1)
                    .map(|(summary, _)| summary)
                    .collect()
            };

            let suggestions: Vec<_> = matches
                .into_iter()
                .map(|t| {
                    let is_duplicate = duplicate_summaries.contains(&t.summary.to_lowercase());
                    // Only prefix tokens (`dep:`/`rel:`/`parent:`) accept a
                    // short UID; wiki links must keep their title.
                    let needs_uid = !is_wiki && is_duplicate && t.uid.len() >= 8;
                    let display = if is_duplicate {
                        let collection = calendars
                            .iter()
                            .find(|c| c.href == t.calendar_href)
                            .map(|c| c.name.as_str())
                            .unwrap_or(&t.calendar_href);
                        format!("{} — {}", t.summary, collection)
                    } else {
                        t.summary.clone()
                    };
                    Suggestion {
                        replacement: if is_wiki {
                            format!("{}{}]]", orig_prefix, t.summary)
                        } else if needs_uid {
                            format!("{}{}", orig_prefix, &t.uid[..8])
                        } else {
                            format!("{}{}", orig_prefix, quote_value(&t.summary))
                        },
                        display,
                        description: String::new(),
                    }
                })
                .collect();

            if !suggestions.is_empty() {
                return Some((start..end, suggestions));
            }
        }
    }

    None
}

/// First localized spelling of the `leave` keyword (e.g. "quitter" in French),
/// falling back to the English default.
fn localized_leave_word() -> String {
    let t = rust_i18n::t!("parser_leave");
    let first = t.split(',').next().unwrap_or("leave").trim();
    if first.is_empty() {
        "leave".to_string()
    } else {
        first.to_string()
    }
}

const RADIUS_PRESETS: [&str; 4] = ["100m", "300m", "500m", "1000m"];

/// Modifier suggestions for a location-reminder word (`rem:@@place...`, with
/// `rem_prefix` = "rem:@@" and `prefix_len` its byte length in `word`).
///
/// When the place part is a known location and no `:` modifier follows yet,
/// returns `:leave`/`:Nm` variants followed by any longer location matches
/// (the exact match itself is a no-op and is dropped). When a modifier is
/// being typed after `:`, completes it. Returns None when there is nothing
/// useful to add, leaving the plain location suggestions in place.
fn location_reminder_modifier_suggestions(
    word: &str,
    rem_prefix: &str,
    prefix_len: usize,
    known_locs: &HashSet<String>,
    loc_suggestions: &[Suggestion],
) -> Option<Vec<Suggestion>> {
    let q = &word[prefix_len..];
    let segments = split_colon_respecting_quotes(q);
    let loc_part = segments.first()?.trim();
    if loc_part.is_empty() {
        return None;
    }
    let pieces: Vec<&str> = loc_part
        .split('|')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    if pieces.is_empty() {
        return None;
    }
    let leave_word = localized_leave_word();
    let leave_lower = leave_word.to_lowercase();

    let mut mods: Vec<Suggestion> = Vec::new();
    if segments.len() == 1 {
        // No modifier yet: only offer modifiers once the whole place list is known.
        let all_known = pieces
            .iter()
            .all(|p| known_locs.contains(&strip_quotes(p).to_lowercase()));
        if !all_known {
            return None;
        }
        let base = format!(
            "{}{}",
            rem_prefix,
            pieces
                .iter()
                .map(|p| quote_value(&strip_quotes(p)))
                .collect::<Vec<_>>()
                .join("|")
        );
        mods.push(Suggestion {
            replacement: format!("{}:{}", base, leave_word),
            display: format!("{}:{}", base, leave_word),
            description: "fire on leaving the place".to_string(),
        });
        for r in RADIUS_PRESETS {
            mods.push(Suggestion {
                replacement: format!("{}:{}", base, r),
                display: format!("{}:{}", base, r),
                description: format!("fire within {} of the place", r),
            });
        }
        // Drop the no-op exact-match location suggestion, keep longer matches.
        let mut rest: Vec<Suggestion> = loc_suggestions
            .iter()
            .filter(|s| s.replacement != base)
            .cloned()
            .collect();
        mods.append(&mut rest);
        return Some(mods);
    }

    // A `:` modifier is being typed: complete or append after it.
    let last = segments.last().unwrap();
    let last_lower = last.trim().to_lowercase();
    let prev = &segments[1..segments.len() - 1];
    let has_leave =
        last_lower == leave_lower || prev.iter().any(|s| s.trim().to_lowercase() == leave_lower);
    let has_radius = parse_meters(last).is_some() || prev.iter().any(|s| parse_meters(s).is_some());
    let last_is_complete = last_lower == leave_lower || parse_meters(last).is_some();
    // A complete trailing modifier is kept; a partial one is replaced.
    let (head, sep) = if last_is_complete {
        (word.to_string(), ":")
    } else {
        (word[..word.len() - last.len()].to_string(), "")
    };
    if !has_leave {
        let matches = if last_is_complete {
            true
        } else {
            last_lower.is_empty() || leave_lower.starts_with(&last_lower)
        };
        if matches {
            mods.push(Suggestion {
                replacement: format!("{}{}{}", head, sep, leave_word),
                display: format!("{}{}{}", head, sep, leave_word),
                description: "fire on leaving the place".to_string(),
            });
        }
    }
    if !has_radius {
        for r in RADIUS_PRESETS {
            let matches = if last_is_complete {
                true
            } else {
                last_lower.is_empty() || (r.starts_with(&last_lower) && r != last_lower)
            };
            if matches {
                mods.push(Suggestion {
                    replacement: format!("{}{}{}", head, sep, r),
                    display: format!("{}{}{}", head, sep, r),
                    description: format!("fire within {} of the place", r),
                });
            }
        }
    }
    if mods.is_empty() { None } else { Some(mods) }
}
