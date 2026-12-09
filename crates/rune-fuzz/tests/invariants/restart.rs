use std::path::PathBuf;

use rune_fuzz::invariant::{
    Disclosed, DocFacts, DocKey, PreviousText, RoundTrip, expects_previous_text, restart_drafts,
    restart_undo, restart_undo_round_trip,
};

fn draft_in(row: Option<i64>, text: &str, undo: usize) -> DocFacts {
    DocFacts {
        key: DocKey::Draft { row },
        content: text.to_string(),
        disk: None,
        dirty: true,
        undo_depth: undo,
        redo_depth: 0,
        history_loss_disclosed: false,
    }
}

fn draft(text: &str, undo: usize) -> DocFacts {
    draft_in(None, text, undo)
}

fn file(path: &str, text: &str, disk: &str, dirty: bool, undo: usize) -> DocFacts {
    DocFacts {
        key: DocKey::File(PathBuf::from(path)),
        content: text.to_string(),
        disk: Some(disk.to_string()),
        dirty,
        undo_depth: undo,
        redo_depth: 0,
        history_loss_disclosed: false,
    }
}

fn told_of_loss(facts: DocFacts) -> DocFacts {
    DocFacts {
        history_loss_disclosed: true,
        ..facts
    }
}

const NOTHING_DISCLOSED: Disclosed = Disclosed {
    exit_failed: false,
    session_degraded: false,
    recovery_degraded: false,
};

const SESSION_DEGRADED: Disclosed = Disclosed {
    session_degraded: true,
    ..NOTHING_DISCLOSED
};

const RECOVERY_DEGRADED: Disclosed = Disclosed {
    recovery_degraded: true,
    ..NOTHING_DISCLOSED
};

#[test]
fn a_closed_draft_that_comes_back_trips_restart_drafts() {
    let before = [draft("kept", 1)];
    let after = [draft("kept", 1), draft("closed earlier", 1)];
    let v = restart_drafts(&before, &[], &after, NOTHING_DISCLOSED)
        .expect("a resurrected draft must trip");
    assert_eq!(v.id, "RESTART-DRAFTS");
    assert!(v.message.contains("closed earlier"), "{}", v.message);
}

#[test]
fn a_closed_draft_with_the_same_text_as_an_open_one_still_trips_restart_drafts() {
    let before = [draft("same", 1)];
    let after = [draft("same", 1), draft("same", 1)];
    assert!(restart_drafts(&before, &[], &after, NOTHING_DISCLOSED).is_some());
}

#[test]
fn an_open_draft_that_goes_missing_trips_restart_drafts() {
    let before = [draft("one", 1), draft("two", 1)];
    let after = [draft("one", 1)];
    let v =
        restart_drafts(&before, &[], &after, NOTHING_DISCLOSED).expect("a lost draft must trip");
    assert!(v.message.contains("two"), "{}", v.message);
}

#[test]
fn an_open_draft_that_returns_with_other_text_trips_restart_drafts() {
    assert!(
        restart_drafts(
            &[draft("typed", 3)],
            &[],
            &[draft("typ", 3)],
            NOTHING_DISCLOSED
        )
        .is_some()
    );
}

#[test]
fn restart_drafts_ignores_order_and_blank_drafts() {
    let before = [draft("a", 1), draft("   \n", 2), draft("b", 1)];
    let after = [draft("b", 1), draft("a", 1), draft("", 0)];
    assert_eq!(
        restart_drafts(&before, &[], &after, NOTHING_DISCLOSED),
        None
    );
}

#[test]
fn a_dirty_file_whose_buffer_changed_across_the_restart_trips_restart_undo() {
    let before = [file("/a.md", "edited", "orig", true, 2)];
    let after = [file("/a.md", "other", "orig", true, 2)];
    let v = restart_undo(&before, &[], &after, NOTHING_DISCLOSED)
        .expect("a lost unsaved edit must trip");
    assert_eq!(v.id, "RESTART-UNDO");
}

