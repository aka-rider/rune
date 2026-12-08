use super::*;

fn window(journal_len: usize, edits: usize, moves: &[usize]) -> ReplicaWindow {
    let mut replica = Replica::binding("base".to_string(), journal_len);
    for _ in 0..edits {
        replica.record_edit(Step::default());
    }
    for &local_pos in moves {
        replica.record_move(local_pos, true);
    }
    replica.take_window()
}

#[test]
fn a_window_whose_moves_land_on_the_journal_position_mirrors_it() {
    assert!(window(0, 2, &[1]).mirrors_journal_at(1));
}

#[test]
fn a_window_that_disagrees_with_the_journal_position_does_not_mirror_it() {
    assert!(!window(0, 2, &[1]).mirrors_journal_at(2));
}

#[test]
fn a_window_opened_over_existing_journal_steps_never_mirrors_it() {
    assert!(!window(3, 1, &[0]).mirrors_journal_at(0));
}

#[test]
fn a_window_with_no_steps_mirrors_nothing() {
    assert!(!window(0, 0, &[]).mirrors_journal_at(0));
}
