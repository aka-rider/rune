#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::*;
use crate::test_support::{always_alive, always_dead, open, text_insert};
use rune_core::undo::Step;
use std::time::SystemTime;

#[test]
fn scratch_with_history_from_a_dead_session_is_recoverable_and_reconstructs() {
    let mut conn = open();
    let dead_session =
        crate::session::establish_session(&conn, SystemTime::now()).expect("dead session");
    let doc_id = create_scratch_with_intent(&mut conn, dead_session, SystemTime::now(), None)
        .expect("create scratch");

    {
        let tx = conn.transaction().expect("tx");
        crate::journal::append_edit(
            &tx,
            dead_session,
            SystemTime::now(),
            doc_id,
            &Step {
                edits: text_insert("unsaved draft"),
                ..Step::default()
            },
        )
        .expect("append edit");
        tx.commit().expect("commit");
    }

    let this_session =
        crate::session::establish_session(&conn, SystemTime::now()).expect("this session");

    let ids = recoverable_scratch(&conn, this_session.0).expect("recoverable_scratch");
    assert_eq!(ids, vec![doc_id.0], "the dead session's draft must surface");

    let reconstructed = reconstruct_scratch(
        &mut conn,
        &always_dead,
        this_session,
        doc_id,
        SystemTime::now(),
    )
    .expect("reconstruct_scratch");
    assert_eq!(
        reconstructed.map(|r| r.recovered.content).as_deref(),
        Some("unsaved draft")
    );
}

#[test]
fn reconstruct_scratch_finds_nothing_for_a_still_alive_session() {
    let mut conn = open();
    let session_id = crate::session::establish_session(&conn, SystemTime::now()).expect("session");
    let doc_id = create_scratch_with_intent(&mut conn, session_id, SystemTime::now(), None)
        .expect("create scratch");
    {
        let tx = conn.transaction().expect("tx");
        crate::journal::append_edit(
            &tx,
            session_id,
            SystemTime::now(),
            doc_id,
            &Step {
                edits: text_insert("still being edited"),
                ..Step::default()
            },
        )
        .expect("append edit");
        tx.commit().expect("commit");
    }

    let reconstructed = reconstruct_scratch(
        &mut conn,
        &always_alive,
        session_id,
        doc_id,
        SystemTime::now(),
    )
    .expect("reconstruct_scratch");
    assert_eq!(reconstructed, None);
}

#[test]
fn reconstruct_scratch_finds_nothing_for_a_brand_new_scratch() {
    let mut conn = open();
    let session_id = crate::session::establish_session(&conn, SystemTime::now()).expect("session");
    let doc_id = create_scratch_with_intent(&mut conn, session_id, SystemTime::now(), None)
        .expect("create scratch");
    let reconstructed = reconstruct_scratch(
        &mut conn,
        &always_dead,
        session_id,
        doc_id,
        SystemTime::now(),
    )
    .expect("reconstruct_scratch");
    assert_eq!(reconstructed, None);
}

#[test]
fn reconstruct_scratch_refuses_an_empty_draft_when_the_candidates_footprint_has_vanished() {
    let mut conn = open();
    let dead_session =
        crate::session::establish_session(&conn, SystemTime::now()).expect("dead session");
    let doc_id = create_scratch_with_intent(&mut conn, dead_session, SystemTime::now(), None)
        .expect("create scratch");
    {
        let tx = conn.transaction().expect("tx");
        crate::journal::append_edit(
            &tx,
            dead_session,
            SystemTime::now(),
            doc_id,
            &Step {
                edits: text_insert("unsaved draft"),
                ..Step::default()
            },
        )
        .expect("append edit");
        tx.commit().expect("commit");
    }

    conn.execute(
        "DELETE FROM events WHERE session_id=?1",
        rusqlite::params![dead_session],
    )
    .expect("simulate a reap racing between the candidate check and the recovery read");
    conn.execute(
        "DELETE FROM snapshots WHERE session_id=?1",
        rusqlite::params![dead_session],
    )
    .expect("simulate a reap racing between the candidate check and the recovery read");

    let unguarded_recovery =
        crate::snapshot::recover_document(&conn, dead_session, doc_id).expect("recover_document");
    assert_eq!(
        unguarded_recovery.content, "",
        "test setup: recover_document alone, given a vanished footprint, reconstructs empty — \
         exactly what the guard below must never surface"
    );

    let recoverer =
        crate::session::establish_session(&conn, SystemTime::now()).expect("recoverer session");
    let reconstructed = reconstruct_scratch(
        &mut conn,
        &always_dead,
        recoverer,
        doc_id,
        SystemTime::now(),
    )
    .expect("reconstruct_scratch");
    assert_eq!(
        reconstructed, None,
        "a candidate whose footprint vanished must never surface as an empty draft"
    );
}

#[test]
fn a_draft_with_an_unreadable_stored_word_wrap_is_still_taken_over_and_reports_it() {
    for literal in ["7", "'x'", "2.5"] {
        let mut conn = open();
        let dead_session =
            crate::session::establish_session(&conn, SystemTime::now()).expect("dead session");
        let doc_id = create_scratch_with_intent(&mut conn, dead_session, SystemTime::now(), None)
            .expect("create scratch");
        {
            let tx = conn.transaction().expect("tx");
            crate::journal::append_edit(
                &tx,
                dead_session,
                SystemTime::now(),
                doc_id,
                &Step {
                    edits: text_insert("unsaved draft"),
                    ..Step::default()
                },
            )
            .expect("append edit");
            tx.commit().expect("commit");
        }
        conn.execute(&format!("UPDATE documents SET word_wrap={literal}"), [])
            .expect("corrupt the preference");
        let this_session =
            crate::session::establish_session(&conn, SystemTime::now()).expect("this session");

        let recovery = reconstruct_scratch(
            &mut conn,
            &always_dead,
            this_session,
            doc_id,
            SystemTime::now(),
        )
        .expect("reconstruct_scratch")
        .expect("the draft is taken over");

        assert_eq!(
            recovery.recovered.content, "unsaved draft",
            "word_wrap={literal}"
        );
        assert_eq!(
            recovery.word_wrap,
            crate::StoredWrap::Unreadable,
            "word_wrap={literal}"
        );
        assert_eq!(recovery.history_losses, vec![], "word_wrap={literal}");
    }
}
