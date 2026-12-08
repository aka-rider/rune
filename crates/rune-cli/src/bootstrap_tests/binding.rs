use super::harness::{Launch, WriteLock};
use super::*;

#[test]
fn an_undo_before_the_draft_row_binds_survives_restart() {
    let home = ScratchHome::new("undo-before-bind");
    let mut run = Launch::bare(&home.0);
    run.new_draft_unsettled();
    run.type_text_unsettled("one");
    run.type_text_unsettled(" two");
    run.undo_unsettled();
    let on_screen = run.active_text();
    assert_eq!(on_screen, "one", "test setup: the undo took effect");
    run.settle();

    run.relaunch();

    assert!(
        run.texts().contains(&on_screen),
        "the draft must come back as it was on screen: {:?}",
        run.texts()
    );
    assert!(
        !run.texts().iter().any(|text| text == "one two"),
        "the undone text must not come back: {:?}",
        run.texts()
    );
}

#[test]
fn an_undo_before_the_draft_row_binds_keeps_the_earlier_steps_undoable_after_restart() {
    let home = ScratchHome::new("undo-before-bind-history");
    let mut run = Launch::bare(&home.0);
    run.new_draft_unsettled();
    run.type_text_unsettled("one");
    run.type_text_unsettled(" two");
    run.type_text_unsettled(" three");
    run.undo_unsettled();
    run.settle();

    run.relaunch();
    let draft = run
        .texts()
        .iter()
        .position(|text| text == "one two")
        .expect("the draft comes back as it was on screen");
    run.switch_to_tab(u8::try_from(draft).expect("few tabs"));
    run.undo();

    assert_eq!(run.active_text(), "one");
}

#[test]
fn a_draft_closed_before_its_row_binds_leaves_no_row_behind() {
    let home = ScratchHome::new("close-before-bind");
    let mut run = Launch::bare(&home.0);
    let rows_before = run.scratch_row_count();
    run.new_draft_unsettled();
    run.type_text_unsettled("never bound");
    run.close_discard_unsettled();
    run.settle();

    assert_eq!(run.scratch_row_count(), rows_before);
}

#[test]
fn a_draft_whose_row_was_refused_is_recovered_once_the_store_answers_again() {
    let home = ScratchHome::new("row-refused-then-retried");
    let mut run = Launch::bare(&home.0);
    {
        let _lock = WriteLock::hold(&run.db_path());
        run.new_draft();
    }
    assert!(
        run.newest_message().contains("crash recovery unavailable"),
        "test setup: the refused row was reported: {}",
        run.newest_message()
    );

    run.type_text("typed after the store recovered");
    run.relaunch();

    assert!(
        run.texts()
            .contains(&"typed after the store recovered".to_string()),
        "the draft must be recoverable: {:?}",
        run.texts()
    );
}

#[test]
fn a_named_draft_that_lost_its_row_is_recovered_by_the_next_edit() {
    let home = ScratchHome::new("named-draft-row-lost");
    let mut run = Launch::named(&home.0, Arc::new(Mem::new()), "/vault/new.md");
    run.type_text("one");
    run.delete_rows_of_kind("scratch");
    run.type_text(" two");
    assert!(
        run.newest_message().contains("crash recovery unavailable"),
        "test setup: the lost row was reported: {}",
        run.newest_message()
    );

    run.type_text(" three");
    run.relaunch_named("/vault/new.md");

    assert_eq!(run.texts(), ["one two three"]);
}

#[test]
fn a_file_that_lost_its_row_stays_unrecoverable_instead_of_becoming_a_draft() {
    let home = ScratchHome::new("file-row-lost");
    let disk = Arc::new(Mem::new());
    disk.save_atomic(Path::new("/vault/notes.md"), b"hello")
        .expect("seed the file");
    let mut run = Launch::named(&home.0, disk, "/vault/notes.md");
    run.caret_to_end();
    run.type_text("A");
    run.delete_rows_of_kind("file");
    run.type_text("B");
    assert!(
        run.newest_message().contains("crash recovery unavailable"),
        "test setup: the lost row was reported: {}",
        run.newest_message()
    );

    run.type_text("C");

    assert_eq!(run.scratch_row_count(), 0);
    assert_eq!(run.active_text(), "helloABC");
}

#[test]
fn a_redo_after_the_draft_row_binds_survives_restart() {
    let home = ScratchHome::new("redo-after-bind");
    let mut run = Launch::bare(&home.0);
    run.new_draft_unsettled();
    run.type_text_unsettled("one");
    run.type_text_unsettled(" two");
    run.undo_unsettled();
    run.settle();
    run.redo();
    let on_screen = run.active_text();
    assert_eq!(on_screen, "one two", "test setup: the redo took effect");

    run.relaunch();

    assert!(
        run.texts().contains(&on_screen),
        "the draft must come back as it was on screen: {:?}",
        run.texts()
    );
}
