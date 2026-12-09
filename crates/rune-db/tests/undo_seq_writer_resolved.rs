//! Regression for the writer-side `MoveUndoPos` resolution: through the
//! PUBLIC `Store` API alone (no `rune-tui` involved), an undo enqueued while
//! its own prior `AppendEdit`s are still unacknowledged, followed by a new
//! append, must never desynchronize the durable journal from what the
//! caller's own buffer actually holds — `recover_document`'s replay must
//! equal the caller's own bytes exactly.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use rune_core::buffer::AppliedEdit;
use rune_core::undo::EditKind;
use rune_db::{
    BindingToken, DbEvent, DbFailure, EditBatch, FailureKind, OnEvent, OpOutcome, Seq, Store,
    TokenOrigin,
};
use rune_vfs::Disk;

fn temp_db_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rune-db-undo-seq-writer-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or_default(|d| d.as_nanos())
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn recv(rx: &mpsc::Receiver<DbEvent>, id: u64) -> OpOutcome {
    match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(DbEvent::Ok { id: got, result }) if got == id => result,
        Ok(other) => panic!("op {id}: expected Ok, got {other:?}"),
        Err(e) => panic!("op {id}: timed out waiting for ack: {e}"),
    }
}

fn recv_err(rx: &mpsc::Receiver<DbEvent>, id: u64) -> DbFailure {
    match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(DbEvent::Err { id: got, error }) if got == id => error,
        Ok(other) => panic!("op {id}: expected Err, got {other:?}"),
        Err(e) => panic!("op {id}: timed out waiting for err: {e}"),
    }
}

/// Appends `text` to `buf` and returns the `AppliedEdit` that inserts it at
/// the position it was appended — mirrors a real editor typing at the end
/// of the document.
fn append_and_edit(buf: &mut String, text: &str) -> AppliedEdit {
    let start = buf.len();
    buf.push_str(text);
    AppliedEdit {
        start,
        end: start,
        deleted: String::new(),
        insert: text.to_string(),
    }
}

#[test]
fn undo_then_append_with_in_flight_style_interleaving_matches_the_buffer() {
    let dir = temp_db_dir("basic");
    let db_path = dir.join("rune-v1.db");

    let (tx, rx) = mpsc::channel::<DbEvent>();
    let on_event: OnEvent = Box::new(move |evt| {
        let _ = tx.send(evt);
    });
    let (store, warning) = Store::open(&db_path, Arc::new(Disk), on_event).expect("open store");
    assert!(
        warning.is_none(),
        "must not degrade against a real temp path"
    );
    let session_id = store.session_id();

    let scratch_op = store.create_scratch().expect("enqueue create_scratch");
    let doc_id = match recv(&rx, scratch_op) {
        OpOutcome::ScratchDocId(id) => id,
        other => panic!("expected ScratchDocId from CreateScratch, got {other:?}"),
    };

    let mut buf = String::new();
    let token = BindingToken::next();

    // "alpha" — local position 1 — fully acked before anything else
    // happens.
    let edit = append_and_edit(&mut buf, "alpha");
    let op1 = store
        .append_edit(
            doc_id,
            token,
            &TokenOrigin::at(Seq(0)),
            EditBatch {
                edits: &[edit],
                cursors_before: &[],
                cursors_after: &[],
                kind: EditKind::Other,
            },
        )
        .expect("enqueue append alpha");
    assert!(matches!(recv(&rx, op1), OpOutcome::Seq(_)));

    // "beta" (local position 2) and "gamma" (local position 3) — enqueued
    // but their acks deliberately left UNDRAINED, simulating a typing burst
    // whose acks haven't round-tripped yet.
    let edit = append_and_edit(&mut buf, "beta");
    let op2 = store
        .append_edit(
            doc_id,
            token,
            &TokenOrigin::at(Seq(0)),
            EditBatch {
                edits: &[edit],
                cursors_before: &[],
                cursors_after: &[],
                kind: EditKind::Other,
            },
        )
        .expect("enqueue append beta");
    let edit = append_and_edit(&mut buf, "gamma");
    let op3 = store
        .append_edit(
            doc_id,
            token,
            &TokenOrigin::at(Seq(0)),
            EditBatch {
                edits: &[edit],
                cursors_before: &[],
                cursors_after: &[],
                kind: EditKind::Other,
            },
        )
        .expect("enqueue append gamma");

    // Undo "gamma" only: local position 2 — enqueued while op2/op3's own
    // acks are still in flight. The writer thread has already EXECUTED
    // both (strict FIFO single connection), so it resolves this exactly,
    // with no dependency on this caller having drained anything yet.
    let op4 = store
        .move_undo_pos(doc_id, token, &TokenOrigin::at(Seq(0)), 2)
        .expect("enqueue move_undo_pos");
    buf.truncate(buf.len() - "gamma".len());

    // A new append right after the undo — the exact step that corrupted the
    // durable journal before this fix, if `MoveUndoPos` had resolved to an
    // underestimate: `journal_append::append_edit`'s own truncation would
    // have deleted events this session never actually undid.
    let edit = append_and_edit(&mut buf, "delta");
    let op5 = store
        .append_edit(
            doc_id,
            token,
            &TokenOrigin::at(Seq(0)),
            EditBatch {
                edits: &[edit],
                cursors_before: &[],
                cursors_after: &[],
                kind: EditKind::Other,
            },
        )
        .expect("enqueue append delta");

    // Drain everything queued after "alpha", in FIFO arrival order —
    // asserting every single one is `Ok`, never `Err` (a truncated/
    // corrupted journal surfaces exactly there).
    for op_id in [op2, op3, op4, op5] {
        match recv(&rx, op_id) {
            OpOutcome::Seq(_) | OpOutcome::None => {}
            other => panic!("op {op_id}: unexpected outcome {other:?}"),
        }
    }

    store.shutdown();

    // A fresh, plain connection to the SAME db file — the definitive proof
    // the durable journal matches the buffer exactly, not just that no op
    // came back `Err`.
    let conn =
        rune_db::open_raw_connection_at_path_for_test(&db_path).expect("open db file directly");
    let recovered = rune_db::recover_document(&conn, session_id, doc_id)
        .expect("recover_document")
        .content;
    assert_eq!(
        recovered, buf,
        "recover_document must equal the caller's own buffer bytes exactly"
    );
}

