#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::time::SystemTime;

use rusqlite::params;

use rune_core::buffer::{AppliedEdit, BufferError};
use rune_core::undo::{EditKind, Step};

use crate::history::{HistoryLoss, ReplayFault};
use crate::ids::Seq;
use crate::journal::append_edit;
use crate::sync::SyncKind;
use crate::test_support::always_dead;

use super::world::{World, alive, done_seqs};

#[test]
fn a_clean_dead_session_is_adopted_with_its_redo_tail_and_undo_position() {
    let mut w = World::new("one");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    let first = w.type_at_start(a, doc, "A");
    w.save(a, doc, "Aone");
    let second = w.type_at_start(a, doc, "B");
    w.undo_to(a, doc, first);

    let b = w.session();
    let result = w.load(b, &always_dead);

    assert_eq!(result.recovered.content, "Aone");
    assert_eq!(done_seqs(&result), vec![first]);
    assert_eq!(
        result
            .history
            .undone
            .iter()
            .map(|s| s.seq)
            .collect::<Vec<_>>(),
        vec![second],
        "the redo tail must survive the restart"
    );
    assert_eq!(result.history_losses, Vec::new());
    assert_eq!(w.position(b, doc), first);
    assert_eq!(result.sync.kind, SyncKind::Clean);
    assert_eq!((w.events_of(a), w.events_of(b)), (0, 2));
}

#[test]
fn a_dead_session_with_an_unsaved_draft_is_adopted_step_by_step() {
    let mut w = World::new("base");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    let saved_step = w.type_at_start(a, doc, "x");
    w.save(a, doc, "xbase");
    let unsaved_step = w.type_at_start(a, doc, "y");

    let b = w.session();
    let result = w.load(b, &always_dead);

    assert_eq!(result.recovered.content, "yxbase");
    assert_eq!(done_seqs(&result), vec![saved_step, unsaved_step]);
    assert_eq!(result.sync.kind, SyncKind::BufferAhead);
}

#[test]
fn a_live_most_recent_session_keeps_its_history() {
    let mut w = World::new("base");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    w.type_at_start(a, doc, "A");

    let b = w.session();
    let result = w.load(b, &alive);

    assert_eq!(result.recovered.content, "base");
    assert!(result.history.done.is_empty());
    assert_eq!((w.events_of(a), w.events_of(b)), (1, 0));
}

#[test]
fn an_unreplayable_dead_lineage_falls_back_to_inheriting_the_draft_and_says_its_history_is_lost() {
    let mut w = World::new("hello");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    {
        let tx = w.conn.transaction().expect("tx");
        append_edit(
            &tx,
            a,
            SystemTime::now(),
            doc,
            &Step {
                edits: vec![AppliedEdit {
                    start: 0,
                    end: 1,
                    deleted: "X".to_string(),
                    insert: String::new(),
                }],
                kind: EditKind::Other,
                ..Step::default()
            },
        )
        .expect("append_edit");
        tx.commit().expect("commit");
    }

    let b = w.session();
    let result = w.load(b, &always_dead);

    assert_eq!(
        result.recovered.content, "ello",
        "the draft is still inherited"
    );
    assert!(matches!(
        result.history_losses.as_slice(),
        [HistoryLoss::Unreplayable(ReplayFault::Step {
            error: BufferError::DeletedTextMismatch { start: 0 },
            ..
        })]
    ));
    assert_eq!(result.history.done.len(), 1, "as one bridge step");
    assert_eq!((w.events_of(a), w.events_of(b)), (1, 1));
}

#[test]
fn a_dead_lineage_with_unreadable_old_rows_falls_back_to_inheriting_the_draft_and_says_its_history_is_lost()
 {
    let mut w = World::new("one");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    let first = w.type_at_start(a, doc, "x");
    let second = w.type_at_start(a, doc, "y");
    w.snapshot(a, doc, "yxone", second);
    w.conn
        .execute("UPDATE events SET edits='{' WHERE seq=?1", params![first])
        .expect("corrupt a row below the newest snapshot");

    let b = w.session();
    let result = w.load(b, &always_dead);

    assert_eq!(result.recovered.content, "yxone");
    assert_eq!(result.history.done.len(), 1, "as one bridge step");
    assert_eq!(result.history_losses, vec![HistoryLoss::Unreadable]);
}

