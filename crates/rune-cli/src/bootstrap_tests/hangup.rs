use super::harness::{Fault, Launch};
use super::*;

const NOTES: &str = "/vault/notes.md";

#[test]
fn a_hangup_drains_a_queued_forget_before_exit() {
    let home = ScratchHome::new("hangup-forget");
    let mut run = Launch::bare(&home.0);
    run.type_text("a doomed draft");
    run.new_draft();
    run.type_text("another draft");

    run.close_discard_unsettled();
    run.close_discard_unsettled();
    run.hangup();
    run.relaunch_after_hangup();

    assert_eq!(run.texts(), [""]);
}

#[test]
fn a_store_failure_during_the_exit_drain_reaches_the_user() {
    let home = ScratchHome::new("hangup-store-failure");
    let mut run = Launch::bare(&home.0);
    run.type_text("first");
    let _fault = Fault::inject(&run.db_path(), "events", "INSERT");
    run.type_text_unsettled(" second");

    let errors = run.hangup_reporting_store_errors();

    assert!(
        errors.iter().any(|error| error.contains("injected")),
        "the drained write failed, so the user must hear about it: {errors:?}"
    );
}

#[test]
fn a_hangup_quits_without_asking_and_leaves_unsaved_text_in_recovery() {
    let home = ScratchHome::new("hangup-dirty");
    let disk = Arc::new(Mem::new());
    disk.save_atomic(Path::new(NOTES), b"hello")
        .expect("seed the file");
    let mut run = Launch::named(&home.0, Arc::clone(&disk) as _, NOTES);
    run.caret_to_end();
    run.type_text(" world");

    run.hangup();

    assert_eq!(
        disk.read(Path::new(NOTES)).expect("read the file"),
        b"hello",
        "a hangup never materializes"
    );
    run.relaunch_after_hangup();
    assert_eq!(run.active_text(), "hello world");
}

#[test]
fn a_hangup_heals_a_lagging_journal_so_relaunch_shows_the_text_on_screen() {
    let home = ScratchHome::new("hangup-heals");
    let disk = Arc::new(Mem::new());
    disk.save_atomic(Path::new(NOTES), b"hello")
        .expect("seed the file");
    let mut run = Launch::named(&home.0, Arc::clone(&disk) as _, NOTES);
    run.caret_to_end();
    run.type_text(" one");
    run.type_text(" two");
    {
        let _fault = Fault::inject(&run.db_path(), "session_documents", "INSERT");
        run.undo();
    }

    run.hangup();
    run.relaunch_after_hangup();

    assert_eq!(run.active_text(), "hello one");
}

#[test]
fn a_heal_that_fails_at_quit_reaches_the_user() {
    let home = ScratchHome::new("hangup-heal-fails");
    let mut run = Launch::bare(&home.0);
    run.type_text("first");
    let _fault = Fault::inject(&run.db_path(), "events", "INSERT");
    run.type_text(" second");

    let errors = run.hangup_reporting_store_errors();

    assert!(
        errors.iter().any(|error| error.contains("injected")),
        "the quit-time resync failed, so the user must hear about it: {errors:?}"
    );
}

#[test]
fn a_document_the_quit_could_not_heal_is_named_in_the_exit_report() {
    let home = ScratchHome::new("hangup-unhealed");
    let mut run = Launch::bare(&home.0);
    run.type_text("first");
    let _fault = Fault::inject(&run.db_path(), "events", "INSERT");
    run.type_text(" second");

    let errors = run.hangup_reporting_store_errors();

    assert!(
        errors
            .iter()
            .any(|error| error.contains("the next launch may restore older text")),
        "the heal failed, so the exit report must say the journal lags: {errors:?}"
    );
}

#[test]
fn a_journal_write_failing_after_the_quit_is_healed_so_relaunch_shows_the_text_on_screen() {
    let home = ScratchHome::new("hangup-in-flight-failure");
    let disk = Arc::new(Mem::new());
    disk.save_atomic(Path::new(NOTES), b"hello")
        .expect("seed the file");
    let mut run = Launch::named(&home.0, Arc::clone(&disk) as _, NOTES);
    run.caret_to_end();
    run.type_text(" one");
    let fault = Fault::inject_when(&run.db_path(), "events", "INSERT", "NEW.kind = 'Paste'");
    run.type_text_unsettled(" two");

    let errors = run.hangup_reporting_store_errors();
    drop(fault);

    assert!(
        errors.iter().all(|error| error.contains("injected")),
        "only the failed write itself may be reported: {errors:?}"
    );
    run.relaunch_after_hangup();
    assert_eq!(run.active_text(), "hello one two");
}
