// SPDX-License-Identifier: GPL-3.0-or-later
//! Pasting into a text editor must not crash when `selection()`/`highlight()`
//! run after the edit but before the next layout pass has re-shaped the
//! buffer: the caret line then has no cached layout, and the patched iced
//! (see the `[patch.crates-io]` section in `Cargo.toml`, backport of upstream
//! iced-rs/iced#3491) must yield `None` instead of panicking with
//! `Line layout should be cached`.
//!
//! This drives iced's `Editor` with the same method calls the runtime makes:
//!   - the app's update handler runs `perform(paste)` on the content,
//!   - a redraw pass can call `input_method()`/`draw()` (i.e. `selection()`
//!     and `highlight()`) before the UI rebuild's layout phase runs
//!     `editor.update()`, which is what re-shapes the buffer.
#![cfg(feature = "gui")]

use iced::advanced::graphics::text::editor::Editor as GraphicsEditor;
use iced::advanced::text::editor::Editor as _;
use iced::advanced::text::editor::{Action, Edit};
use iced::advanced::text::{LineHeight, Wrapping};
use iced::{Font, Pixels, Size};
use std::sync::Arc;

type HL = cfait::gui::view::syntax::MarkdownHighlighter;

fn layout_phase(editor: &mut GraphicsEditor, highlighter: &mut HL) {
    editor.update(
        Size::new(400.0, 200.0),
        Font::DEFAULT,
        Pixels(16.0),
        LineHeight::default(),
        Wrapping::Word,
        highlighter,
    );
}

fn draw_phase(editor: &mut GraphicsEditor, highlighter: &mut HL) {
    editor.highlight(Font::DEFAULT, highlighter, |h| *h);
    let _ = editor.selection();
}

#[test]
fn edit_before_layout_does_not_panic() {
    let mut highlighter = HL::default();
    let mut editor = GraphicsEditor::with_text("hello\n");
    layout_phase(&mut editor, &mut highlighter);
    draw_phase(&mut editor, &mut highlighter);
    assert!(editor.selection().is_some());

    // Paste a multi-line document. The caret lands on a freshly inserted
    // line whose layout is not cached until the next `update()`.
    let pasted: String = (0..200).map(|i| format!("line {i}\n")).collect();
    editor.perform(Action::Edit(Edit::Paste(Arc::new(pasted))));

    // A redraw pass before the next layout phase: must not panic.
    let selection_before_layout = editor.selection();
    draw_phase(&mut editor, &mut highlighter);

    // After the layout phase, the caret is visible again.
    layout_phase(&mut editor, &mut highlighter);
    assert!(editor.selection().is_some());
    draw_phase(&mut editor, &mut highlighter);
    assert!(editor.selection().is_some());

    // The caret line was just edited, so its layout was not cached when the
    // pre-layout pass ran: the patched editor reports "not visible" (None)
    // instead of panicking.
    assert!(selection_before_layout.is_none());
}