#[test]
fn a_dirty_file_that_comes_back_as_the_disk_version_trips_restart_undo_whatever_was_said() {
    let before = [file("/a.md", "edited", "orig", true, 2)];
    let after = [file("/a.md", "orig", "orig", false, 0)];
    let disclosed = Disclosed {
        exit_failed: true,
        ..NOTHING_DISCLOSED
    };
    assert!(restart_undo(&before, &[], &after, NOTHING_DISCLOSED).is_some());
    assert!(restart_undo(&before, &[], &after, disclosed).is_some());
}

#[test]
fn a_file_that_does_not_reopen_trips_restart_undo() {
    let before = [file("/a.md", "edited", "orig", true, 2)];
    assert!(restart_undo(&before, &[], &[], NOTHING_DISCLOSED).is_some());
}

#[test]
fn an_undo_depth_change_trips_restart_undo_unless_the_loss_was_reported_for_that_document() {
    let before = [file("/a.md", "text", "text", false, 5)];
    let after = [file("/a.md", "text", "text", false, 1)];
    assert!(restart_undo(&before, &[], &after, NOTHING_DISCLOSED).is_some());
    let told = [told_of_loss(after[0].clone())];
    assert_eq!(restart_undo(&before, &[], &told, NOTHING_DISCLOSED), None);
}

#[test]
fn a_loss_reported_for_one_document_does_not_excuse_another_documents_undo_regression() {
    let before = [
        file("/a.md", "a", "a", false, 5),
        file("/b.md", "b", "b", false, 5),
    ];
    let after = [
        told_of_loss(file("/a.md", "a", "a", false, 1)),
        file("/b.md", "b", "b", false, 1),
    ];
    let v = restart_undo(&before, &[], &after, NOTHING_DISCLOSED)
        .expect("b.md lost its undo history without telling the user");
    assert!(v.message.contains("/b.md"), "{}", v.message);
}

#[test]
fn a_loss_reported_for_one_draft_does_not_excuse_another_drafts_undo_regression() {
    let before = [draft_in(Some(1), "one", 5), draft_in(Some(2), "two", 5)];
    let after = [
        told_of_loss(draft_in(Some(1), "one", 1)),
        draft_in(Some(2), "two", 1),
    ];
    assert!(restart_undo(&before, &[], &after, NOTHING_DISCLOSED).is_some());
}

#[test]
fn a_draft_lost_to_a_degraded_store_the_user_was_told_about_is_excused() {
    let before = [draft_in(Some(1), "kept", 2)];
    assert!(restart_drafts(&before, &[], &[], NOTHING_DISCLOSED).is_some());
    assert_eq!(restart_drafts(&before, &[], &[], RECOVERY_DEGRADED), None);
    assert!(restart_undo(&before, &[], &[], NOTHING_DISCLOSED).is_some());
    assert_eq!(restart_undo(&before, &[], &[], RECOVERY_DEGRADED), None);
}

#[test]
fn a_degraded_store_never_excuses_a_closed_draft_coming_back() {
    let before = [draft("kept", 1)];
    let after = [draft("kept", 1), draft("closed earlier", 1)];
    let v = restart_drafts(&before, &[], &after, RECOVERY_DEGRADED)
        .expect("a resurrected draft is never the degraded store's doing");
    assert!(v.message.contains("closed earlier"), "{}", v.message);
}

#[test]
fn a_degraded_store_excuses_a_shorter_undo_history() {
    let before = [file("/a.md", "text", "text", false, 5)];
    let shorter = [file("/a.md", "text", "text", false, 0)];
    assert_eq!(
        restart_undo(&before, &[], &shorter, RECOVERY_DEGRADED),
        None
    );
}

#[test]
fn a_clean_file_reopens_showing_the_disk_version_even_when_the_disk_moved_on() {
    let before = [file("/a.md", "old", "new", false, 3)];
    let after = [file("/a.md", "new", "new", false, 4)];
    assert_eq!(restart_undo(&before, &[], &after, NOTHING_DISCLOSED), None);
}

