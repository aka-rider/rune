#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::*;

fn edit(start: usize, end: usize, insert: &str) -> Edit {
    Edit {
        start,
        end,
        insert: insert.to_string(),
    }
}

fn applied(start: usize, deleted: &str, insert: &str) -> AppliedEdit {
    AppliedEdit {
        start,
        end: start + insert.len(),
        deleted: deleted.to_string(),
        insert: insert.to_string(),
    }
}

fn assert_lines_match_content(buf: &Buffer) {
    let fresh = Buffer::new(buf.content());
    assert_eq!(buf.line_count(), fresh.line_count(), "{:?}", buf.content());
    for n in 0..fresh.line_count() {
        assert_eq!(buf.line_start(n), fresh.line_start(n), "line {n}");
    }
}

fn batches() -> Vec<(Buffer, Vec<Edit>)> {
    vec![
        (Buffer::new(""), vec![edit(0, 0, "x")]),
        (Buffer::new("abc"), vec![edit(3, 3, "d\n")]),
        (Buffer::new("abc\n"), vec![edit(2, 4, "")]),
        (
            Buffer::new("a\r\nb\r\n"),
            vec![edit(0, 1, "Z"), edit(3, 4, "\r\nq\r\n"), edit(6, 6, "end")],
        ),
        (
            Buffer::from_bytes(b"a\xff\xfeb".to_vec()),
            vec![edit(1, 5, "\u{10FF80}"), edit(10, 10, "\u{10FFFF}")],
        ),
        (
            Buffer::new("ab"),
            vec![edit(0, 0, "x"), edit(1, 1, "y"), edit(2, 2, "z")],
        ),
    ]
}

#[test]
fn in_place_undo_lands_exactly_where_the_copying_undo_does() {
    for (original, edits) in batches() {
        let (edited, applied) = original
            .apply_edits(&SortedEdits::sort(&edits))
            .expect("the batch applies");
        let mut work = edited.clone();
        apply_inverse_in_place(&mut work, &applied).expect("in-place undo");
        assert_eq!(
            work,
            apply_inverse(&edited, &applied).expect("copying undo")
        );
        assert_eq!(work.content(), original.content());
        assert_lines_match_content(&work);
    }
}

#[test]
fn in_place_redo_lands_exactly_where_the_copying_redo_does() {
    for (original, edits) in batches() {
        let (edited, applied) = original
            .apply_edits(&SortedEdits::sort(&edits))
            .expect("the batch applies");
        let mut work = original.clone();
        reapply_in_place(&mut work, &applied).expect("in-place redo");
        let copied = reapply(&original, &applied).expect("copying redo");
        assert_eq!(work.content(), copied.content());
        assert_eq!(work.content(), edited.content());
        assert_lines_match_content(&work);
    }
}

#[test]
fn empty_edits_leave_the_buffer_and_its_version_untouched() {
    let before = Buffer::new("hello\r\n");
    let mut work = before.clone();
    apply_inverse_in_place(&mut work, &[]).expect("empty undo");
    reapply_in_place(&mut work, &[]).expect("empty redo");
    assert_eq!(work, before);
}

#[test]
fn a_refused_redo_leaves_the_buffer_untouched_even_after_a_good_edit() {
    let before = Buffer::new("abc");
    let mut work = before.clone();
    let err = reapply_in_place(&mut work, &[applied(0, "a", "A"), applied(10, "", "x")]);
    assert!(
        matches!(err, Err(BufferError::OutOfBounds { .. })),
        "{err:?}"
    );
    assert_eq!(work, before);
}

#[test]
fn a_refused_undo_that_splits_a_raw_byte_leaves_the_buffer_untouched() {
    let before = Buffer::from_bytes(b"\xff".to_vec());
    let mut work = before.clone();
    let err = apply_inverse_in_place(&mut work, &[applied(1, "", "x")]);
    assert_eq!(err, Err(BufferError::SplitsRune { offset: 1 }));
    assert_eq!(work, before);
}

#[test]
fn in_place_redo_refuses_colliding_starts_like_the_copying_redo() {
    let before = Buffer::new("abc");
    let colliding = [applied(1, "b", ""), applied(1, "c", "")];
    let mut work = before.clone();
    assert_eq!(
        reapply_in_place(&mut work, &colliding),
        reapply(&before, &colliding).map(|_| ())
    );
    assert_eq!(work, before);
}

#[test]
fn in_place_redo_refuses_an_edit_starting_before_the_buffer() {
    let before = Buffer::new("abc");
    let mut work = before.clone();
    let err = reapply_in_place(&mut work, &[applied(0, "", "xyz"), applied(1, "abc", "")]);
    assert!(err.is_err(), "{err:?}");
    assert_eq!(work, before);
}