/// The second truncation the writer's own `local_seq` mapping must also
/// survive: typing past a truncating append (undo, then a fresh edit that
/// deletes the abandoned redo tail durably), then undoing and redoing that
/// very edit, then typing again — a `local_seq` entry left over from before
/// the first truncation must never resolve `MoveUndoPos` to a durable seq
/// the first truncation already deleted.
#[test]
fn edit_after_undo_then_redo_keeps_the_document_recoverable() {
    let dir = temp_db_dir("undo-redo-retype");
    let db_path = dir.join("rune-v1.db");

    let (tx, rx) = mpsc::channel::<DbEvent>();
    let on_event: OnEvent = Box::new(move |evt| {
        let _ = tx.send(evt);
    });
    let (store, warning) = Store::open(&db_path, Arc::new(Disk), on_event).expect("open store");
    assert!(
        warning.is_none(),
        "must not degrade against a real temp path"
    );
    let session_id = store.session_id();

    let scratch_op = store.create_scratch().expect("enqueue create_scratch");
    let doc_id = match recv(&rx, scratch_op) {
        OpOutcome::ScratchDocId(id) => id,
        other => panic!("expected ScratchDocId from CreateScratch, got {other:?}"),
    };

    let mut buf = String::new();
    let token = BindingToken::next();

    let append = |store: &Store, buf: &mut String, text: &str| {
        let edit = append_and_edit(buf, text);
        store
            .append_edit(
                doc_id,
                token,
                &TokenOrigin::at(Seq(0)),
                EditBatch {
                    edits: &[edit],
                    cursors_before: &[],
                    cursors_after: &[],
                    kind: EditKind::Other,
                },
            )
            .expect("enqueue append")
    };
    let undo_to = |store: &Store, local_pos: i64| {
        store
            .move_undo_pos(doc_id, token, &TokenOrigin::at(Seq(0)), local_pos)
            .expect("enqueue move_undo_pos")
    };

    // "a" (local position 1), "b" (2), "c" (3) — all typed at the head.
    let op_a = append(&store, &mut buf, "a");
    let op_b = append(&store, &mut buf, "b");
    let op_c = append(&store, &mut buf, "c");

    // Undo back to "a" only, local position 1.
    let op_undo1 = undo_to(&store, 1);
    buf.truncate("a".len());

    // A fresh edit past that undo: durably truncates "b" and "c" out of the
    // journal, the same as a real editor's type-after-undo. Local position
    // is now 2 ("a", "d").
    let op_d = append(&store, &mut buf, "d");

    // Undo "d" (back to local position 1), then redo it (local position 2)
    // — no new edit lands in between, so nothing durable should change; this
    // is exactly the step the previous regression test never exercised.
    let op_undo2 = undo_to(&store, 1);
    buf.truncate("a".len());
    let op_redo = undo_to(&store, 2);
    buf.push('d');

    // Typing again at local position 2 must land at local position 3 ("a",
    // "d", "e") and must resolve against "d"'s own seq, never against the
    // already-deleted "b"'s.
    let op_e = append(&store, &mut buf, "e");

    for op_id in [op_a, op_b, op_c, op_undo1, op_d, op_undo2, op_redo, op_e] {
        match recv(&rx, op_id) {
            OpOutcome::Seq(_) | OpOutcome::None => {}
            other => panic!("op {op_id}: unexpected outcome {other:?}"),
        }
    }

    store.shutdown();

    let conn =
        rune_db::open_raw_connection_at_path_for_test(&db_path).expect("open db file directly");
    let recovered = rune_db::recover_document(&conn, session_id, doc_id)
        .expect("recover_document")
        .content;
    assert_eq!(
        recovered, buf,
        "recover_document must equal the caller's own buffer bytes exactly"
    );
    assert_eq!(buf, "ade");
}

