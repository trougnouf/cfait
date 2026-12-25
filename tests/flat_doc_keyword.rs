// SPDX-License-Identifier: GPL-3.0-or-later
//! `is:flat` / `is:doc` keyword: a VTODO whose description is parsed like a
//! VJOURNAL — Markdown headers and plain list items stay as document text
//! instead of being extracted into subtasks (checkbox items still are).
use cfait::config::{PausedSortBehavior, SortPreset};
use cfait::context::TestContext;
use cfait::model::{CalendarListEntry, Task};
use cfait::store::{FilterOptions, SyncTreeOptions, TaskListItem, TaskStore};
use chrono::NaiveTime;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

fn make_store() -> TaskStore {
    let ctx = Arc::new(TestContext::new());
    TaskStore::new(ctx)
}

fn calendars() -> Vec<CalendarListEntry> {
    vec![CalendarListEntry {
        name: "Local".to_string(),
        href: "local://default".to_string(),
        color: None,
        supports_vjournal: Some(true),
        supports_vevent: Some(true),
    }]
}

fn children_of(store: &TaskStore, parent: &str) -> Vec<Task> {
    store
        .calendars
        .values()
        .flat_map(|m| m.values())
        .filter(|t| t.parent_uid.as_deref() == Some(parent))
        .cloned()
        .collect()
}

#[test]
fn flat_keyword_parses_and_roundtrips() {
    let aliases = HashMap::new();

    let t = Task::new("Trip planning is:flat", &aliases, None);
    assert!(t.flat);
    assert!(!t.is_journal, "is:flat must stay a VTODO");
    assert!(!t.is_note, "is:flat does not imply is:note");
    assert_eq!(t.summary, "Trip planning");

    let t_doc = Task::new("Trip planning is:doc", &aliases, None);
    assert!(t_doc.flat, "is:doc is an alias of is:flat");
    assert_eq!(t_doc.summary, "Trip planning");

    // The token round-trips through the smart string.
    let smart = t.to_smart_string();
    assert!(smart.contains("is:flat"), "smart string: {smart}");
    let reparsed = Task::new(&smart, &aliases, None);
    assert!(reparsed.flat);
    assert_eq!(reparsed.summary, "Trip planning");

    // Deleting the token unflattens the task.
    let mut t_unflat = t.clone();
    t_unflat.apply_smart_input("Trip planning", &aliases, None);
    assert!(!t_unflat.flat);

    // The literal words are special tokens (escaped when kept as text).
    assert!(cfait::model::parser::is_special_token("is:flat"));
    assert!(cfait::model::parser::is_special_token("is:doc"));
}

#[test]
fn flat_doc_keeps_headers_and_lists_as_prose() {
    let md = "# Trip notes\nSome prose.\n- Water the tomatoes\n- [ ] Book the campsite";
    let mut media = HashMap::new();

    // Flat-document parsing (journal rules): only the checkbox item extracts.
    let (clean, extracted) = cfait::model::extractor::extract_markdown_tasks(md, true, &mut media);
    assert_eq!(
        extracted.len(),
        1,
        "only the checkbox item is extracted: {extracted:?}"
    );
    assert_eq!(extracted[0].raw_text, "Book the campsite");
    assert!(
        clean.contains("# Trip notes"),
        "header stays prose: {clean}"
    );
    assert!(
        clean.contains("- Water the tomatoes"),
        "plain list item stays prose: {clean}"
    );
    assert!(
        clean.contains("<!-- uid:"),
        "the extracted child leaves a shadow line: {clean}"
    );

    // Plain parsing shreds the header and the plain list item into subtasks.
    let mut media_plain = HashMap::new();
    let (_clean_plain, extracted_plain) =
        cfait::model::extractor::extract_markdown_tasks(md, false, &mut media_plain);
    assert_eq!(
        extracted_plain.len(),
        3,
        "plain parsing extracts header, list item and checkbox: {extracted_plain:?}"
    );
    assert!(
        extracted_plain
            .iter()
            .any(|e| e.raw_text == "Trip notes" && e.is_note)
    );
    assert!(
        extracted_plain
            .iter()
            .any(|e| e.raw_text == "Water the tomatoes")
    );
}

