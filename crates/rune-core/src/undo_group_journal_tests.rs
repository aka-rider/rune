#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::tests::{Script, step, undo_group_sizes};
use crate::undo::{EditKind, Journal, Step};

fn redo_group_sizes(journal: &mut Journal) -> Vec<usize> {
    let mut sizes = Vec::new();
    while journal.redo_group_len() > 0 {
        let len = journal.redo_group_len();
        sizes.push(len);
        for _ in 0..len {
            let (_, token) = journal.redo_peek().expect("a step to redo");
            journal.commit(token);
        }
    }
    sizes
}

fn group_shape(journal: &Journal) -> (Vec<usize>, Vec<usize>) {
    let undone = undo_group_sizes(&mut journal.clone());
    let redone = redo_group_sizes(&mut journal.clone());
    (undone, redone)
}

#[test]
fn a_sealed_step_starts_a_group_typing_would_have_joined() {
    assert_eq!(
        Script::new().typed("ab").sealed().typed("cd").groups(),
        [2, 2]
    );
}

#[test]
fn a_seal_marks_only_the_next_pushed_step() {
    let mut journal = Journal::new();
    journal.push(step(EditKind::Insert, 0, 1, ("", "a")));
    journal.seal();
    journal.seal();
    let pushed = journal.push(step(EditKind::Insert, 1, 2, ("", "b")));
    assert!(pushed.seals_before);
    journal.push(step(EditKind::Insert, 2, 3, ("", "c")));
    let seals: Vec<bool> = journal.steps().map(|s| s.seals_before).collect();
    assert_eq!(seals, [false, true, false]);
}

#[test]
fn moving_through_the_journal_seals_it() {
    let mut journal = Script::new().typed("foo bar").journal();
    let (_, token) = journal.undo_peek().expect("a step to undo");
    journal.commit(token);
    journal.push(step(EditKind::Insert, 6, 7, ("", "x")));
    assert_eq!(undo_group_sizes(&mut journal), [3, 3, 1]);
}

#[test]
fn undo_from_the_middle_of_a_group_reaches_its_start_and_redo_its_end() {
    let mut journal = Script::new().typed("ab").sealed().typed("cde").journal();
    let (_, token) = journal.undo_peek().expect("a step to undo");
    journal.commit(token);
    assert_eq!(journal.pos(), 4);
    assert_eq!(journal.undo_group_len(), 2);
    assert_eq!(journal.redo_group_len(), 1);
}

#[test]
fn an_empty_journal_has_no_groups() {
    let journal = Journal::new();
    assert_eq!((journal.undo_group_len(), journal.redo_group_len()), (0, 0));
    let rebuilt = Journal::from_parts(Vec::new(), Vec::new());
    assert_eq!((rebuilt.undo_group_len(), rebuilt.redo_group_len()), (0, 0));
}

#[test]
fn a_single_step_is_a_group_of_one_in_either_direction() {
    let mut journal = Script::new().typed("a").journal();
    assert_eq!((journal.undo_group_len(), journal.redo_group_len()), (1, 0));
    let (_, token) = journal.undo_peek().expect("a step to undo");
    journal.commit(token);
    assert_eq!((journal.undo_group_len(), journal.redo_group_len()), (0, 1));
}

#[test]
fn redo_groups_mirror_undo_groups() {
    let mut journal = Script::new()
        .typed("foo  bar\nbaz")
        .backspaced("z")
        .backspaced("a")
        .pasted("q")
        .journal();
    let undone = undo_group_sizes(&mut journal);
    assert_eq!(redo_group_sizes(&mut journal), undone);
}

#[test]
fn from_parts_groups_like_live_pushes() {
    let script = Script::new()
        .typed("foo  bar\nbaz")
        .backspaced("z")
        .pasted("q")
        .cursor_moved_to(0)
        .typed("x");
    for split in 0..=script.steps.len() {
        let mut live = script.journal();
        while live.pos() > split {
            let (_, token) = live.undo_peek().expect("a step to undo");
            live.commit(token);
        }
        let (done, undone) = script.steps.split_at(split);
        let replayed = Journal::from_parts(done.to_vec(), undone.to_vec());
        assert!(replayed.steps().eq(live.steps()), "split at {split}");
        assert_eq!(replayed.pos(), live.pos(), "split at {split}");
        assert_eq!(
            group_shape(&replayed),
            group_shape(&live),
            "split at {split}"
        );
    }
}

#[test]
fn truncating_redo_tail_rebuilds_the_same_journal_as_fresh_pushes() {
    let mut journal = Script::new().typed("foo  bar").journal();
    while journal.pos() > 4 {
        let (_, token) = journal.undo_peek().expect("a step to undo");
        journal.commit(token);
    }
    let next = step(EditKind::Insert, 4, 5, ("", "x"));
    journal.push(next.clone());

    let mut fresh_steps = Script::new().typed("foo ").steps;
    fresh_steps.push(Step {
        seals_before: true,
        ..next
    });
    assert_eq!(journal, Journal::from_parts(fresh_steps, Vec::new()));
    assert_eq!(undo_group_sizes(&mut journal), [3, 1, 1]);
}

#[test]
fn group_of_names_the_whole_group_around_any_of_its_steps() {
    let journal = Script::new().typed("ab").sealed().typed("cde").journal();
    assert_eq!(journal.group_of(0), Some(0..2));
    assert_eq!(journal.group_of(1), Some(0..2));
    assert_eq!(journal.group_of(2), Some(2..5));
    assert_eq!(journal.group_of(4), Some(2..5));
}

#[test]
fn group_of_a_step_past_the_journal_is_none() {
    let journal = Script::new().typed("ab").journal();
    assert_eq!(journal.group_of(2), None);
    assert_eq!(journal.group_of(usize::MAX), None);
    assert_eq!(Journal::new().group_of(0), None);
}