#[test]
fn after_a_failed_pointer_write_no_later_write_lands_until_a_resync_restores_the_buffer() {
    let dir = temp_db_dir("failed-pointer-write");
    let db_path = dir.join("rune-v1.db");

    let (tx, rx) = mpsc::channel::<DbEvent>();
    let on_event: OnEvent = Box::new(move |evt| {
        let _ = tx.send(evt);
    });
    let (store, warning) = Store::open(&db_path, Arc::new(Disk), on_event).expect("open store");
    assert!(
        warning.is_none(),
        "must not degrade against a real temp path"
    );
    let session_id = store.session_id();

    let scratch_op = store.create_scratch().expect("enqueue create_scratch");
    let doc_id = match recv(&rx, scratch_op) {
        OpOutcome::ScratchDocId(id) => id,
        other => panic!("expected ScratchDocId from CreateScratch, got {other:?}"),
    };

    let mut buf = String::new();
    let token = BindingToken::next();

    let append = |store: &Store, token: BindingToken, buf: &mut String, text: &str| {
        let edit = append_and_edit(buf, text);
        store
            .append_edit(
                doc_id,
                token,
                &TokenOrigin::at(Seq(0)),
                EditBatch {
                    edits: &[edit],
                    cursors_before: &[],
                    cursors_after: &[],
                    kind: EditKind::Other,
                },
            )
            .expect("enqueue append")
    };

    for text in ["a", "b", "c"] {
        let op = append(&store, token, &mut buf, text);
        assert!(matches!(recv(&rx, op), OpOutcome::Seq(_)));
    }

    let fault = rune_db::open_raw_connection_at_path_for_test(&db_path).expect("open db file");
    fault
        .execute_batch(
            "CREATE TRIGGER rune_test_fault BEFORE INSERT ON session_documents \
             BEGIN SELECT RAISE(ABORT, 'injected'); END",
        )
        .expect("arm the fault");
    let op_failed_undo = store
        .move_undo_pos(doc_id, token, &TokenOrigin::at(Seq(0)), 1)
        .expect("enqueue move_undo_pos");
    recv_err(&rx, op_failed_undo);
    fault
        .execute_batch("DROP TRIGGER rune_test_fault")
        .expect("disarm the fault");

    buf.truncate("a".len());
    let mut typed = buf.clone();
    let op_refused = append(&store, token, &mut typed, "d");
    assert_eq!(recv_err(&rx, op_refused).kind, FailureKind::Rejected);

    let recover = || {
        let conn =
            rune_db::open_raw_connection_at_path_for_test(&db_path).expect("open db file directly");
        rune_db::recover_document(&conn, session_id, doc_id)
            .expect("recover_document")
            .content
    };

    let resync_token = BindingToken::next();
    let op_resync = store
        .resync_content(doc_id, resync_token, &TokenOrigin::at(Seq(0)), &buf)
        .expect("enqueue resync");
    assert!(matches!(recv(&rx, op_resync), OpOutcome::Seq(_)));
    assert_eq!(recover(), "a", "the resync must replay the buffer");

    let op_e = append(&store, resync_token, &mut buf, "e");
    assert!(matches!(recv(&rx, op_e), OpOutcome::Seq(_)));

    store.shutdown();

    assert_eq!(recover(), "ae");
    assert_eq!(buf, "ae");
}
