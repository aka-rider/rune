#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use rune_core::coords::{BufferOffset, VisualCol};
use rune_vfs::Mem;

#[test]
fn sync_reparses_once_and_is_idempotent_on_repeat_calls() {
    let mut doc = Document::new(Buffer::new("# hello\nworld\n"));
    doc.viewport.set_size(80, 24);
    let first = doc.sync();
    assert_eq!(first.display.total_rows(), 3);
    let second = doc.sync();
    assert_eq!(second.display.total_rows(), first.display.total_rows());
}

#[test]
fn sync_reconciles_the_viewport_again_after_a_reveal_driven_geometry_shrink() {
    let content = "# Doc\n\n| Name | Age |\n| :--- | ---: |\n\
                    | Alice | 30 |\n| Bob | 25 |\n\ntail\n";
    let mut doc = Document::new(Buffer::new(content));
    doc.viewport.set_size(80, 24);
    doc.focused = true;

    crate::commands::nav_scroll::scroll_line_down(&mut doc);
    let first = doc.sync();
    let scroll_after_first_sync = doc.viewport.scroll_row;

    let second = doc.sync();
    assert_eq!(
        second.display.total_rows(),
        first.display.total_rows(),
        "a second, message-free sync() changed the rendered row count"
    );
    assert_eq!(
        doc.viewport.scroll_row, scroll_after_first_sync,
        "a second, message-free sync() moved scroll_row"
    );
}

#[test]
fn sync_reconciles_the_viewport_again_after_a_reading_view_toggle() {
    let content = "# Doc\n\n| Name | Age |\n| :--- | ---: |\n\
                    | Alice | 30 |\n| Bob | 25 |\n\ntail\n";
    let mut doc = Document::new(Buffer::new(content));
    doc.viewport.set_size(80, 24);
    doc.focused = true;
    let _ = doc.sync();

    doc.read_only = ReadOnly::Reading;

    let first = doc.sync();
    let scroll_after_first_sync = doc.viewport.scroll_row;

    let second = doc.sync();
    assert_eq!(
        second.display.total_rows(),
        first.display.total_rows(),
        "a second, message-free sync() after the reading-view toggle changed \
         the rendered row count"
    );
    assert_eq!(
        doc.viewport.scroll_row, scroll_after_first_sync,
        "a second, message-free sync() after the reading-view toggle moved scroll_row"
    );
}

#[test]
fn hydrate_adopts_a_recovered_draft_even_in_reading_view() {
    let mut doc = Document::new(Buffer::new("on disk"));
    doc.read_only = ReadOnly::Reading;

    let outcome = doc.hydrate("on disk", "recovered draft", &[]);

    assert!(matches!(outcome, Hydration::Adopted));
    assert_eq!(doc.buffer.content(), "recovered draft");
    assert_eq!(doc.journal.len(), 1);
}

#[test]
fn hydrate_leaves_a_cursor_at_offset_zero_in_place() {
    let mut doc = Document::new(Buffer::new("on disk"));
    assert_eq!(doc.cursors.primary().position, BufferOffset(0));

    doc.hydrate("on disk", "a much longer recovered draft", &[]);

    assert_eq!(doc.cursors.primary().position, BufferOffset(0));
    assert_eq!(doc.cursors.primary().anchor, BufferOffset(0));
}

#[test]
fn hydrate_clamps_a_cursor_beyond_the_recovered_content() {
    let disk = "0123456789ABCDEF";
    let mut doc = Document::new(Buffer::new(disk));
    doc.move_cursors_closing_undo_group(CursorSet::new(doc.buffer.len()));

    doc.hydrate(disk, "01234567", &[]);

    assert_eq!(
        doc.cursors.primary().position,
        BufferOffset("01234567".len())
    );
    assert_eq!(doc.cursors.primary().anchor, BufferOffset("01234567".len()));
}

#[test]
fn hydrate_lands_a_clamped_cursor_on_a_char_boundary() {
    let mut doc = Document::new(Buffer::new("aaaaaa"));
    doc.move_cursors_closing_undo_group(CursorSet::new(3));

    doc.hydrate("aaaaaa", "\u{e9}\u{e9}\u{e9}\u{e9}", &[]);

    let cursor = doc.cursors.primary();
    assert!(
        "\u{e9}\u{e9}\u{e9}\u{e9}".is_char_boundary(cursor.position.get()),
        "clamped position {} is not a char boundary",
        cursor.position
    );
    assert!(
        "\u{e9}\u{e9}\u{e9}\u{e9}".is_char_boundary(cursor.anchor.get()),
        "clamped anchor {} is not a char boundary",
        cursor.anchor
    );
}