#[test]
fn a_clean_file_that_reopens_as_something_other_than_the_disk_trips_restart_undo() {
    let before = [file("/a.md", "old", "new", false, 3)];
    let after = [file("/a.md", "old", "new", false, 3)];
    let v = restart_undo(&before, &[], &after, NOTHING_DISCLOSED)
        .expect("a stale clean buffer must trip");
    assert!(v.message.contains("no unsaved changes"), "{}", v.message);
}

#[test]
fn drafts_pair_by_recovery_row_so_a_swapped_depth_trips_restart_undo() {
    let before = [draft_in(Some(1), "a", 1), draft_in(Some(2), "b", 4)];
    let after = [draft_in(Some(1), "a", 4), draft_in(Some(2), "b", 1)];
    assert!(restart_undo(&before, &[], &after, NOTHING_DISCLOSED).is_some());
    assert_eq!(restart_undo(&before, &[], &before, NOTHING_DISCLOSED), None);
}

fn trip(reached_floor: bool, reached_start: bool, after: &str) -> RoundTrip {
    RoundTrip {
        key: DocKey::Draft { row: None },
        before: "text".to_string(),
        reached_undo_floor: reached_floor,
        reached_redo_start: reached_start,
        after: after.to_string(),
        previous: None,
    }
}

#[test]
fn an_undo_redo_round_trip_must_converge_and_reproduce_the_text() {
    assert_eq!(restart_undo_round_trip(&trip(true, true, "text")), None);
    for bad in [
        trip(false, true, "text"),
        trip(true, false, "text"),
        trip(true, true, "texx"),
    ] {
        let v = restart_undo_round_trip(&bad).expect("a broken round trip must trip");
        assert_eq!(v.id, "RESTART-UNDO");
    }
}

#[test]
fn the_text_a_clean_file_was_left_with_must_be_one_undo_away_after_a_reload() {
    let with = |one_undo_back: &str| RoundTrip {
        previous: Some(PreviousText {
            expected: "old".to_string(),
            one_undo_back: one_undo_back.to_string(),
        }),
        ..trip(true, true, "text")
    };
    assert_eq!(restart_undo_round_trip(&with("old")), None);
    let v = restart_undo_round_trip(&with("text")).expect("an unreachable old text must trip");
    assert_eq!(v.id, "RESTART-UNDO");
}

#[test]
fn only_a_clean_file_whose_text_moved_with_its_history_intact_expects_the_old_text_back() {
    let moved = file("/a.md", "new", "new", false, 4);
    let held = |dirty: bool, text: &str| [file("/a.md", text, "new", dirty, 3)];
    assert_eq!(
        expects_previous_text(&held(false, "old"), &moved, NOTHING_DISCLOSED),
        Some("old".to_string())
    );
    assert_eq!(
        expects_previous_text(&held(true, "old"), &moved, NOTHING_DISCLOSED),
        None
    );
    assert_eq!(
        expects_previous_text(&held(false, "new"), &moved, NOTHING_DISCLOSED),
        None
    );
    assert_eq!(
        expects_previous_text(
            &held(false, "old"),
            &moved,
            Disclosed {
                exit_failed: true,
                ..NOTHING_DISCLOSED
            }
        ),
        None
    );
    assert_eq!(
        expects_previous_text(
            &held(false, "old"),
            &told_of_loss(moved.clone()),
            NOTHING_DISCLOSED
        ),
        None
    );
    assert_eq!(
        expects_previous_text(&[draft("old", 1)], &draft("new", 1), NOTHING_DISCLOSED),
        None
    );
}

#[test]
fn a_loss_reported_for_one_of_two_drafts_with_the_same_text_is_not_charged_to_the_other() {
    let before = [draft_in(Some(1), "same", 3), draft_in(Some(2), "same", 5)];
    let after = [
        draft_in(Some(1), "same", 3),
        told_of_loss(draft_in(Some(2), "same", 0)),
    ];
    assert_eq!(restart_undo(&before, &[], &after, NOTHING_DISCLOSED), None);
    let other_lost_silently = [
        told_of_loss(draft_in(Some(1), "same", 0)),
        draft_in(Some(2), "same", 3),
    ];
    assert!(restart_undo(&before, &[], &other_lost_silently, NOTHING_DISCLOSED).is_some());
}