#[test]
fn flat_stored_description_keeps_shadows() {
    let desc = "Prose\n- [ ] Child <!-- uid:abc-123 -->";
    assert_eq!(
        cfait::model::extractor::stored_description(desc, true),
        desc,
        "a flat document keeps its shadow lines"
    );
    assert_eq!(
        cfait::model::extractor::stored_description(desc, false),
        "Prose",
        "a plain task stores prose only"
    );
}

#[test]
fn has_extractable_subtasks_respects_flat_docs() {
    let prose_only = "# Header\n- plain item\njust text";
    assert!(!cfait::model::extractor::has_extractable_subtasks(
        prose_only, true
    ));
    assert!(cfait::model::extractor::has_extractable_subtasks(
        prose_only, false
    ));
    assert!(cfait::model::extractor::has_extractable_subtasks(
        "# Header\n- [ ] real task",
        true
    ));
}

#[test]
fn nested_flat_line_scopes_its_subtree() {
    let md = "- [ ] Project\n    - Doc is:flat\n        # Notes\n        - plain item\n    - [ ] Real child";
    let mut media = HashMap::new();
    let (_, extracted) = cfait::model::extractor::extract_markdown_tasks(md, false, &mut media);

    assert_eq!(
        extracted.len(),
        3,
        "Project, Doc and Real child: {extracted:?}"
    );
    let doc = &extracted[1];
    assert_eq!(doc.raw_text, "Doc is:flat");
    let doc_task = Task::new(&doc.raw_text, &HashMap::new(), None);
    assert!(doc_task.flat, "the nested line parses as a flat doc");
    assert_eq!(doc_task.summary, "Doc");
    assert!(
        doc.description.contains("# Notes"),
        "the header under the flat line stays prose: {:?}",
        doc.description
    );
    assert!(
        doc.description.contains("- plain item"),
        "the plain list item under the flat line stays prose: {:?}",
        doc.description
    );

    let real_child = &extracted[2];
    assert_eq!(real_child.raw_text, "Real child");
    assert_eq!(
        real_child.parent_uid.as_deref(),
        Some(extracted[0].uid.as_str()),
        "the checkbox child stays a sibling of the flat doc, not nested under it"
    );
}

