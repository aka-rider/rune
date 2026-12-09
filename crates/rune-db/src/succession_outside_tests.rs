#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use crate::history::HistoryLoss;
use crate::ids::Seq;
use crate::sync::SyncKind;
use crate::test_support::always_dead;

use super::world::{World, alive, done_seqs};

#[test]
fn an_outside_change_after_the_last_save_is_one_more_undoable_step() {
    let mut w = World::new("base");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    let typed = w.type_at_start(a, doc, "A");
    w.save(a, doc, "Abase");
    w.external_rewrite("rewritten elsewhere");

    let b = w.session();
    let result = w.load(b, &always_dead);

    assert_eq!(result.recovered.content, "rewritten elsewhere");
    let seqs = done_seqs(&result);
    assert_eq!(seqs.len(), 2);
    assert_eq!(seqs[0], typed, "the earlier words stay reachable");
    let bridge = &result.history.done[1].step.edits;
    assert_eq!(
        (bridge[0].deleted.as_str(), bridge[0].insert.as_str()),
        ("Abase", "rewritten elsewhere")
    );
    assert_eq!(result.sync.kind, SyncKind::Clean);
    assert_eq!(w.position(b, doc), seqs[1]);
}

#[test]
fn an_unsaved_draft_survives_an_outside_change_with_its_history_attached() {
    let mut w = World::new("base");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    let unsaved_step = w.type_at_start(a, doc, "UNSAVED ");
    w.external_rewrite("rewritten elsewhere");

    let b = w.session();
    let result = w.load(b, &always_dead);

    assert_eq!(result.recovered.content, "UNSAVED base");
    assert_eq!(result.disk_content, "rewritten elsewhere");
    assert_eq!(done_seqs(&result), vec![unsaved_step]);
    assert_eq!(result.sync.kind, SyncKind::Diverged);
}

#[test]
fn an_outside_change_that_cuts_off_a_redo_tail_says_so() {
    let mut w = World::new("one");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    let saved = w.type_at_start(a, doc, "x");
    w.save(a, doc, "xone");
    w.type_at_start(a, doc, "y");
    w.undo_to(a, doc, saved);
    w.external_rewrite("rewritten elsewhere");

    let result = w.load(a, &alive);

    assert_eq!(result.recovered.content, "rewritten elsewhere");
    assert_eq!(result.history_losses, vec![HistoryLoss::RedoTailDropped]);
}

#[test]
fn an_outside_change_with_nothing_to_redo_loses_nothing() {
    let mut w = World::new("one");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    w.type_at_start(a, doc, "x");
    w.save(a, doc, "xone");
    w.external_rewrite("rewritten elsewhere");

    let result = w.load(a, &alive);

    assert_eq!(result.recovered.content, "rewritten elsewhere");
    assert_eq!(result.history_losses, Vec::new());
    assert!(result.disk_moved_under_clean_buffer);
}

#[test]
fn a_reload_of_an_unchanged_file_does_not_claim_the_disk_moved() {
    let mut w = World::new("one");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    w.type_at_start(a, doc, "x");
    w.save(a, doc, "xone");

    let result = w.load(a, &alive);

    assert!(!result.disk_moved_under_clean_buffer);
}

#[test]
fn a_buffer_undone_to_the_baseline_stays_when_the_disk_text_was_already_shown_over_it() {
    let mut w = World::new("one");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    w.type_at_start(a, doc, "x");
    w.external_rewrite("rewritten elsewhere");
    let b = w.session();
    assert_eq!(w.load(b, &always_dead).recovered.content, "xone");
    w.undo_to(b, doc, Seq(0));

    let c = w.session();
    let result = w.load(c, &always_dead);

    assert_eq!(result.recovered.content, "one");
    assert!(!result.disk_moved_under_clean_buffer);
    assert_eq!(result.sync.kind, SyncKind::DiskAhead);
}

#[test]
fn a_disk_text_shown_before_the_last_save_does_not_keep_a_buffer_at_that_save() {
    let mut w = World::new("one");
    let a = w.session();
    let doc = w.load(a, &alive).doc_id;
    w.type_at_start(a, doc, "x");
    w.external_rewrite("rewritten elsewhere");
    let b = w.session();
    w.load(b, &always_dead);
    w.save(b, doc, "xone");
    w.external_rewrite("rewritten elsewhere");

    let c = w.session();
    let result = w.load(c, &always_dead);

    assert_eq!(result.recovered.content, "rewritten elsewhere");
    assert!(result.disk_moved_under_clean_buffer);
}
