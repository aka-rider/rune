//! WP6.S5 detection tests: `REDO-CLEAR`, `UNDO-TOTAL`, `REDO-TOTAL`.

use rune_core::buffer::BufferError;
use rune_core::coords::{BufferOffset, VisualCol};
use rune_core::cursor::{Cursor, CursorId};
use rune_core::undo::{EditKind, Step};
use rune_fuzz::action::Action;
use rune_fuzz::driver;
use rune_fuzz::invariant::{
    RedoOvershoot, UndoPress, redo_clear, redo_overshoot, redo_total, undo_back, undo_group,
    undo_round_trip, undo_total,
};
use rune_tui::keymap::{KeyCode, Mods};

use crate::support::{base_snapshot, key, sup};

// ---------------------------------------------------------------------
// REDO-CLEAR
// ---------------------------------------------------------------------

#[test]
fn redo_clear_detects_a_stale_redo_tail_after_a_new_edit() {
    let mut prev = base_snapshot("abc");
    prev.version = 1;
    prev.journal_len = 2;
    prev.journal_pos = 2; // no redo tail before this edit
    let mut next = base_snapshot("abcd");
    next.version = 2; // a new edit landed
    next.journal_len = 3; // Journal::push grew the log
    next.journal_pos = 2; // but pos was NOT advanced to journal_len — bug
    let v = redo_clear(&prev, &next)
        .expect("a new edit that doesn't clear the redo tail must trip REDO-CLEAR");
    assert_eq!(v.id, "REDO-CLEAR");
}

#[test]
fn redo_clear_accepts_a_new_edit_that_clears_the_tail() {
    let mut prev = base_snapshot("abc");
    prev.version = 1;
    prev.journal_len = 2;
    prev.journal_pos = 2;
    let mut next = base_snapshot("abcd");
    next.version = 2;
    next.journal_len = 3;
    next.journal_pos = 3; // journal_pos == journal_len: correctly cleared
    assert_eq!(redo_clear(&prev, &next), None);
}

#[test]
fn redo_clear_accepts_a_pure_undo_move_with_unchanged_journal_len() {
    // version bumps (G5) but journal_len is unchanged (a move_pos, not a
    // push) — REDO-CLEAR must not fire.
    let mut prev = base_snapshot("abcd");
    prev.version = 2;
    prev.journal_len = 2;
    prev.journal_pos = 2;
    let mut next = base_snapshot("abc");
    next.version = 3;
    next.journal_len = 2;
    next.journal_pos = 1;
    assert_eq!(redo_clear(&prev, &next), None);
}

// ---------------------------------------------------------------------
// UNDO-TOTAL / REDO-TOTAL
// ---------------------------------------------------------------------

/// A short real session, driven end to end through `driver::run` (which
/// now always performs the `UNDO-TOTAL`/`REDO-TOTAL` drive at session
/// end) — a clean session must trip nothing.
#[test]
fn undo_redo_total_clean_script_via_driver_trips_nothing() {
    let content = "seed content\n";
    let script = vec![
        Action::Type("abc".to_string()),
        Action::Key(key(KeyCode::Left, Mods::NONE)),
        Action::Type("xyz".to_string()),
        Action::Key(key(KeyCode::Backspace, Mods::NONE)),
    ];
    let result = driver::run(driver::DOC_PATH, content, &script);
    assert!(
        result.violation.is_none(),
        "{}",
        result
            .violation
            .as_ref()
            .map_or_default(|v| format!("{}: {}", v.id, v.message))
    );
}

#[test]
fn undo_total_detects_content_mismatch_after_reaching_journal_pos_zero() {
    let mut after = base_snapshot("MUTATED, not the seed");
    after.journal_pos = 0;
    after.journal_len = 3;
    let v = undo_total("original seed content", &after)
        .expect("journal_pos==0 but content != seed must trip UNDO-TOTAL");
    assert_eq!(v.id, "UNDO-TOTAL");
}

#[test]
fn undo_total_detects_bound_exhaustion() {
    let mut after = base_snapshot("original seed content");
    after.journal_pos = 2; // never reached 0 within the bound
    after.journal_len = 3;
    let v = undo_total("original seed content", &after)
        .expect("failing to reach journal_pos==0 within the bound must trip UNDO-TOTAL");
    assert_eq!(v.id, "UNDO-TOTAL");
}

#[test]
fn undo_total_accepts_converged_matching_content() {
    let mut after = base_snapshot("original seed content");
    after.journal_pos = 0;
    after.journal_len = 3;
    assert_eq!(undo_total("original seed content", &after), None);
}

#[test]
fn redo_total_detects_content_mismatch_after_reaching_the_target_pos() {
    let mut pre_undo = base_snapshot("the fully-edited content");
    pre_undo.journal_pos = 3; // the pos the session was actually at
    pre_undo.journal_len = 3;
    let mut after = base_snapshot("WRONG, not restored");
    after.journal_pos = 3; // reached the target pos...
    after.journal_len = 3;
    let v = redo_total(&pre_undo, &after).expect(
        "journal_pos==pre_undo.journal_pos but content != pre-undo content must trip REDO-TOTAL",
    );
    assert_eq!(v.id, "REDO-TOTAL");
}

