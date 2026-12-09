use std::num::NonZeroUsize;

use rune_core::buffer::Buffer;
use rune_core::coords::{BufferOffset, DisplayRow};
use rune_core::cursor::{Cursor, CursorSet};
use rune_md::element::doc::ViewSnapshots;
use rune_md::snapshot::{CaretRows, Direction, Step};

use crate::document::Document;
use crate::keymap::Extend;
use crate::viewport::ScrollMode;

/// What a vertical motion did: some cursor moved, or every cursor already
/// sat on the last caret row that way and nothing changed.
#[must_use]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vertical {
    Moved,
    Edge,
}

fn moved_to(c: Cursor, offset: BufferOffset, extend: Extend) -> Cursor {
    Cursor {
        position: offset,
        anchor: if extend == Extend::Yes {
            c.anchor
        } else {
            offset
        },
        desired_col: c.desired_col,
        id: c.id,
    }
}

fn document_edge(buf: &Buffer, direction: Direction) -> BufferOffset {
    match direction {
        Direction::Up => BufferOffset(0),
        Direction::Down => BufferOffset(buf.len()),
    }
}

/// A full viewport minus one row of overlap for context.
pub(crate) fn page_step(doc: &Document) -> NonZeroUsize {
    NonZeroUsize::new(usize::from(doc.viewport.height).saturating_sub(1))
        .unwrap_or(NonZeroUsize::MIN)
}

/// Moves every cursor `rows` caret rows. Reveal follows the caret, so the
/// line a cursor lands on can reflow the moment it arrives (a table shows
/// its raw rows, a heading its `# `). The step is therefore taken in the
/// view the user sees, and the landing is then re-resolved on the same
/// line in the settled view (`CaretRows::land`). A cursor with no
/// caret row that way goes to the document's edge in that direction.
fn move_rows(
    doc: &mut Document,
    extend: Extend,
    direction: Direction,
    rows: NonZeroUsize,
) -> Vertical {
    let original: Vec<Cursor> = doc.cursors().all().to_vec();
    let view = doc.view();
    let steps: Vec<Step> = {
        let caret_rows = CaretRows::new(&view, doc.buffer());
        original
            .iter()
            .map(|c| caret_rows.step(c.position, c.desired_col, direction, rows))
            .collect()
    };
    if steps.iter().all(|step| *step == Step::Edge) {
        return Vertical::Edge;
    }
    let edge = document_edge(doc.buffer(), direction);
    let measured: Vec<Cursor> = original
        .iter()
        .zip(&steps)
        .map(|(&c, step)| match step {
            Step::To(landing) => moved_to(c, landing.offset, extend),
            Step::Edge => moved_to(c, edge, extend),
        })
        .collect();
    doc.move_cursors_closing_undo_group(CursorSet::new_from(&measured));

    let settled = doc.view();
    let caret_rows = CaretRows::new(&settled, doc.buffer());
    let landed: Vec<Cursor> = original
        .iter()
        .zip(&steps)
        .map(|(&c, step)| match step {
            Step::To(landing) => moved_to(c, caret_rows.land(*landing, c.desired_col), extend),
            Step::Edge => moved_to(c, edge, extend),
        })
        .collect();
    doc.move_cursors_closing_undo_group(CursorSet::new_from(&landed));
    Vertical::Moved
}

/// Moves every cursor to the document's start or end, the fallback a
/// vertical motion takes once no caret row is left that way.
pub fn to_document_edge(doc: &mut Document, extend: Extend, direction: Direction) -> Vertical {
    let edge = document_edge(doc.buffer(), direction);
    let before: Vec<Cursor> = doc.cursors().all().to_vec();
    let after: Vec<Cursor> = before.iter().map(|&c| moved_to(c, edge, extend)).collect();
    if after == before {
        return Vertical::Edge;
    }
    doc.move_cursors_closing_undo_group(CursorSet::new_from(&after));
    Vertical::Moved
}

pub fn line_up(doc: &mut Document, extend: Extend) -> Vertical {
    move_rows(doc, extend, Direction::Up, NonZeroUsize::MIN)
}

pub fn line_down(doc: &mut Document, extend: Extend) -> Vertical {
    move_rows(doc, extend, Direction::Down, NonZeroUsize::MIN)
}

pub fn page_up(doc: &mut Document, extend: Extend) -> Vertical {
    let rows = page_step(doc);
    move_rows(doc, extend, Direction::Up, rows)
}

pub fn page_down(doc: &mut Document, extend: Extend) -> Vertical {
    let rows = page_step(doc);
    move_rows(doc, extend, Direction::Down, rows)
}

