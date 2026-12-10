// SPDX-License-Identifier: GPL-3.0-or-later
//! Typing past the bottom of the journal editor scrolls the editor so the
//! caret (and the text being typed) stays visible, instead of staying hidden
//! below the viewport until a manual scroll.
#![cfg(feature = "gui")]

use cfait::gui::message::Message;
use cfait::gui::state::{GuiApp, SidebarMode};
use cfait::gui::update;
use cfait::gui::update::common::journal_editor_visible_lines;
use iced::widget::text_editor::{Action, Content, Edit};

fn app_with_journal() -> GuiApp {
    let mut app = GuiApp {
        sidebar_mode: SidebarMode::Journal,
        ..Default::default()
    };
    app.set_journal_editor_content(Content::new());
    app
}

fn type_enter(app: &mut GuiApp) {
    let _ = update::update(
        app,
        Message::JournalContentChanged(Action::Edit(Edit::Enter)),
    );
}

#[test]
fn typing_past_the_bottom_keeps_the_caret_visible() {
    let mut app = app_with_journal();
    let visible = journal_editor_visible_lines(&app);
    assert!(visible >= 1);

    // Simulate writing a long note, one line at a time.
    for i in 0..visible * 3 {
        type_enter(&mut app);
        let caret = app.journal_editor_content.cursor().position.line as i32;
        let scroll = app.journal_editor_scroll;
        assert!(
            caret >= scroll && caret < scroll + visible,
            "after Enter #{i}: caret line {caret} is outside the visible range [{scroll}, {})",
            scroll + visible
        );
    }
}

#[test]
fn manual_wheel_scroll_is_tracked_and_not_fought() {
    let mut app = app_with_journal();
    let visible = journal_editor_visible_lines(&app);
    for _ in 0..visible * 2 {
        type_enter(&mut app);
    }
    let scroll_after_typing = app.journal_editor_scroll;
    assert!(scroll_after_typing > 0);

    // Scrolling up with the mouse wheel moves the view up and the caret is
    // not forced back into view.
    let _ = update::update(
        &mut app,
        Message::JournalContentChanged(Action::Scroll { lines: -3 }),
    );
    assert_eq!(app.journal_editor_scroll, scroll_after_typing - 3);

    // Scrolling back down is tracked too.
    let _ = update::update(
        &mut app,
        Message::JournalContentChanged(Action::Scroll { lines: 3 }),
    );
    assert_eq!(app.journal_editor_scroll, scroll_after_typing);
}

#[test]
fn replacing_the_content_resets_the_tracked_scroll() {
    let mut app = app_with_journal();
    let visible = journal_editor_visible_lines(&app);
    for _ in 0..visible * 2 {
        type_enter(&mut app);
    }
    assert!(app.journal_editor_scroll > 0);

    app.set_journal_editor_content(Content::with_text("water the tomatoes"));
    assert_eq!(app.journal_editor_scroll, 0);
}
