use super::tests::{cursor_at, insert_test_session, text_insert};
use super::*;
use crate::journal::{append_edit, move_undo_pos, undo_peek};
use crate::test_support::{insert_test_document, open};
use rune_core::undo::Step;

#[test]
fn recover_restores_the_caret_the_last_replayed_row_journaled() {
    let mut conn = open();
    let session_id = insert_test_session(&conn);
    let tx = conn.transaction().expect("tx");
    let doc_id = insert_test_document(&tx);

    append_edit(
        &tx,
        session_id,
        SystemTime::now(),
        doc_id,
        &Step {
            edits: text_insert("hello"),
            cursors_before: vec![cursor_at(0)],
            cursors_after: vec![cursor_at(5)],
            ..Step::default()
        },
    )
    .expect("append hello");
    append_edit(
        &tx,
        session_id,
        SystemTime::now(),
        doc_id,
        &Step {
            edits: text_insert("X"),
            cursors_before: vec![cursor_at(5)],
            cursors_after: vec![cursor_at(1)],
            ..Step::default()
        },
    )
    .expect("append X");

    let got = recover_document(&tx, session_id, doc_id).expect("recover");
    assert_eq!(got.content, "Xhello");
    assert_eq!(got.cursors, vec![cursor_at(1)]);
    tx.commit().expect("commit");
}

#[test]
fn recover_stops_at_the_undone_positions_own_caret() {
    let mut conn = open();
    let session_id = insert_test_session(&conn);
    let tx = conn.transaction().expect("tx");
    let doc_id = insert_test_document(&tx);

    append_edit(
        &tx,
        session_id,
        SystemTime::now(),
        doc_id,
        &Step {
            edits: text_insert("a"),
            cursors_before: vec![cursor_at(0)],
            cursors_after: vec![cursor_at(1)],
            ..Step::default()
        },
    )
    .expect("append a");
    append_edit(
        &tx,
        session_id,
        SystemTime::now(),
        doc_id,
        &Step {
            edits: text_insert("b"),
            cursors_before: vec![cursor_at(1)],
            cursors_after: vec![cursor_at(2)],
            ..Step::default()
        },
    )
    .expect("append b");

    let step = undo_peek(&tx, session_id, doc_id)
        .expect("undo_peek")
        .expect("something to undo");
    move_undo_pos(&tx, session_id, doc_id, step.new_pos).expect("move_undo_pos");

    let got = recover_document(&tx, session_id, doc_id).expect("recover");
    assert_eq!(got.content, "a");
    assert_eq!(got.cursors, vec![cursor_at(1)]);
    tx.commit().expect("commit");
}

/// A snapshot anchored at the journal head leaves nothing to replay, so
/// there is no journaled caret to report — the caller keeps its own.
#[test]
fn an_empty_replay_range_reports_no_journaled_caret() {
    let mut conn = open();
    let session_id = insert_test_session(&conn);
    let tx = conn.transaction().expect("tx");
    let doc_id = insert_test_document(&tx);

    append_edit(
        &tx,
        session_id,
        SystemTime::now(),
        doc_id,
        &Step {
            edits: text_insert("anchored"),
            cursors_before: vec![cursor_at(0)],
            cursors_after: vec![cursor_at(8)],
            ..Step::default()
        },
    )
    .expect("append_edit");
    let seq = crate::journal::current_seq(&tx, session_id, doc_id).expect("seq");
    create_snapshot(&tx, session_id, SystemTime::now(), doc_id, "anchored", seq).expect("snapshot");

    let got = recover_document(&tx, session_id, doc_id).expect("recover");
    assert_eq!(got.content, "anchored");
    assert!(got.cursors.is_empty());
    tx.commit().expect("commit");
}

#[test]
fn an_empty_cursors_payload_reports_no_journaled_caret() {
    let mut conn = open();
    let session_id = insert_test_session(&conn);
    let tx = conn.transaction().expect("tx");
    let doc_id = insert_test_document(&tx);

    append_edit(
        &tx,
        session_id,
        SystemTime::now(),
        doc_id,
        &Step {
            edits: text_insert("no caret"),
            ..Step::default()
        },
    )
    .expect("append_edit");

    let got = recover_document(&tx, session_id, doc_id).expect("recover");
    assert_eq!(got.content, "no caret");
    assert!(got.cursors.is_empty());
    tx.commit().expect("commit");
}

/// A row written before caret recovery existed can hold SQL NULL there.
#[test]
fn a_null_cursors_column_reports_no_journaled_caret() {
    let mut conn = open();
    let session_id = insert_test_session(&conn);
    let tx = conn.transaction().expect("tx");
    let doc_id = insert_test_document(&tx);

    append_edit(
        &tx,
        session_id,
        SystemTime::now(),
        doc_id,
        &Step {
            edits: text_insert("legacy row"),
            cursors_before: vec![cursor_at(0)],
            cursors_after: vec![cursor_at(10)],
            ..Step::default()
        },
    )
    .expect("append_edit");
    tx.execute(
        "UPDATE events SET cursors_after = NULL WHERE doc_id=?1 AND session_id=?2",
        params![doc_id, session_id],
    )
    .expect("null the column");

    let got = recover_document(&tx, session_id, doc_id).expect("recover");
    assert_eq!(got.content, "legacy row");
    assert!(got.cursors.is_empty());
    tx.commit().expect("commit");
}
