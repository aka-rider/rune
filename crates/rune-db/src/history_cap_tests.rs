use super::*;
use crate::succession::{Takeover, take_over_lineage};

fn typed(len: usize) -> String {
    ('a'..='z').cycle().take(len).collect()
}

fn events_of(f: &Fixture, session: SessionId) -> i64 {
    f.conn
        .query_row(
            "SELECT COUNT(*) FROM events WHERE doc_id=?1 AND session_id=?2",
            params![f.doc, session],
            |r| r.get(0),
        )
        .expect("count events")
}

fn newest_event_of(f: &Fixture, session: SessionId) -> Seq {
    f.conn
        .query_row(
            "SELECT MAX(seq) FROM events WHERE doc_id=?1 AND session_id=?2",
            params![f.doc, session],
            |r| r.get(0),
        )
        .expect("newest event")
}

fn adopter(f: &Fixture) -> SessionId {
    crate::session::establish_session(&f.conn, SystemTime::now()).expect("session")
}

fn take_over(f: &mut Fixture, shown: &str) -> (SessionId, Takeover) {
    let to = adopter(f);
    let tx = f.conn.transaction().expect("tx");
    let takeover = take_over_lineage(&tx, f.session, to, f.doc, shown, SystemTime::now())
        .expect("take_over_lineage");
    tx.commit().expect("commit");
    (to, takeover)
}

#[test]
fn a_redo_tail_past_the_cap_shows_its_nearest_steps_and_deletes_nothing() {
    let text = typed(1200);
    let mut f = fixture("");
    let seqs = f.type_text(0, &text);
    f.undo_to(seqs[99]);

    let (lineage, loss) = f.read(&text[..100]);

    assert_eq!(loss, Some(HistoryLoss::Truncated));
    assert_eq!(lineage.done.len(), 100);
    assert_eq!(
        (lineage.undone.len(), lineage.undone.first().map(|s| s.seq)),
        (1000, Some(seqs[100])),
        "the redo steps nearest the position are the ones kept"
    );
    assert_eq!(lineage.undone.last().map(|s| s.seq), Some(seqs[1099]));
    assert_eq!(f.event_count(), 1200, "reading is a pure read");
}

#[test]
fn a_redo_tail_exactly_at_the_cap_is_whole() {
    let text = typed(1100);
    let mut f = fixture("");
    let seqs = f.type_text(0, &text);
    f.undo_to(seqs[99]);

    let (to, takeover) = take_over(&mut f, &text[..100]);

    assert!(matches!(takeover, Takeover::Whole));
    assert_eq!(events_of(&f, to), 1100);
}

#[test]
fn taking_over_a_lineage_cuts_its_redo_tail_at_the_cap() {
    let text = typed(1200);
    let mut f = fixture("");
    let seqs = f.type_text(0, &text);
    f.undo_to(seqs[99]);

    let (to, takeover) = take_over(&mut f, &text[..100]);

    assert!(matches!(takeover, Takeover::Trimmed));
    assert_eq!(events_of(&f, to), 1100, "100 done steps, 1000 redo steps");
    assert_eq!(newest_event_of(&f, to), seqs[1099]);
    let tx = f.conn.transaction().expect("tx");
    let (lineage, loss) =
        read_lineage(&tx, to, f.doc, &text[..100], SystemTime::now()).expect("read_lineage");
    tx.commit().expect("commit");
    assert_eq!(loss, None);
    assert_eq!(lineage.undone.len(), 1000);
}

#[test]
fn the_far_end_of_a_cut_redo_tail_stays_recoverable_and_its_snapshots_go() {
    let text = typed(1200);
    let mut f = fixture("");
    let seqs = f.type_text(0, &text);
    let tx = f.conn.transaction().expect("tx");
    create_snapshot(
        &tx,
        f.session,
        SystemTime::now(),
        f.doc,
        &text[..1150],
        seqs[1149],
    )
    .expect("a snapshot inside the doomed tail");
    tx.commit().expect("commit");
    f.undo_to(seqs[99]);

    let (to, _) = take_over(&mut f, &text[..100]);

    let beyond: i64 = f
        .conn
        .query_row(
            "SELECT COUNT(*) FROM snapshots WHERE doc_id=?1 AND session_id=?2 AND seq > ?3",
            params![f.doc, to, seqs[1099]],
            |r| r.get(0),
        )
        .expect("count snapshots");
    assert_eq!(beyond, 0);
    let tx = f.conn.transaction().expect("tx");
    journal::move_undo_pos(&tx, to, f.doc, seqs[1099]).expect("redo to the far end");
    let far_end = recover_document(&tx, to, f.doc).expect("recover");
    assert_eq!(far_end.content, text[..1100]);
}

#[test]
fn a_lineage_deep_in_undo_is_cut_at_both_ends() {
    let text = typed(3000);
    let mut f = fixture("");
    let seqs = f.type_text(0, &text);
    f.undo_to(seqs[1499]);

    let (to, takeover) = take_over(&mut f, &text[..1500]);

    assert!(matches!(takeover, Takeover::Trimmed));
    assert_eq!(events_of(&f, to), 2000);
    let tx = f.conn.transaction().expect("tx");
    let (lineage, _) =
        read_lineage(&tx, to, f.doc, &text[..1500], SystemTime::now()).expect("read_lineage");
    assert_eq!(lineage.done.len(), 1000);
    assert_eq!(lineage.undone.len(), 1000);
}
