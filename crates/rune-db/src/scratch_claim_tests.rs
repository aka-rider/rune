#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::*;
use crate::journal_append::EditBatch;
use crate::test_support::open;
use rune_core::buffer::AppliedEdit;
use rune_core::undo::EditKind;
use std::time::SystemTime;

const DEAD_PID: i64 = 1;
const ALIVE_PID: i64 = 2;

fn only_alive_pid_is_alive(pid: i64, _started_at: &str) -> bool {
    pid == ALIVE_PID
}

fn session_with_pid(conn: &Connection, pid: i64) -> SessionId {
    let session = crate::session::establish_session(conn, SystemTime::now()).expect("session");
    conn.execute(
        "UPDATE sessions SET pid=?1 WHERE id=?2",
        params![pid, session],
    )
    .expect("set pid");
    session
}

fn type_into(conn: &mut Connection, session: SessionId, doc_id: DocId, text: &str) {
    let tx = conn.transaction().expect("tx");
    crate::journal::append_edit(
        &tx,
        session,
        SystemTime::now(),
        doc_id,
        EditBatch {
            edits: &[AppliedEdit {
                start: 0,
                end: 0,
                deleted: String::new(),
                insert: text.to_string(),
            }],
            cursors_before: &[],
            cursors_after: &[],
            kind: EditKind::Other,
        },
    )
    .expect("append edit");
    tx.commit().expect("commit");
}

fn draft_typed_by_a_dead_session(conn: &mut Connection) -> DocId {
    let dead = session_with_pid(conn, DEAD_PID);
    let doc_id =
        create_scratch_with_intent(conn, dead, SystemTime::now(), None).expect("create scratch");
    type_into(conn, dead, doc_id, "typed before the crash");
    doc_id
}

#[test]
fn a_draft_recovered_by_one_live_session_is_not_recovered_by_another() {
    let mut conn = open();
    let doc_id = draft_typed_by_a_dead_session(&mut conn);
    let first = session_with_pid(&conn, ALIVE_PID);
    let second = session_with_pid(&conn, ALIVE_PID);

    let recovered = reconstruct_scratch(
        &mut conn,
        &only_alive_pid_is_alive,
        first,
        doc_id,
        SystemTime::now(),
    )
    .expect("first reconstruct_scratch");
    assert_eq!(
        recovered.map(|r| r.recovered.content).as_deref(),
        Some("typed before the crash"),
        "test setup: a dead author's draft is recoverable"
    );

    let stolen = reconstruct_scratch(
        &mut conn,
        &only_alive_pid_is_alive,
        second,
        doc_id,
        SystemTime::now(),
    )
    .expect("second reconstruct_scratch");
    assert_eq!(
        stolen, None,
        "the draft now belongs to a live session, which must never share it"
    );
}

#[test]
fn forgetting_a_draft_that_another_live_session_typed_into_keeps_it() {
    let mut conn = open();
    let doc_id = draft_typed_by_a_dead_session(&mut conn);
    let typist = session_with_pid(&conn, ALIVE_PID);
    let closer = session_with_pid(&conn, ALIVE_PID);
    type_into(&mut conn, typist, doc_id, "typed after recovery");

    let outcome = forget_scratch(&mut conn, closer, doc_id, &only_alive_pid_is_alive)
        .expect("forget_scratch");

    assert_eq!(outcome, ForgetOutcome::ClaimedByLiveSession);
}

#[test]
fn a_recovered_draft_brings_its_steps_and_leaves_none_with_the_dead_session() {
    let mut conn = open();
    let dead = session_with_pid(&conn, DEAD_PID);
    let doc_id =
        create_scratch_with_intent(&mut conn, dead, SystemTime::now(), None).expect("create");
    type_into(&mut conn, dead, doc_id, "one");
    type_into(&mut conn, dead, doc_id, " two");
    let recoverer = session_with_pid(&conn, ALIVE_PID);

    let recovery = reconstruct_scratch(
        &mut conn,
        &only_alive_pid_is_alive,
        recoverer,
        doc_id,
        SystemTime::now(),
    )
    .expect("reconstruct_scratch")
    .expect("a dead author's draft is recoverable");

    let lineage = recovery.history.expect("an intact lineage moves along");
    assert_eq!(lineage.done.len(), 2);
    assert!(recovery.history_losses.is_empty());
    let left_with_dead: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM events WHERE doc_id=?1 AND session_id=?2",
            rusqlite::params![doc_id, dead],
            |r| r.get(0),
        )
        .expect("count events");
    assert_eq!(left_with_dead, 0);
}
