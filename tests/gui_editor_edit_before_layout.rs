// SPDX-License-Identifier: GPL-3.0-or-later
//! Pasting into a text editor must not crash when `selection()`/`highlight()`
//! run after the edit but before the next layout pass has re-shaped the
//! buffer: the caret line then has no cached layout, and the patched iced
//! (see the `[patch.crates-io]` section in `Cargo.toml`, backport of upstream
//! iced-rs/iced#3491 in non-breaking form) must fall back to a safe caret
//! position instead of panicking with `Line layout should be cached`.
//!
//! This drives iced's `Editor` with the same method calls the runtime makes:
//!   - the app's update handler runs `perform(paste)` on the content,
//!   - a redraw pass can call `input_method()`/`draw()` (i.e. `selection()`
//!     and `highlight()`) before the UI rebuild's layout phase runs
//!     `editor.update()`, which is what re-shapes the buffer.
#![cfg(feature = "gui")]

use iced::advanced::graphics::text::editor::Editor as GraphicsEditor;
use iced::advanced::text::editor::Editor as _;
use iced::advanced::text::editor::{Action, Edit, Selection};
use iced::advanced::text::{LineHeight, Wrapping};
use iced::{Font, Pixels, Point, Size};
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

/// The caret x that the buffer's current layout implies.
fn true_caret_x(editor: &GraphicsEditor) -> f32 {
    let cursor = editor.cursor();
    let buffer = editor.buffer();
    let line = &buffer.lines[cursor.position.line];
    let layout = line.layout_opt().expect("line layout should be cached");
    let index = cursor.position.column;
    for vl in layout.iter() {
        let start = vl.glyphs.first().map(|g| g.start).unwrap_or(0);
        let end = vl.glyphs.last().map(|g| g.end).unwrap_or(0);
        if start <= index && index <= end {
            return vl
                .glyphs
                .iter()
                .take_while(|g| index > g.start)
                .map(|g| g.w)
                .sum();
        }
    }
    layout.last().map(|l| l.w).unwrap_or(0.0)
}

fn caret_x(sel: &Selection) -> f32 {
    match sel {
        Selection::Caret(Point { x, .. }) => *x,
        _ => f32::NAN,
    }
}

#[test]
fn edit_before_layout_does_not_panic() {
    let mut highlighter = HL::default();
    let mut editor = GraphicsEditor::with_text("hello\n");
    layout_phase(&mut editor, &mut highlighter);
    draw_phase(&mut editor, &mut highlighter);
    assert!(matches!(editor.selection(), Selection::Caret(_)));

    // Paste a multi-line document. The caret lands on a freshly inserted
    // line whose layout is not cached until the next `update()`.
    let pasted: String = (0..200).map(|i| format!("line {i}\n")).collect();
    editor.perform(Action::Edit(Edit::Paste(Arc::new(pasted))));

    // A redraw pass before the next layout phase: must not panic.
    let selection_before_layout = editor.selection();
    draw_phase(&mut editor, &mut highlighter);

    // The caret line had no cached layout, so the patched editor fell back to
    // the start of the line (x = 0) instead of panicking.
    assert!(matches!(selection_before_layout, Selection::Caret(_)));
    assert_eq!(caret_x(&selection_before_layout), 0.0);

    // After the layout phase, the caret is drawn at the layout-implied x.
    layout_phase(&mut editor, &mut highlighter);
    let selection = editor.selection();
    assert!((caret_x(&selection) - true_caret_x(&editor)).abs() < 0.001);
    draw_phase(&mut editor, &mut highlighter);
    let selection = editor.selection();
    assert!((caret_x(&selection) - true_caret_x(&editor)).abs() < 0.001);
}