fn display_row_of(view: &ViewSnapshots, buf: &Buffer, offset: usize) -> DisplayRow {
    CaretRows::new(view, buf)
        .place(offset.min(buf.len()))
        .display_row
}

fn cursor_display_row(doc: &Document, view: &ViewSnapshots) -> DisplayRow {
    display_row_of(view, doc.buffer(), doc.cursors().primary().position.get())
}

/// Moves `scroll_row` by `delta` DISPLAY rows (`scroll_row` indexes
/// `DisplaySnapshot::rows`, table borders included — not the wrap rows
/// directly), clamped to `[0, total_rows - 1]`, and arms
/// `ScrollMode::Independent` so the per-batch settle snaps the cursor onto
/// screen instead of scrolling the viewport back to it.
pub fn scroll_lines(doc: &mut Document, delta: isize) {
    let total = doc.view().display.total_rows();
    let max_row = DisplayRow(total.saturating_sub(1));
    let current = doc.viewport.scroll_row;
    doc.viewport.scroll_row = if delta >= 0 {
        current + delta as usize
    } else {
        current - (-delta) as usize
    }
    .min(max_row);
    doc.viewport.mode = ScrollMode::Independent;
}

pub fn scroll_line_up(doc: &mut Document) {
    scroll_lines(doc, -1);
}

pub fn scroll_line_down(doc: &mut Document) {
    scroll_lines(doc, 1);
}

fn half_page_step(doc: &Document) -> isize {
    (doc.viewport.height as isize / 2).max(1)
}

pub fn scroll_half_page_up(doc: &mut Document) {
    let step = half_page_step(doc);
    scroll_lines(doc, -step);
}

pub fn scroll_half_page_down(doc: &mut Document) {
    let step = half_page_step(doc);
    scroll_lines(doc, step);
}

/// Sets `scroll_row` directly to `target_row` — an absolute DISPLAY row,
/// not a delta — and arms `Independent` mode.
fn scroll_to(doc: &mut Document, target_row: DisplayRow) {
    let total = doc.view().display.total_rows();
    let max_row = DisplayRow(total.saturating_sub(1));
    doc.viewport.scroll_row = target_row.min(max_row);
    doc.viewport.mode = ScrollMode::Independent;
}

fn display_row_of_byte(doc: &mut Document, target: usize) -> DisplayRow {
    let view = doc.view();
    display_row_of(&view, doc.buffer(), target)
}

/// Scrolls the viewport so the DISPLAY row containing byte offset `target`
/// is visible — merge mode's own "jump to a hunk" primitive. Unlike every
/// other command in this module, never touches a cursor: moving it here
/// would pollute the next journal step's `cursors_before`, corrupting
/// undo's reopen-the-hunk-you-just-resolved behavior.
pub(crate) fn scroll_to_byte_offset(doc: &mut Document, target: usize) {
    let row = display_row_of_byte(doc, target);
    scroll_to(doc, row);
}

pub(crate) fn centre_on_byte_offset(doc: &mut Document, target: usize) {
    let row = display_row_of_byte(doc, target);
    let half = doc.viewport.height as usize / 2;
    scroll_to(doc, row - half);
}

pub fn centre_cursor(doc: &mut Document) {
    let view = doc.view();
    let row = cursor_display_row(doc, &view);
    let half = doc.viewport.height as usize / 2;
    scroll_to(doc, row - half);
}

pub fn cursor_to_top(doc: &mut Document) {
    let view = doc.view();
    let row = cursor_display_row(doc, &view);
    scroll_to(doc, row);
}

pub fn cursor_to_bottom(doc: &mut Document) {
    let view = doc.view();
    let row = cursor_display_row(doc, &view);
    let height = doc.viewport.height as usize;
    scroll_to(doc, row - height.saturating_sub(1));
}

pub fn scroll_to_document_top(doc: &mut Document) {
    scroll_to(doc, DisplayRow(0));
}