#[test]
fn sync_tree_from_markdown_parses_flat_root_as_document() {
    let mut store = make_store();
    let aliases = HashMap::new();

    let mut root = Task::new("Garden plans is:flat", &aliases, None);
    root.uid = "flat-1".to_string();
    root.calendar_href = "local://default".to_string();
    root.description = "Spring notes:\n# Tasks\n- Water the tomatoes".to_string();
    store.add_task(root);

    let cals = calendars();
    let opts = SyncTreeOptions {
        aliases: &aliases,
        default_reminder_time: None,
        trash_retention_days: 30,
        calendars: &cals,
    };

    // The tree editor serializes the flat task with its checkbox line; the
    // description body follows indented.
    let md = cfait::model::extractor::serialize_task_tree(&store, "flat-1", &cals, false);
    assert!(
        md.starts_with("- [ ] Garden plans is:flat"),
        "a flat task keeps its checkbox line:\n{md}"
    );

    let (actions, warnings, _mints) = store
        .sync_tree_from_markdown("flat-1", &md, &opts, false, true)
        .unwrap();
    assert!(warnings.is_empty());
    assert!(
        actions.is_empty(),
        "re-syncing an unchanged flat tree is a no-op: {actions:?}"
    );

    let root_after = store.get_task_ref("flat-1").unwrap();
    assert!(
        root_after.flat,
        "the is:flat token from the root line re-parses"
    );
    assert_eq!(
        root_after.description, "Spring notes:\n# Tasks\n- Water the tomatoes",
        "headers and plain list items stay prose in the stored description"
    );
    assert!(
        children_of(&store, "flat-1").is_empty(),
        "no subtasks are shredded out of the document"
    );

    // An explicit checkbox line still becomes a child, and its shadow line
    // stays in the document.
    let md_with_child = format!("{md}\n  - [ ] Buy seeds <!-- uid:child-1 -->\n");
    let (actions, warnings, _mints) = store
        .sync_tree_from_markdown("flat-1", &md_with_child, &opts, false, true)
        .unwrap();
    assert!(warnings.is_empty());
    assert!(
        actions
            .iter()
            .any(|a| matches!(a, cfait::journal::Action::Create(t) if t.uid == "child-1")),
        "the checkbox line creates a child: {actions:?}"
    );

    let children = children_of(&store, "flat-1");
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].summary, "Buy seeds");
    assert!(!children[0].is_note);

    let root_after = store.get_task_ref("flat-1").unwrap();
    assert!(
        root_after
            .description
            .contains("- [ ] Buy seeds <!-- uid:child-1 -->"),
        "the child's shadow line stays in the document: {:?}",
        root_after.description
    );

    // Round-trip: the re-serialized tree re-syncs to no actions.
    let md2 = cfait::model::extractor::serialize_task_tree(&store, "flat-1", &cals, false);
    let (actions2, warnings2, _mints2) = store
        .sync_tree_from_markdown("flat-1", &md2, &opts, false, true)
        .unwrap();
    assert!(warnings2.is_empty());
    assert!(
        actions2.is_empty(),
        "the flat tree round-trip is idempotent: {actions2:?}"
    );
}

#[test]
fn search_is_flat_matches_flat_tasks_only() {
    let store = make_store();
    let aliases = HashMap::new();

    let flat = Task::new("Garden plans is:flat", &aliases, None);
    let flat_doc = Task::new("Garden plans is:doc", &aliases, None);
    let plain = Task::new("Garden plans", &aliases, None);
    let page = Task::new("Garden plans is:page", &aliases, None);

    assert!(flat.matches_search_term("is:flat", &store));
    assert!(flat.matches_search_term("is:doc", &store));
    assert!(flat_doc.matches_search_term("is:flat", &store));
    assert!(!plain.matches_search_term("is:flat", &store));
    assert!(plain.matches_search_term("-is:flat", &store));
    assert!(
        !page.matches_search_term("is:flat", &store),
        "journal pages are matched by is:page, not is:flat"
    );
    assert!(page.matches_search_term("is:page", &store));
}

#[test]
fn ics_roundtrip_preserves_flat() {
    let aliases = HashMap::new();
    let mut t = Task::new("Garden plans is:flat", &aliases, None);
    t.uid = "flat-ics".to_string();

    let ics = t.to_ics().unwrap();
    assert!(
        ics.contains("BEGIN:VTODO"),
        "a flat task stays a VTODO:\n{ics}"
    );
    assert!(!ics.contains("BEGIN:VJOURNAL"));
    assert!(
        ics.contains("X-CFAIT-FLAT:TRUE"),
        "flat flag is stored:\n{ics}"
    );

    let parsed = Task::from_ics(&ics, "etag".into(), "href".into(), "cal".into()).unwrap();
    assert!(parsed.flat);
    assert!(!parsed.is_journal);
    assert_eq!(parsed.summary, "Garden plans");
}

#[test]
fn flat_task_extracts_transient_description_metadata() {
    let aliases = HashMap::new();
    let mut t = Task::new("Garden plans is:flat", &aliases, None);
    t.description = "Ideas for #gardening at @@home".to_string();
    t.extract_transient_metadata(&aliases);
    assert!(
        t.transient_desc_tags.contains(&"gardening".to_string()),
        "tags in a flat document body surface transiently: {:?}",
        t.transient_desc_tags
    );
    assert!(
        t.transient_desc_locs.contains(&"home".to_string()),
        "locations in a flat document body surface transiently: {:?}",
        t.transient_desc_locs
    );
    assert_eq!(
        t.cached_has_subtasks,
        Some(false),
        "a prose-only flat document has no extractable subtasks"
    );
}

