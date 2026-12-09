#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::*;

const WINDOW: usize = UNDO_WINDOW as usize;

fn typed(n: usize) -> Step {
    Step {
        edits: vec![AppliedEdit {
            start: n,
            end: n,
            deleted: String::new(),
            insert: "x".to_string(),
        }],
        seals_before: true,
        ..Step::default()
    }
}

fn journal_of(steps: usize) -> Journal {
    let mut journal = Journal::new();
    for n in 0..steps {
        journal.push(typed(n));
    }
    journal
}

#[test]
fn a_journal_at_the_window_forgets_nothing() {
    let journal = journal_of(WINDOW);

    assert_eq!(journal.floor(), 0);
    assert_eq!(journal.undo_steps(usize::MAX).count(), WINDOW);
}

#[test]
fn one_step_past_the_window_forgets_the_oldest_step() {
    let journal = journal_of(WINDOW + 1);

    assert_eq!(journal.pos(), WINDOW + 1, "positions never shift");
    assert_eq!(journal.floor(), 1);
    assert_eq!(journal.undo_steps(usize::MAX).count(), WINDOW);
    assert_eq!(
        journal.steps().next(),
        Some(&typed(1)),
        "the oldest kept step is the second one pushed"
    );
}

#[test]
fn undo_stops_at_the_floor_with_positions_counted_from_the_first_push() {
    let mut journal = journal_of(WINDOW + 5);
    let deepest = journal
        .undo_steps(usize::MAX)
        .last()
        .map(|(_, c)| c.target());

    assert_eq!(deepest, Some(5));
    journal.commit(JournalCommit(5));
    assert_eq!(journal.pos(), 5);
    assert!(journal.undo_peek().is_none(), "nothing below the floor");
    assert_eq!(journal.redo_peek().map(|(_, c)| c.target()), Some(6));
}

#[test]
fn a_restored_lineage_with_a_full_redo_tail_forgets_one_step_on_the_next_push() {
    let done: Vec<Step> = (0..WINDOW).map(typed).collect();
    let undone: Vec<Step> = (WINDOW..2 * WINDOW).map(typed).collect();
    let mut journal = Journal::from_parts(done, undone);

    journal.push(typed(0));

    assert_eq!(journal.len(), WINDOW);
    assert_eq!(journal.pos(), WINDOW + 1);
    assert_eq!(journal.floor(), 1);
}

#[test]
fn an_undo_after_forgetting_never_reaches_a_forgotten_position() {
    let mut journal = journal_of(WINDOW + 1);
    let targets: Vec<usize> = journal
        .undo_steps(usize::MAX)
        .map(|(_, c)| c.target())
        .collect();

    assert_eq!(targets.first(), Some(&WINDOW));
    assert_eq!(targets.last(), Some(&1));
    journal.commit(JournalCommit(1));
    assert_eq!(journal.group_of(1), Some(1..2));
    assert_eq!(journal.group_of(0), None);
}