#[test]
fn a_draft_whose_recovery_row_does_not_come_back_trips_restart_undo() {
    let before = [draft_in(Some(1), "same", 3)];
    let after = [draft_in(Some(2), "same", 3)];
    let v = restart_undo(&before, &[], &after, NOTHING_DISCLOSED).expect("a lost row must trip");
    assert!(v.message.contains("recovery row 1"), "{}", v.message);
}

#[test]
fn a_draft_without_a_known_recovery_row_is_not_compared_by_depth() {
    let before = [draft_in(None, "same", 5)];
    let after = [draft_in(Some(1), "same", 0)];
    assert_eq!(restart_undo(&before, &[], &after, NOTHING_DISCLOSED), None);
}

#[test]
fn a_draft_the_store_file_kept_through_a_degraded_session_may_come_back() {
    let stranded = [draft_in(Some(1), "kept in the file", 2)];
    let after = [draft_in(Some(1), "kept in the file", 2)];
    assert_eq!(
        restart_drafts(&[], &stranded, &after, SESSION_DEGRADED),
        None
    );
    assert_eq!(restart_undo(&[], &stranded, &after, SESSION_DEGRADED), None);
}

#[test]
fn a_draft_the_store_file_kept_must_come_back_when_the_reopen_is_healthy() {
    let stranded = [draft_in(Some(1), "kept in the file", 2)];
    let v = restart_drafts(&[], &stranded, &[], SESSION_DEGRADED)
        .expect("a stranded draft a healthy reopen loses must trip");
    assert!(v.message.contains("kept in the file"), "{}", v.message);
    assert!(restart_undo(&[], &stranded, &[], SESSION_DEGRADED).is_some());
    assert_eq!(
        restart_drafts(&[], &stranded, &[], RECOVERY_DEGRADED),
        None,
        "a reopen that is itself degraded cannot read the file"
    );
}

#[test]
fn a_draft_neither_open_nor_kept_by_the_file_is_resurrected_even_after_a_degraded_session() {
    let before = [draft("typed while degraded", 1)];
    let stranded = [draft_in(Some(1), "kept in the file", 1)];
    let after = [
        draft_in(Some(1), "kept in the file", 1),
        draft_in(Some(2), "closed long ago", 1),
    ];
    let v = restart_drafts(&before, &stranded, &after, SESSION_DEGRADED)
        .expect("a draft nobody had open must trip");
    assert!(v.message.contains("closed long ago"), "{}", v.message);
}

#[test]
fn a_draft_typed_on_a_degraded_store_is_not_expected_back() {
    let before = [draft("typed while degraded", 1)];
    assert_eq!(restart_drafts(&before, &[], &[], SESSION_DEGRADED), None);
}

#[test]
fn unsaved_file_text_a_degraded_store_cannot_hold_may_reopen_only_as_the_disk_text() {
    let before = [file("/a.md", "edited", "orig", true, 2)];
    let from_disk = [file("/a.md", "orig", "orig", false, 0)];
    let garbled = [file("/a.md", "edit", "orig", true, 1)];
    for disclosed in [SESSION_DEGRADED, RECOVERY_DEGRADED] {
        assert_eq!(restart_undo(&before, &[], &from_disk, disclosed), None);
        assert!(restart_undo(&before, &[], &garbled, disclosed).is_some());
    }
}

#[test]
fn a_file_whose_disk_did_not_move_reopens_with_the_unsaved_text_the_store_file_kept() {
    let before = [file("/a.md", "orig", "orig", false, 0)];
    let stranded = [file("/a.md", "kept edit", "orig", true, 3)];
    let reopened = [file("/a.md", "kept edit", "orig", true, 3)];
    let other = [file("/a.md", "neither", "orig", true, 3)];
    let from_disk = [file("/a.md", "orig", "orig", false, 0)];
    assert_eq!(
        restart_undo(&before, &stranded, &reopened, SESSION_DEGRADED),
        None
    );
    assert!(restart_undo(&before, &stranded, &other, SESSION_DEGRADED).is_some());
    assert!(restart_undo(&before, &stranded, &from_disk, SESSION_DEGRADED).is_some());
}