#[test]
fn page_converted_to_flat_becomes_a_togglable_task() {
    // Regression: swapping `is:page` for `is:flat` on a page line must turn
    // the VJOURNAL into a flat VTODO (a togglable task). The `is:page` token
    // must not come back on the next serialization.
    let mut store = make_store();
    let aliases = HashMap::new();

    let mut root = Task::new("House project", &aliases, None);
    root.uid = "root-1".to_string();
    root.calendar_href = "local://default".to_string();
    store.add_task(root);

    let mut page = Task::new("(indoor) finitions is:page", &aliases, None);
    page.uid = "page-1".to_string();
    page.calendar_href = "local://default".to_string();
    page.parent_uid = Some("root-1".to_string());
    page.description = "Plaster, paint, and the skirting boards.".to_string();
    store.add_task(page);

    let cals = calendars();
    let opts = SyncTreeOptions {
        aliases: &aliases,
        default_reminder_time: None,
        trash_retention_days: 30,
        calendars: &cals,
    };

    // The tree editor shows the page as a bullet carrying its is:page token.
    let md = cfait::model::extractor::serialize_task_tree(&store, "root-1", &cals, false);
    assert!(
        md.contains("(indoor) finitions is:page"),
        "the page serializes with its is:page token:\n{md}"
    );

    // The user swaps is:page for is:flat to make it a togglable task.
    let edited = md.replace("is:page", "is:flat");
    let (actions, warnings, _mints) = store
        .sync_tree_from_markdown("root-1", &edited, &opts, false, true)
        .unwrap();
    assert!(warnings.is_empty());
    assert!(
        actions
            .iter()
            .any(|a| matches!(a, cfait::journal::Action::Update(t) if t.uid == "page-1")),
        "the swap must record an update for the page: {actions:?}"
    );

    let after = store.get_task_ref("page-1").unwrap();
    assert!(
        !after.is_journal,
        "swapping is:page for is:flat must clear the page state (is_journal={})",
        after.is_journal
    );
    assert!(after.flat, "the task must become a flat document");
    assert!(
        after.status == cfait::model::TaskStatus::NeedsAction,
        "a flat task is an actionable, togglable VTODO"
    );

    // The smart string must round-trip as a flat task, never a page.
    let smart = after.to_smart_string();
    assert!(
        !smart.contains("is:page"),
        "no is:page token may remain: {smart}"
    );
    assert!(
        smart.contains("is:flat"),
        "the is:flat token must remain: {smart}"
    );

    // And it must serialize as a VTODO, not a VJOURNAL.
    let ics = after.to_ics().unwrap();
    assert!(
        ics.contains("BEGIN:VTODO"),
        "a converted page stays a VTODO:\n{ics}"
    );
    assert!(!ics.contains("BEGIN:VJOURNAL"));
}

/// The rows the task list would render for `search`: `(summary, depth)` for
/// every task row, in display order. Group headers are skipped.
fn task_list_rows(
    store: &TaskStore,
    cals: &[CalendarListEntry],
    search: &str,
) -> Vec<(String, usize)> {
    let empty = HashSet::new();
    let no_aliases = HashMap::new();
    let res = store.filter(FilterOptions {
        active_cal_href: None,
        hidden_calendars: &empty,
        calendars: cals,
        selected_categories: &empty,
        selected_locations: &empty,
        match_all_categories: false,
        search_term: search,
        hide_completed_global: false,
        hide_fully_completed_tags: false,
        hide_aliases_in_sidebar: false,
        cutoff_date: None,
        min_duration: None,
        max_duration: None,
        include_unset_duration: true,
        urgent_days: 1,
        urgent_prio: 1,
        default_priority: 5,
        start_grace_period_days: 1,
        sort_standard_by_priority: false,
        sort_preset: SortPreset::default(),
        expanded_done_groups: &empty,
        expanded_tags: &empty,
        expanded_locations: &empty,
        max_done_roots: usize::MAX,
        max_done_subtasks: usize::MAX,
        tag_aliases: &no_aliases,
        search_collapsed_tasks: &empty,
        focused_task_uid: None,
        paused_sort_behavior: PausedSortBehavior::default(),
        sort_tiebreak_recent: false,
        default_reminder_time: NaiveTime::from_hms_opt(8, 0, 0).unwrap(),
    });
    res.items
        .iter()
        .filter_map(|item| {
            if let TaskListItem::Task(t) = item {
                Some((t.summary.clone(), t.depth))
            } else {
                None
            }
        })
        .collect()
}

