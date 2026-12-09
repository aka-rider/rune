#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::tests::test_cursor;
use super::*;
use rune_core::coords::{BufferOffset, VisualCol};

#[test]
fn moving_cursors_merges_cursors_that_snap_onto_one_offset() {
    let mut doc = Document::new(Buffer::new("a\r\nb"));

    doc.move_cursors_closing_undo_group(CursorSet::new_from_positions(&[2, 3]));

    let positions: Vec<usize> = doc
        .cursors()
        .all()
        .iter()
        .map(|c| c.position.get())
        .collect();
    assert_eq!(positions, vec![3]);
}

#[test]
#[should_panic(
    expected = "move_cursors_closing_undo_group given a cursor outside the 5-byte buffer"
)]
fn moving_cursors_refuses_a_cursor_past_the_end_of_the_buffer() {
    let mut doc = Document::new(Buffer::new("hello"));

    doc.move_cursors_closing_undo_group(CursorSet::new(6));
}

#[test]
#[should_panic(expected = "move_cursors_closing_undo_group given a cursor outside")]
fn moving_cursors_refuses_a_cursor_inside_a_multibyte_character() {
    let mut doc = Document::new(Buffer::new("a\u{4f60}b"));

    doc.move_cursors_closing_undo_group(CursorSet::new(2));
}

#[test]
fn moving_cursors_accepts_a_cursor_at_the_very_end_of_the_buffer() {
    let mut doc = Document::new(Buffer::new("hello"));

    doc.move_cursors_closing_undo_group(CursorSet::new(5));

    assert_eq!(doc.cursors().primary().position, BufferOffset(5));
}

#[test]
fn moving_cursors_keeps_a_selection_that_starts_inside_a_crlf_pair_around_the_pair() {
    let mut doc = Document::new(Buffer::new("a\r\nbc"));

    doc.move_cursors_closing_undo_group(CursorSet::new_from(&[test_cursor(4, 2)]));

    let cursor = doc.cursors().primary();
    assert_eq!((cursor.anchor.get(), cursor.position.get()), (1, 4));
}

#[test]
fn hydrate_seats_a_journaled_caret_inside_a_crlf_pair_after_the_pair() {
    let mut doc = Document::new(Buffer::new("on disk"));

    doc.hydrate("on disk", "a\r\nb", &[test_cursor(2, 2)]);

    assert_eq!(doc.cursors().primary().position, BufferOffset(3));
}

#[test]
fn install_snaps_a_caret_inside_a_crlf_pair_of_the_new_buffer_after_the_pair() {
    let mut doc = Document::new(Buffer::new("abc"));

    doc.install(
        Buffer::new("a\r\nb"),
        CursorSet::new_from(&[test_cursor(2, 2)]),
    );

    assert_eq!(doc.cursors().primary().position, BufferOffset(3));
    assert_eq!(doc.buffer().content(), "a\r\nb");
}

fn unwrapped_long_line_doc() -> Document {
    let mut doc = Document::new(Buffer::new("x".repeat(300)));
    doc.viewport.set_size(40, 10);
    doc.viewport.set_wrap(rune_syntax::wrap::WrapMode::Off);
    doc.focused = true;
    let _ = doc.sync();
    doc
}

fn spec_at(offset: usize) -> rune_core::cursor::CursorSpec {
    rune_core::cursor::CursorSpec {
        position: BufferOffset(offset),
        anchor: BufferOffset(offset),
        desired_col: VisualCol(0),
    }
}

#[test]
fn a_cursor_added_past_the_right_edge_scrolls_into_view() {
    let mut doc = unwrapped_long_line_doc();

    doc.move_cursors_closing_undo_group(doc.cursors().add(spec_at(200)));
    let _ = doc.sync();

    assert!(
        doc.viewport.scroll_col.0 > 160,
        "scroll_col {:?} leaves the added cursor at column 200 unpainted",
        doc.viewport.scroll_col
    );
}

#[test]
fn the_primary_cursor_wins_when_every_cursor_moves_at_once() {
    let mut doc = unwrapped_long_line_doc();
    doc.move_cursors_closing_undo_group(doc.cursors().add(spec_at(200)));
    let _ = doc.sync();

    doc.move_cursors_closing_undo_group(CursorSet::new_from_positions(&[1, 250]));
    let _ = doc.sync();

    assert_eq!(doc.viewport.scroll_col, VisualCol(0));
}

#[test]
fn the_cursor_revealed_is_the_last_one_a_move_changed() {
    let mut doc = Document::new(Buffer::new("0123456789abcdef"));
    doc.move_cursors_closing_undo_group(CursorSet::new_from_positions(&[2, 6, 10]));
    let [first, second, third] =
        <[Cursor; 3]>::try_from(doc.cursors().all().to_vec()).expect("three cursors were placed");
    let moved = |c: Cursor, to: usize| Cursor {
        position: BufferOffset(to),
        anchor: BufferOffset(to),
        ..c
    };

    doc.move_cursors_closing_undo_group(CursorSet::new_from(&[
        first,
        moved(second, 7),
        moved(third, 11),
    ]));
    assert_eq!(doc.reveal_cursor().id, third.id);

    doc.move_cursors_closing_undo_group(CursorSet::new_from(&[
        first,
        moved(second, 8),
        moved(third, 11),
    ]));
    assert_eq!(doc.reveal_cursor().id, second.id);

    doc.move_cursors_closing_undo_group(CursorSet::new_from(&[
        first,
        moved(second, 8),
        moved(third, 11),
    ]));
    assert_eq!(doc.reveal_cursor().id, second.id);
}
