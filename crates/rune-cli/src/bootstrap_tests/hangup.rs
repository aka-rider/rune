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
