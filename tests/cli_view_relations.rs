// SPDX-License-Identifier: GPL-3.0-or-later
//! `cfait view` lists the tasks linked to the shown one.
use cfait::cli::relation_lines;
use cfait::context::TestContext;
use cfait::model::{Task, TaskStatus};
use cfait::store::TaskStore;
use std::collections::HashMap;
use std::sync::Arc;

fn task(uid: &str) -> Task {
    let mut t = Task::new(&format!("summary of {uid}"), &HashMap::new(), None);
    t.uid = uid.to_string();
    t.calendar_href = "cal".to_string();
    t
}

#[test]
fn relation_lines_show_every_link_in_both_directions() {
    rust_i18n::set_locale("en");
    let mut shown = task("shown");
    shown.parent_uid = Some("parent".to_string());
    shown.dependencies = vec!["blocker".to_string(), "missing".to_string()];
    shown.related_to = vec!["target".to_string()];
    let mut blocker = task("blocker");
    blocker.status = TaskStatus::Completed;
    let mut waiting = task("waiting");
    waiting.dependencies = vec!["shown".to_string()];
    let mut source = task("source");
    source.related_to = vec!["shown".to_string()];

    let mut store = TaskStore::new(Arc::new(TestContext::new()));
    store.insert(
        "cal".to_string(),
        vec![
            shown.clone(),
            task("parent"),
            blocker,
            task("target"),
            waiting,
            source,
        ],
    );

    assert_eq!(
        relation_lines(&store, &shown),
        [
            "Parent:",
            "  [ ] parent  summary of parent",
            "[Blocked by]:",
            "  [x] blocker  summary of blocker",
            "  [ ] missing  Unknown task",
            "Blocking:",
            "  [ ] waiting  summary of waiting",
            "[Related to]:",
            "  [ ] target  summary of target",
            "[Related from]:",
            "  [ ] source  summary of source",
        ]
    );
    let parent = store.get_task_ref("parent").unwrap();
    assert!(relation_lines(&store, parent).is_empty());
}