/// A flat document (journal page or is:flat/is:doc task) keeps its headers and
/// plain list items as prose in the description. Searching it in the task list
/// must not surface those lines as sub-items: the only rows are the document
/// itself and the checkbox tasks it genuinely contains. This is the contract
/// the inline-description preview relies on (it is suppressed for flat docs,
/// see `is_flat_doc`), so a regression that shreds the document into real
/// children would show up here.
#[test]
fn flat_doc_headers_and_lists_are_not_task_list_subitems() {
    let aliases = HashMap::new();
    let cals = calendars();

    // A document body with a header, plain list items, prose and one real
    // checkbox task.
    let body =
        "Intro prose.\n## Section One\n- item one\n- item two\n## Section Two\n- [ ] a real task";

    for (title, search) in [
        ("Garden page is:page", "Garden page"),
        ("Garden notes is:flat", "Garden notes"),
    ] {
        // A fresh store per document keeps the task-list assertions isolated.
        let mut store = make_store();
        let mut doc = Task::new(title, &aliases, None);
        doc.calendar_href = "local://default".to_string();
        let doc_uid = doc.uid.clone();
        let doc_summary = doc.summary.clone();

        let mut media = HashMap::new();
        let (clean_desc, extracted) =
            cfait::model::extractor::extract_markdown_tasks(body, doc.is_flat_doc(), &mut media);
        doc.description =
            cfait::model::extractor::stored_description(&clean_desc, doc.is_flat_doc());
        doc.inline_media = media;
        store.add_task(doc.clone());
        for ext in &extracted {
            let mut sub = Task::new(&ext.raw_text, &aliases, None);
            sub.uid = ext.uid.clone();
            sub.parent_uid = Some(ext.parent_uid.clone().unwrap_or_else(|| doc_uid.clone()));
            sub.calendar_href = "local://default".to_string();
            store.add_task(sub);
        }

        // The document is a flat doc: the preview suppression keys off this.
        assert!(doc.is_flat_doc(), "{title} must be a flat document");

        // Only the checkbox item is a real child; the header and the plain
        // list items stay prose and are never shredded into children.
        let kids = children_of(&store, &doc_uid);
        assert_eq!(
            kids.len(),
            1,
            "{title}: only the checkbox task is a child: {kids:?}"
        );
        assert_eq!(kids[0].summary, "a real task");

        // Searching the task list shows the document and its one real child,
        // nothing else: no header or plain list item row.
        let rows = task_list_rows(&store, &cals, search);
        assert!(
            rows.iter().any(|(s, d)| s == &doc_summary && *d == 0),
            "{title}: the document itself must appear as a top-level row: {rows:?}"
        );
        let sub_rows: Vec<_> = rows.iter().filter(|(_, d)| *d > 0).cloned().collect();
        assert_eq!(
            sub_rows,
            vec![("a real task".to_string(), 1)],
            "{title}: only the checkbox child may appear as a sub-item: {rows:?}"
        );
    }
}