#[test]
fn redo_total_detects_bound_exhaustion() {
    let mut pre_undo = base_snapshot("the fully-edited content");
    pre_undo.journal_pos = 3; // the pos the session was actually at
    pre_undo.journal_len = 3;
    let mut after = base_snapshot("the fully-edited content");
    after.journal_pos = 1; // never reached pre_undo.journal_pos within the bound
    after.journal_len = 3;
    let v = redo_total(&pre_undo, &after).expect(
        "failing to reach journal_pos==pre_undo.journal_pos within the bound must trip \
         REDO-TOTAL",
    );
    assert_eq!(v.id, "REDO-TOTAL");
}

#[test]
fn redo_total_accepts_converged_matching_content() {
    let mut pre_undo = base_snapshot("the fully-edited content");
    pre_undo.journal_pos = 3;
    pre_undo.journal_len = 3;
    let mut after = base_snapshot("the fully-edited content");
    after.journal_pos = 3;
    after.journal_len = 3;
    assert_eq!(redo_total(&pre_undo, &after), None);
}

/// Regression pin: the session's OWN last action can legitimately be an
/// undo, leaving `journal_pos < journal_len` with an intact redo tail when
/// the end-of-session drive begins. `REDO-TOTAL`'s target must be
/// `pre_undo.journal_pos` (here `2`), NOT `journal_len` (`5`) — driving
/// redo past `2` would walk past where the session actually left off.
#[test]
fn redo_total_accepts_a_mid_history_target_not_the_full_tip() {
    let mut pre_undo = base_snapshot("hel"); // session ended mid-history
    pre_undo.journal_pos = 2;
    pre_undo.journal_len = 5; // a live redo tail (3 more steps) exists
    let mut after = base_snapshot("hel"); // redo drive stopped back at the same pos
    after.journal_pos = 2;
    after.journal_len = 5;
    assert_eq!(redo_total(&pre_undo, &after), None);
}

fn cursor_at(offset: usize) -> Cursor {
    Cursor {
        position: BufferOffset(offset),
        anchor: BufferOffset(offset),
        desired_col: VisualCol(0),
        id: CursorId::FIRST,
    }
}

fn step(kind: EditKind, before: usize, after: usize) -> Step {
    Step {
        edits: Vec::new(),
        cursors_before: vec![cursor_at(before)],
        cursors_after: vec![cursor_at(after)],
        kind,
        seals_before: false,
    }
}

fn undo_of_all(history: &[Step]) -> Option<rune_fuzz::invariant::Violation> {
    let history: Vec<&Step> = history.iter().collect();
    undo_group(&UndoPress {
        history: &history,
        pos_before: history.len(),
        pos_after: 0,
    })
}

#[test]
fn undo_group_detects_an_isolated_step_taken_together_with_another() {
    let undone = [step(EditKind::Insert, 0, 1), step(EditKind::Paste, 1, 4)];
    let v = undo_of_all(&undone).expect("a paste must never share an undo press with a neighbour");
    assert_eq!(v.id, "UNDO-GROUP");
}

#[test]
fn undo_group_detects_a_press_crossing_a_sealed_step() {
    let sealed = Step {
        seals_before: true,
        ..step(EditKind::Insert, 1, 2)
    };
    let undone = [step(EditKind::Insert, 0, 1), sealed];
    let v = undo_of_all(&undone).expect("a sealed step must start its own group");
    assert_eq!(v.id, "UNDO-GROUP");
}

#[test]
fn undo_group_detects_a_press_crossing_a_cursor_move() {
    let undone = [step(EditKind::Insert, 0, 1), step(EditKind::Insert, 7, 8)];
    let v = undo_of_all(&undone).expect("a cursor move between steps must split the press");
    assert_eq!(v.id, "UNDO-GROUP");
}

#[test]
fn undo_group_detects_a_press_that_moved_the_journal_forward() {
    let history = [step(EditKind::Insert, 0, 1)];
    let history: Vec<&Step> = history.iter().collect();
    let v = undo_group(&UndoPress {
        history: &history,
        pos_before: 0,
        pos_after: 1,
    })
    .expect("an undo press never moves forward");
    assert_eq!(v.id, "UNDO-GROUP");
}

#[test]
fn undo_group_accepts_a_sealed_first_step_a_continuous_run_and_a_lone_paste() {
    let first_sealed = Step {
        seals_before: true,
        ..step(EditKind::Insert, 0, 1)
    };
    assert_eq!(
        undo_of_all(&[first_sealed, step(EditKind::Insert, 1, 2)]),
        None
    );
    assert_eq!(undo_of_all(&[step(EditKind::Paste, 0, 3)]), None);
    assert_eq!(undo_of_all(&[]), None);
}

