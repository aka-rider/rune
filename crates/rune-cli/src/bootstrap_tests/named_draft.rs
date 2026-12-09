use super::harness::Launch;
use super::*;

const NEW: &str = "/vault/new.md";

fn vault() -> (ScratchHome, Arc<Mem>) {
    (ScratchHome::new("named-draft"), Arc::new(Mem::new()))
}

#[test]
fn a_named_draft_quit_unsaved_returns_with_its_text_and_undo_history() {
    let (home, mem) = vault();
    let mut run = Launch::named(&home.0, mem, NEW);
    run.type_text("one");
    run.type_text(" two");

    run.relaunch();

    assert_eq!(run.texts(), ["one two"]);
    run.undo();
    assert_eq!(run.active_text(), "one");
}

#[test]
fn a_saved_named_draft_creates_its_file_and_saves_again_over_it() {
    let (home, mem) = vault();
    let mut run = Launch::named(&home.0, mem.clone(), NEW);
    run.type_text("one");
    run.save_and_settle();
    assert_eq!(mem.read(Path::new(NEW)).expect("file created"), b"one");

    run.type_text(" two");
    run.save_and_settle();

    assert_eq!(mem.read(Path::new(NEW)).expect("file saved"), b"one two");
}

#[test]
fn a_saved_named_draft_closed_keeps_its_file_history_for_the_next_open() {
    let (home, mem) = vault();
    let mut run = Launch::named(&home.0, mem, NEW);
    run.type_text("one");
    run.type_text(" two");
    run.save_and_settle();

    run.close_discard();
    run.relaunch_named(NEW);

    assert_eq!(run.texts(), ["one two"]);
    run.undo();
    assert_eq!(run.active_text(), "one");
}

#[test]
fn a_saved_named_draft_closed_is_not_recovered_as_a_draft() {
    let (home, mem) = vault();
    let mut run = Launch::named(&home.0, mem, NEW);
    run.type_text("one");
    run.save_and_settle();

    run.close_discard();
    run.relaunch_bare();

    assert_eq!(run.texts(), [""]);
}

#[test]
fn closing_a_saved_named_draft_reports_no_error() {
    let (home, mem) = vault();
    let mut run = Launch::named(&home.0, mem, NEW);
    run.type_text("one");
    run.save_and_settle();

    run.close_discard();

    let errors = run.error_messages();
    assert!(
        errors.is_empty(),
        "closing a saved draft must never report a store error: {errors:?}"
    );
}
