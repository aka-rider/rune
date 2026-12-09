#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::*;

#[test]
fn a_step_that_deletes_text_the_buffer_does_not_hold_makes_the_history_unreplayable() {
    let mut f = fixture("hello");
    f.append(insert(5, "!"), &[], &[]);
    let head = f.append(
        AppliedEdit {
            start: 0,
            end: 1,
            deleted: "X".to_string(),
            insert: String::new(),
        },
        &[],
        &[],
    );

    let (lineage, loss) = f.read("ello!");

    assert_eq!(
        loss,
        Some(HistoryLoss::Unreplayable(ReplayFault::Step {
            seq: head,
            error: BufferError::DeletedTextMismatch { start: 0 },
        })),
        "the loss names the step that failed and why"
    );
    assert_eq!(
        lineage,
        Lineage {
            base_seq: head,
            ..Lineage::default()
        },
        "an unreplayable history is an empty one at the current position"
    );
    assert_eq!(f.event_count(), 2, "reading never deletes a journal row");
    assert_eq!(f.current_seq(), head);
    assert_eq!(
        recover_document(&f.conn, f.session, f.doc)
            .expect("recover")
            .content,
        "ello!",
        "the shown content stays recoverable"
    );
}

#[test]
fn a_history_that_replays_to_other_content_than_shown_is_unreplayable() {
    let mut f = fixture("hello");
    f.append(insert(5, "!"), &[], &[]);

    let (_, loss) = f.read("hello?");

    assert_eq!(loss, Some(HistoryLoss::Unreplayable(ReplayFault::Diverged)));
}

#[test]
fn an_unreplayable_history_keeps_its_redo_tail_on_disk() {
    let mut f = fixture("ab");
    let bad = f.append(delete_claiming(0, "Z"), &[], &[]);
    let tail = f.append(insert(1, "c"), &[], &[]);
    f.undo_to(bad);

    let (lineage, loss) = f.read("b");

    assert!(matches!(
        loss,
        Some(HistoryLoss::Unreplayable(ReplayFault::Step { seq, .. })) if seq == bad
    ));
    assert_eq!(lineage.base_seq, bad);
    assert_eq!(f.current_seq(), bad);
    assert_eq!(f.event_count(), 2, "the redo tail is the user's words");
    assert_eq!(f.recovered_at(tail), "bc");
}

#[test]
fn an_unreplayable_history_is_lost_once_and_the_steps_typed_after_it_are_kept() {
    let mut f = fixture("ab");
    let bad = f.append(delete_claiming(0, "Z"), &[], &[]);
    let snapshots = f.snapshot_count();

    let (_, first) = f.read("b");
    let rows = f.event_count();
    let typed = f.append(insert(0, "x"), &[], &[]);
    let (lineage, second) = f.read("xb");

    assert!(matches!(first, Some(HistoryLoss::Unreplayable(_))));
    assert_eq!(f.snapshot_count(), snapshots + 1, "one rebase snapshot");
    assert_eq!(second, None, "the loss is reported once");
    assert_eq!(lineage.base_seq, bad);
    assert_eq!(
        lineage.done.iter().map(|s| s.seq).collect::<Vec<_>>(),
        vec![typed]
    );
    assert_eq!(f.event_count(), rows + 1, "the bad row is kept");
    assert_eq!(f.recovered_at(typed), "xb");
}

#[test]
fn an_unreadable_row_is_lost_once_and_the_steps_typed_after_it_are_kept() {
    let mut f = fixture("ab");
    let seqs = f.type_text(2, "cd");
    let tx = f.conn.transaction().expect("tx");
    create_snapshot(&tx, f.session, SystemTime::now(), f.doc, "abc", seqs[0]).expect("snapshot");
    tx.commit().expect("commit");
    f.conn
        .execute("UPDATE events SET edits='{' WHERE seq=?1", params![seqs[0]])
        .expect("corrupt an old row");

    let (_, first) = f.read("abcd");
    let typed = f.append(insert(4, "e"), &[], &[]);
    let (lineage, second) = f.read("abcde");

    assert_eq!(first, Some(HistoryLoss::Unreadable));
    assert_eq!(second, None);
    assert_eq!(
        lineage.done.iter().map(|s| s.seq).collect::<Vec<_>>(),
        vec![typed]
    );
}

#[test]
fn a_loss_never_writes_a_snapshot_that_disagrees_with_the_journal() {
    let mut f = fixture("hello");
    f.append(insert(5, "!"), &[], &[]);
    let snapshots = f.snapshot_count();

    let (_, loss) = f.read("hello?");

    assert_eq!(loss, Some(HistoryLoss::Unreplayable(ReplayFault::Diverged)));
    assert_eq!(f.snapshot_count(), snapshots);
}
