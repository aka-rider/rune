#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::*;
use crate::journal_append::EditBatch;
use crate::test_support::{always_alive, always_dead, open, text_insert};
use rune_core::undo::EditKind;
use std::time::SystemTime;

#[test]
fn find_named_scratch_surfaces_a_dead_sessions_named_draft() {
    let mut conn = open();
    let dead_session =
        crate::session::establish_session(&conn, SystemTime::now()).expect("dead session");
    let doc_id = create_scratch_with_intent(
        &mut conn,
        dead_session,
        SystemTime::now(),
        Some("/vault/notes.md"),
    )
    .expect("create named scratch");
    {
        let tx = conn.transaction().expect("tx");
        crate::journal::append_edit(
            &tx,
            dead_session,
            SystemTime::now(),
            doc_id,
            EditBatch {
                edits: &text_insert("typed before the crash"),
                cursors_before: &[],
                cursors_after: &[],
                kind: EditKind::Other,
            },
        )
        .expect("append edit");
        tx.commit().expect("commit");
    }

    let ids = find_named_scratch(&conn, "/vault/notes.md").expect("find_named_scratch");
    assert_eq!(ids, vec![doc_id.0]);

    let recoverer =
        crate::session::establish_session(&conn, SystemTime::now()).expect("recoverer session");
    let reconstructed = reconstruct_scratch(
        &mut conn,
        &always_dead,
        recoverer,
        doc_id,
        SystemTime::now(),
    )
    .expect("reconstruct_scratch")
    .expect("must reconstruct the dead session's typed content");
    assert_eq!(reconstructed.recovered.content, "typed before the crash");
}

#[test]
fn find_named_scratch_ignores_a_different_intended_path() {
    let mut conn = open();
    let dead_session =
        crate::session::establish_session(&conn, SystemTime::now()).expect("dead session");
    let doc_id = create_scratch_with_intent(
        &mut conn,
        dead_session,
        SystemTime::now(),
        Some("/vault/notes.md"),
    )
    .expect("create named scratch");
    {
        let tx = conn.transaction().expect("tx");
        crate::journal::append_edit(
            &tx,
            dead_session,
            SystemTime::now(),
            doc_id,
            EditBatch {
                edits: &text_insert("typed before the crash"),
                cursors_before: &[],
                cursors_after: &[],
                kind: EditKind::Other,
            },
        )
        .expect("append edit");
        tx.commit().expect("commit");
    }

    let ids = find_named_scratch(&conn, "/vault/other.md").expect("find_named_scratch");
    assert!(ids.is_empty());
}

#[test]
fn find_named_scratch_lists_a_live_sessions_row_but_reconstruct_refuses_to_steal_it() {
    let mut conn = open();
    let live_session =
        crate::session::establish_session(&conn, SystemTime::now()).expect("live session");
    let doc_id = create_scratch_with_intent(
        &mut conn,
        live_session,
        SystemTime::now(),
        Some("/vault/notes.md"),
    )
    .expect("create named scratch");
    {
        let tx = conn.transaction().expect("tx");
        crate::journal::append_edit(
            &tx,
            live_session,
            SystemTime::now(),
            doc_id,
            EditBatch {
                edits: &text_insert("still being typed"),
                cursors_before: &[],
                cursors_after: &[],
                kind: EditKind::Other,
            },
        )
        .expect("append edit");
        tx.commit().expect("commit");
    }

    let ids = find_named_scratch(&conn, "/vault/notes.md").expect("find_named_scratch");
    assert_eq!(ids, vec![doc_id.0]);

    let reconstructed = reconstruct_scratch(
        &mut conn,
        &always_alive,
        live_session,
        doc_id,
        SystemTime::now(),
    )
    .expect("reconstruct_scratch");
    assert_eq!(
        reconstructed, None,
        "a live session's own unsaved draft must never be handed to a concurrent launch"
    );
}