fn test_cursor(position: usize, anchor: usize) -> Cursor {
    Cursor {
        position: BufferOffset(position),
        anchor: BufferOffset(anchor),
        desired_col: VisualCol(0),
        id: rune_core::cursor::CursorId::try_from(1).expect("test id is non-zero"),
    }
}

#[test]
fn hydrate_installs_the_journaled_caret_over_the_existing_one() {
    let mut doc = Document::new(Buffer::new("on disk"));
    doc.move_cursors_closing_undo_group(CursorSet::new(2));

    doc.hydrate("on disk", "recovered draft", &[test_cursor(9, 9)]);

    assert_eq!(doc.cursors.primary().position, BufferOffset(9));
    assert_eq!(doc.cursors.primary().anchor, BufferOffset(9));
}

#[test]
fn hydrate_installs_every_journaled_caret() {
    let mut doc = Document::new(Buffer::new("on disk"));

    doc.hydrate(
        "on disk",
        "recovered draft",
        &[
            test_cursor(2, 2),
            Cursor {
                id: rune_core::cursor::CursorId::try_from(2).expect("test id is non-zero"),
                ..test_cursor(11, 11)
            },
        ],
    );

    let positions: Vec<usize> = doc.cursors.all().iter().map(|c| c.position.get()).collect();
    assert_eq!(positions, vec![2, 11]);
}

#[test]
fn hydrate_without_a_journaled_caret_keeps_the_existing_one() {
    let mut doc = Document::new(Buffer::new("on disk"));
    doc.move_cursors_closing_undo_group(CursorSet::new(4));

    doc.hydrate("on disk", "recovered draft", &[]);

    assert_eq!(doc.cursors.primary().position, BufferOffset(4));
}

#[test]
fn hydrate_clamps_a_journaled_caret_past_the_end_of_the_recovered_content() {
    let mut doc = Document::new(Buffer::new("on disk"));

    doc.hydrate("on disk", "short draft", &[test_cursor(9_000, 9_000)]);

    assert_eq!(
        doc.cursors.primary().position,
        BufferOffset("short draft".len())
    );
    assert_eq!(
        doc.cursors.primary().anchor,
        BufferOffset("short draft".len())
    );
}

#[test]
fn hydrate_snaps_a_journaled_caret_off_a_char_boundary() {
    let recovered = "\u{e9}\u{e9}\u{e9}";
    let mut doc = Document::new(Buffer::new("aaaaaaaa"));

    doc.hydrate("aaaaaaaa", recovered, &[test_cursor(3, 5)]);

    let cursor = doc.cursors.primary();
    assert!(
        recovered.is_char_boundary(cursor.position.get()),
        "position {} splits a char",
        cursor.position
    );
    assert!(
        recovered.is_char_boundary(cursor.anchor.get()),
        "anchor {} splits a char",
        cursor.anchor
    );
    assert_eq!(cursor.position, BufferOffset(2));
    assert_eq!(cursor.anchor, BufferOffset(4));
}

#[test]
fn hydrate_keeps_a_cursor_offset_within_the_recovered_content() {
    let mut doc = Document::new(Buffer::new("on disk"));
    doc.move_cursors_closing_undo_group(CursorSet::new(3));

    doc.hydrate("on disk", "recovered draft", &[]);

    assert_eq!(doc.cursors.primary().position, BufferOffset(3));
    assert_eq!(doc.cursors.primary().anchor, BufferOffset(3));
}