#[test]
fn undo_round_trip_detects_a_redo_landing_past_where_the_undo_started() {
    let mut departed = base_snapshot("foo b");
    departed.journal_pos = 5;
    let mut landed = base_snapshot("foo bar");
    landed.journal_pos = 7;
    let v = undo_round_trip(&departed, &landed).expect("redo must land where undo started");
    assert_eq!(v.id, "UNDO-GROUP");
}

#[test]
fn undo_round_trip_accepts_a_redo_landing_where_the_undo_started() {
    let mut departed = base_snapshot("foo bar");
    departed.journal_pos = 7;
    let landed = departed.clone();
    assert_eq!(undo_round_trip(&departed, &landed), None);
}

#[test]
fn a_session_ending_inside_an_undo_group_trips_nothing() {
    let ctrl_m = Action::Key(key(
        KeyCode::Char('m'),
        Mods {
            ctrl: true,
            ..Mods::NONE
        },
    ));
    let actions = vec![
        Action::Type("!".to_string()),
        Action::DeliverDb,
        Action::DivergeDisk,
        Action::DeliverDb,
        ctrl_m,
        Action::DeliverDb,
        Action::Type("abc".to_string()),
        Action::Key(key(KeyCode::Char('z'), sup())),
    ];
    let result = driver::run(driver::DOC_PATH, "hello", &actions);
    assert!(
        result.violation.is_none(),
        "{}",
        result
            .violation
            .as_ref()
            .map_or_default(|v| format!("{}: {}", v.id, v.message))
    );
    assert!(result.merge_activated);
}

#[test]
fn undo_back_detects_an_undo_that_misses_where_the_first_undo_landed() {
    let mut first_landing = base_snapshot("!hello");
    first_landing.journal_pos = 2;
    let mut landed = base_snapshot("a!hello");
    landed.journal_pos = 3;
    let v = undo_back(&first_landing, &landed).expect("undo must land on the first landing");
    assert_eq!(v.id, "UNDO-GROUP");
    assert_eq!(undo_back(&first_landing, &first_landing.clone()), None);
}

fn landed_at(pos: usize, content: &str) -> rune_fuzz::snapshot::Snapshot {
    let mut landed = base_snapshot(content);
    landed.journal_pos = pos;
    landed
}

fn overshoot<'a>(
    pre_undo_pos: usize,
    group: Option<std::ops::Range<usize>>,
    replayed: Result<&'a str, &'a BufferError>,
    landed: &'a rune_fuzz::snapshot::Snapshot,
) -> RedoOvershoot<'a> {
    RedoOvershoot {
        pre_undo_pos,
        group,
        replayed,
        landed,
    }
}

#[test]
fn redo_overshoot_accepts_a_landing_on_the_end_of_the_group_the_session_stopped_inside() {
    let landed = landed_at(3, "abc");
    assert_eq!(
        redo_overshoot(&overshoot(2, Some(0..3), Ok("abc"), &landed)),
        None
    );
}

#[test]
fn redo_overshoot_detects_a_landing_past_the_group_end() {
    let landed = landed_at(4, "abcd");
    let v = redo_overshoot(&overshoot(2, Some(0..3), Ok("abcd"), &landed))
        .expect("a redo that runs past the group end must trip");
    assert_eq!(v.id, "UNDO-GROUP");
}

#[test]
fn redo_overshoot_detects_a_start_that_is_a_group_boundary() {
    let landed = landed_at(5, "abcde");
    let v = redo_overshoot(&overshoot(2, Some(2..5), Ok("abcde"), &landed))
        .expect("redo from a group boundary must stop on it, not overshoot");
    assert_eq!(v.id, "UNDO-GROUP");
}

#[test]
fn redo_overshoot_detects_a_start_past_the_journal() {
    let landed = landed_at(3, "abc");
    let v = redo_overshoot(&overshoot(3, None, Ok("abc"), &landed))
        .expect("a start with no group around it cannot be overshot");
    assert_eq!(v.id, "UNDO-GROUP");
}

#[test]
fn redo_overshoot_detects_content_the_journal_does_not_replay_to() {
    let landed = landed_at(3, "abX");
    let v = redo_overshoot(&overshoot(2, Some(0..3), Ok("abc"), &landed))
        .expect("redo content must match the journal replay");
    assert_eq!(v.id, "UNDO-GROUP");
}

#[test]
fn redo_overshoot_detects_a_journal_that_does_not_replay() {
    let landed = landed_at(3, "abc");
    let err = BufferError::OutOfBounds {
        start: 9,
        end: 9,
        len: 2,
    };
    let v = redo_overshoot(&overshoot(2, Some(0..3), Err(&err), &landed))
        .expect("a journal that cannot replay must trip");
    assert_eq!(v.id, "UNDO-GROUP");
}