#[test]
fn adopting_a_dead_lineage_trims_it_to_the_cap_and_stays_recoverable_at_every_position() {
    let mut w = World::new("");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    let typed: String = ('a'..='z').cycle().take(1005).collect();
    for ch in typed.chars() {
        w.type_at_start(a, doc, &ch.to_string());
    }
    let reversed = |s: &str| s.chars().rev().collect::<String>();

    let b = w.session();
    let result = w.load(b, &always_dead);

    assert_eq!(result.recovered.content, reversed(&typed));
    assert_eq!(result.history.done.len(), 1000);
    assert_eq!(result.history_losses, vec![HistoryLoss::Truncated]);
    assert_eq!(w.events_of(b), 1000, "the oldest five steps are trimmed");
    w.undo_to(b, doc, result.history.base_seq);
    let at_floor = crate::snapshot::recover_document(&w.conn, b, doc).expect("recover");
    assert_eq!(at_floor.content, reversed(&typed[..5]));
    for step in &result.history.done {
        w.undo_to(b, doc, step.seq);
        crate::snapshot::recover_document(&w.conn, b, doc).expect("every kept position recovers");
    }
}

#[test]
fn adopting_a_lineage_whose_undo_position_is_deep_keeps_a_window_of_done_steps_around_it() {
    let mut w = World::new("");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    let typed: String = ('a'..='z').cycle().take(2100).collect();
    let seqs: Vec<Seq> = typed
        .chars()
        .map(|ch| w.type_at_start(a, doc, &ch.to_string()))
        .collect();
    w.undo_to(a, doc, seqs[1499]);

    let b = w.session();
    let result = w.load(b, &always_dead);

    assert_eq!(result.history.done.len(), 1000);
    assert_eq!(result.history.undone.len(), 600);
    assert_eq!(result.history.position_seq(), seqs[1499]);
    assert_eq!(result.history.base_seq, seqs[499]);
    assert_eq!(result.history_losses, vec![HistoryLoss::Truncated]);
}

#[test]
fn adopting_a_lineage_within_the_cap_reports_no_truncation() {
    let mut w = World::new("");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    for ch in ('a'..='z').cycle().take(1000) {
        w.type_at_start(a, doc, &ch.to_string());
    }

    let b = w.session();
    let result = w.load(b, &always_dead);

    assert_eq!(result.history.done.len(), 1000);
    assert_eq!(result.history_losses, vec![]);
}

#[test]
fn an_undo_position_stranded_below_every_snapshot_is_repaired_to_the_newest_text_on_load() {
    let mut w = World::new("one");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    let first = w.type_at_start(a, doc, "x");
    let second = w.type_at_start(a, doc, "y");
    w.snapshot(a, doc, "yxone", second);
    w.conn
        .execute("DELETE FROM snapshots WHERE seq < ?1", params![second])
        .expect("lose the older anchors");
    w.undo_to(a, doc, first);

    let result = w.load(a, &alive);

    assert_eq!(result.recovered.content, "yxone");
    assert_eq!(result.history_losses, vec![HistoryLoss::PositionRepaired]);
    assert_eq!(w.position(a, doc), second);
    assert_eq!(w.events_of(a), 2, "repairing the position deletes nothing");
    assert_eq!(
        w.load(a, &alive).history_losses,
        Vec::new(),
        "the repair is permanent"
    );
}

#[test]
fn a_lost_history_stays_lost_only_once_across_a_restart() {
    let mut w = World::new("one");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    let first = w.type_at_start(a, doc, "x");
    let second = w.type_at_start(a, doc, "y");
    w.snapshot(a, doc, "yxone", second);
    w.conn
        .execute("UPDATE events SET edits='{' WHERE seq=?1", params![first])
        .expect("corrupt a row below the newest snapshot");
    let reopened = w.load(a, &alive);
    let third = w.type_at_start(a, doc, "z");

    let b = w.session();
    let restarted = w.load(b, &always_dead);

    assert_eq!(reopened.history_losses, vec![HistoryLoss::Unreadable]);
    assert_eq!(restarted.recovered.content, "zyxone");
    assert_eq!(restarted.history_losses, Vec::new());
    assert_eq!(done_seqs(&restarted), vec![third]);
}

#[test]
fn a_dead_session_without_a_saved_baseline_is_not_adopted_and_says_its_history_is_lost() {
    let mut w = World::new("hello");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    w.type_at_start(a, doc, "x");
    w.conn
        .execute("UPDATE session_documents SET saved_obs=NULL", [])
        .expect("lose the baseline");

    let b = w.session();
    let result = w.load(b, &always_dead);

    assert_eq!(result.recovered.content, "xhello", "the draft is inherited");
    assert_eq!(result.history_losses, vec![HistoryLoss::BaselineMissing]);
    assert_eq!(result.history.done.len(), 1, "as one bridge step");
}
