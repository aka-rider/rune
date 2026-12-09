use super::*;

fn window(opened_at: usize, edits: usize, moves: &[usize]) -> ReplicaWindow {
    let mut replica = Replica::binding(Backing::File, "base".to_string(), opened_at);
    for _ in 0..edits {
        replica.record_edit(ReplicaStep::new(&[], &[], &[], EditKind::Other));
    }
    for &local_pos in moves {
        replica.record_move(local_pos);
    }
    replica.take_window()
}

#[test]
fn a_window_whose_moves_land_on_the_journal_position_mirrors_it() {
    assert_eq!(window(0, 2, &[1]).mirrored_steps(1), Some(1));
}

#[test]
fn a_window_that_disagrees_with_the_journal_position_does_not_mirror_it() {
    assert_eq!(window(0, 2, &[1]).mirrored_steps(2), None);
}

#[test]
fn a_window_opened_over_existing_journal_steps_mirrors_only_the_steps_it_saw() {
    assert_eq!(window(3, 2, &[4]).mirrored_steps(4), Some(1));
}

#[test]
fn a_window_never_mirrors_a_move_to_before_it_opened() {
    assert_eq!(window(3, 1, &[2]).mirrored_steps(2), None);
}

#[test]
fn a_window_never_mirrors_a_move_to_a_redo_step_it_never_saw() {
    assert_eq!(window(3, 1, &[5]).mirrored_steps(5), None);
}

#[test]
fn a_window_with_no_steps_mirrors_nothing() {
    assert_eq!(window(0, 0, &[]).mirrored_steps(0), None);
}