/// Regression: a journal page (or is:flat task) whose body *mentions* the
/// flat-document tokens in prose — backticked `is:note` / `is:page` /
/// `is:flat` in a syntax write-up, or a mid-line `<!-- uid:abc-123 -->`
/// example — must not be shredded into note subtasks. Only real checkboxes,
/// genuine end-of-line uid tags, and whole-word tokens mark a line as a
/// subtask; a search then shows the page and its real children only.
#[test]
fn flat_doc_prose_menting_tokens_is_not_shredded() {
    let mut store = make_store();
    let aliases = HashMap::new();

    let mut page = Task::new("Garden syntax notes is:page", &aliases, None);
    page.calendar_href = "local://default".to_string();
    let page_uid = page.uid.clone();
    let page_summary = page.summary.clone();
    store.add_task(page);

    // A syntax write-up pasted into the page: it mentions every token in
    // backticks and shows a mid-line uid tag example, the way a spec does.
    let body = [
        "Writing tasks down:",
        "- **Primitives:** `is:done`, `is:note`, `is:page`, `is:journal`, `is:flat` and `is:doc` are the state tokens.",
        "- **Round-trip UIDs:** each line may carry a `<!-- uid:abc-123 -->` comment, e.g. `- [ ] Buy seeds <!-- uid:abc-123 -->`.",
        "- **Context:** a line tagged `is:page` always becomes a sub-page, whether typed in the task or the journal tab.",
        "- [ ] Water the tomatoes",
        "- Compost notes is:page",
    ]
    .join("\n");

    let cals = calendars();
    let opts = SyncTreeOptions {
        aliases: &aliases,
        default_reminder_time: None,
        trash_retention_days: 30,
        calendars: &cals,
    };

    // The journal editor save: the buffer is the document body, synced with
    // the page's own is_journal flag (document view).
    let (actions, warnings, _mints) = store
        .sync_tree_from_markdown(&page_uid, &body, &opts, true, false)
        .unwrap();
    assert!(warnings.is_empty());

    // Only the checkbox line and the whole-word is:page line become
    // children; the prose lines that merely mention tokens stay in the
    // document.
    let kids = children_of(&store, &page_uid);
    let mut summaries: Vec<_> = kids.iter().map(|t| t.summary.clone()).collect();
    summaries.sort();
    assert_eq!(
        summaries,
        vec![
            "Compost notes".to_string(),
            "Water the tomatoes".to_string()
        ],
        "only the checkbox task and the sub-page are children: {actions:?}"
    );
    assert!(
        kids.iter().all(|t| !t.is_note),
        "no prose line becomes a note child: {summaries:?}"
    );

    // The document keeps the prose verbatim, shadows included.
    let page_after = store.get_task_ref(&page_uid).unwrap();
    assert!(
        page_after.description.contains("`is:note`"),
        "the backticked token mention stays prose: {:?}",
        page_after.description
    );
    assert!(
        page_after
            .description
            .contains("e.g. `- [ ] Buy seeds <!-- uid:abc-123 -->`"),
        "the mid-line uid example stays prose: {:?}",
        page_after.description
    );

    // Searching the task list shows the page and its two real children
    // only: no note row for a prose line.
    let rows = task_list_rows(&store, &cals, &page_summary);
    let mut sub_rows: Vec<_> = rows.iter().filter(|(_, d)| *d > 0).cloned().collect();
    sub_rows.sort();
    assert_eq!(
        sub_rows,
        vec![
            ("Compost notes".to_string(), 1),
            ("Water the tomatoes".to_string(), 1),
        ],
        "only the real children may appear as sub-items: {rows:?}"
    );

    // Re-syncing the unchanged document is a no-op (idempotent round-trip):
    // the journal editor reloads the document view and saves it back.
    let md = cfait::model::extractor::serialize_journal_document(&store, &page_uid, &cals);
    let (actions2, warnings2, _mints2) = store
        .sync_tree_from_markdown(&page_uid, &md, &opts, true, false)
        .unwrap();
    assert!(warnings2.is_empty());
    assert!(
        actions2.is_empty(),
        "re-syncing an unchanged page is a no-op: {actions2:?}"
    );
}