#[test]
fn undoing_a_hydration_restores_the_pre_hydration_cursors_and_content() {
    let mut app = crate::app::App::new(
        Buffer::new("on disk"),
        None,
        std::sync::Arc::new(Mem::new()),
        None,
    );
    let id = app.active;
    app.doc_mut(id)
        .unwrap()
        .move_cursors_closing_undo_group(CursorSet::new(4));

    let outcome = app
        .doc_mut(id)
        .unwrap()
        .hydrate("on disk", "recovered draft", &[]);
    assert!(matches!(outcome, Hydration::Adopted));
    assert_eq!(app.doc(id).unwrap().buffer.content(), "recovered draft");

    crate::commands::edit::undo(&mut app, id);

    let doc = app.doc(id).unwrap();
    assert_eq!(
        doc.buffer.content(),
        "on disk",
        "undoing the hydration must revert the buffer to its pre-hydration content"
    );
    assert!(
        !doc.cursors.is_empty(),
        "undo must never leave an empty cursor set"
    );
    assert!(
        doc.cursors.primary().position <= BufferOffset(doc.buffer.len()),
        "the restored cursor must be in-bounds for the reverted buffer"
    );
    assert_eq!(
        doc.cursors.primary().position,
        BufferOffset(4),
        "undo must restore the actual pre-hydration cursor, not a synthesized offset-zero one"
    );
}

#[test]
fn begin_recording_reports_failure_instead_of_silently_wedging_when_not_publishing() {
    let mut doc = Document::new(Buffer::new("hello"));
    assert_eq!(doc.save_phase(), SavePhase::Idle);

    let succeeded = doc.begin_recording(1, true);

    assert!(
        !succeeded,
        "begin_recording must report failure — its caller must be able to \
         resolve the save state itself instead of assuming the transition \
         always lands"
    );
    assert_eq!(
        doc.save_phase(),
        SavePhase::Idle,
        "a rejected transition must leave the SaveState exactly as it was"
    );
}

#[test]
fn document_ids_are_distinct_and_ordered() {
    let mut app = crate::app::App::new(
        Buffer::new("a"),
        None,
        std::sync::Arc::new(Mem::new()),
        None,
    );
    let a = app.active;
    let b = app.open_document(Buffer::new("b"));
    assert_ne!(a, b);
    assert!(a < b);
}

fn one_step_journal() -> Journal {
    Journal::from_parts(
        vec![Step {
            edits: Vec::new(),
            cursors_before: Vec::new(),
            cursors_after: Vec::new(),
            kind: EditKind::Other,
            seals_before: false,
        }],
        Vec::new(),
    )
}

#[test]
fn restore_lineage_installs_the_journal_without_adding_a_bridge_step() {
    let mut doc = Document::new(Buffer::new("on disk"));

    let outcome = doc.restore_lineage("on disk", "recovered draft", &[], one_step_journal());

    assert_eq!(outcome, Hydration::Adopted);
    assert_eq!(doc.buffer.content(), "recovered draft");
    assert_eq!(doc.journal.len(), 1);
}

#[test]
fn restore_lineage_keeps_a_buffer_that_already_matches_disk() {
    let mut doc = Document::new(Buffer::new("on disk"));
    let version = doc.buffer.version();

    let outcome = doc.restore_lineage("on disk", "on disk", &[], one_step_journal());

    assert_eq!(outcome, Hydration::NoChange);
    assert_eq!(doc.buffer.version(), version);
    assert_eq!(doc.journal.len(), 1);
}

#[test]
fn restore_lineage_adopts_a_truncated_draft_with_its_history_and_flags_the_cut() {
    let disk = "0123456789ABCDEF0123456789ABCDEF";
    let mut doc = Document::new(Buffer::new(disk));

    let outcome = doc.restore_lineage(disk, "", &[], one_step_journal());

    assert_eq!(outcome, Hydration::AdoptedMuchShorter);
    assert_eq!(doc.buffer.content(), "");
    assert_eq!(doc.journal.len(), 1);
}

#[test]
fn hydrate_adopts_a_truncated_draft_and_flags_the_cut() {
    let disk = "0123456789ABCDEF0123456789ABCDEF";
    let mut doc = Document::new(Buffer::new(disk));

    let outcome = doc.hydrate(disk, "01", &[]);

    assert_eq!(outcome, Hydration::AdoptedMuchShorter);
    assert_eq!(doc.buffer.content(), "01");
    assert_eq!(doc.journal.len(), 1);
}

#[test]
fn a_document_that_has_been_edited_no_longer_accepts_history() {
    let mut doc = Document::new(Buffer::new("on disk"));
    assert!(doc.accepts_history());

    doc.hydrate("on disk", "recovered draft", &[]);

    assert!(!doc.accepts_history());
}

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