pub fn scroll_to_document_bottom(doc: &mut Document) {
    let total = doc.view().display.total_rows();
    let height = doc.viewport.height as usize;
    scroll_to(doc, DisplayRow(total.saturating_sub(height)));
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use rune_core::buffer::Buffer;

    fn doc_with_lines(n: usize, height: u16) -> Document {
        let content: String = (0..n).map(|i| format!("line {i}\n")).collect();
        let mut doc = Document::new(Buffer::new(content));
        doc.viewport.set_size(80, height);
        doc.viewport.scrolloff = 0;
        doc.move_cursors_closing_undo_group(CursorSet::new(0));
        doc
    }

    #[test]
    fn scroll_line_down_moves_viewport_not_cursor() {
        let mut doc = doc_with_lines(100, 10);
        let cursor_before = doc.cursors().primary().position;
        scroll_line_down(&mut doc);
        assert_eq!(doc.viewport.scroll_row, DisplayRow(1));
        assert_eq!(doc.viewport.mode, ScrollMode::Independent);
        assert_eq!(doc.cursors().primary().position, cursor_before);
    }

    #[test]
    fn scroll_line_up_is_clamped_at_the_top() {
        let mut doc = doc_with_lines(100, 10);
        scroll_line_up(&mut doc);
        assert_eq!(doc.viewport.scroll_row, DisplayRow(0));
    }

    #[test]
    fn scroll_half_page_down_moves_half_the_viewport_height() {
        let mut doc = doc_with_lines(100, 20);
        scroll_half_page_down(&mut doc);
        assert_eq!(doc.viewport.scroll_row, DisplayRow(10));
    }

    #[test]
    fn centre_cursor_puts_the_cursor_row_in_the_middle() {
        let mut doc = doc_with_lines(100, 20);
        let offset = doc
            .buffer()
            .line_start(50)
            .expect("line 50 exists in a 100-line fixture");
        doc.move_cursors_closing_undo_group(CursorSet::new(offset));
        centre_cursor(&mut doc);
        assert_eq!(doc.viewport.scroll_row, DisplayRow(40));
    }

    #[test]
    fn cursor_to_top_scrolls_the_cursor_row_to_row_zero() {
        let mut doc = doc_with_lines(100, 20);
        let offset = doc
            .buffer()
            .line_start(50)
            .expect("line 50 exists in a 100-line fixture");
        doc.move_cursors_closing_undo_group(CursorSet::new(offset));
        cursor_to_top(&mut doc);
        assert_eq!(doc.viewport.scroll_row, DisplayRow(50));
    }

    #[test]
    fn cursor_to_bottom_scrolls_the_cursor_row_to_the_last_visible_row() {
        let mut doc = doc_with_lines(100, 20);
        let offset = doc
            .buffer()
            .line_start(50)
            .expect("line 50 exists in a 100-line fixture");
        doc.move_cursors_closing_undo_group(CursorSet::new(offset));
        cursor_to_bottom(&mut doc);
        assert_eq!(doc.viewport.scroll_row, DisplayRow(50 - 19));
    }

    #[test]
    fn scroll_to_document_top_lands_on_row_zero() {
        let mut doc = doc_with_lines(100, 20);
        doc.viewport.scroll_row = DisplayRow(42);
        scroll_to_document_top(&mut doc);
        assert_eq!(doc.viewport.scroll_row, DisplayRow(0));
        assert_eq!(doc.viewport.mode, ScrollMode::Independent);
    }

    #[test]
    fn scroll_to_document_bottom_lands_on_the_last_full_page() {
        let mut doc = doc_with_lines(100, 20);
        scroll_to_document_bottom(&mut doc);
        let total = doc.view().display.total_rows();
        assert_eq!(doc.viewport.scroll_row, DisplayRow(total - 20));
    }

    #[test]
    fn line_up_from_the_first_column_of_a_wrapped_row_moves_up_instead_of_stalling() {
        let line = "hello world\u{2764}\u{fe0f} heart FE0F\u{4f60}\u{597d}\u{4e16}\u{754c}\u{ff0c}\u{4e16}\u{754c}\u{4f60}\u{597d}\u{4f60}\u{597d}\u{4e16}\u{754c}\u{ff0c}\u{4e16}\u{754c}\u{4f60}\u{597d}";
        let mut doc = Document::new(Buffer::new(format!("{line}\n")));
        doc.viewport.set_size(41, 10);
        let second_row_start = "hello world\u{2764}\u{fe0f} heart ".len();
        let cursor = Cursor {
            position: BufferOffset(second_row_start),
            anchor: BufferOffset(second_row_start),
            desired_col: rune_core::coords::VisualCol(40),
            id: rune_core::cursor::CursorId::FIRST,
        };
        doc.move_cursors_closing_undo_group(CursorSet::new_from(&[cursor]));

        assert_eq!(line_up(&mut doc, Extend::No), Vertical::Moved);

        let landed = doc.cursors().primary().position.get();
        assert!(
            landed < second_row_start,
            "Up must leave the second row, landed at {landed}"
        );
    }
}
