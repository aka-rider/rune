use super::harness::{Fault, Launch, WriteLock};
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
fn a_heal_that_fails_at_quit_names_the_document_and_the_reason() {
    let home = ScratchHome::new("hangup-heal-fails");
    let mut run = Launch::bare(&home.0);
    run.type_text("first");
    let _fault = Fault::inject(&run.db_path(), "events", "INSERT");
    run.type_text(" second");

    let errors = run.hangup_reporting_store_errors();

    assert!(
        errors.iter().any(|error| error.contains("injected")
            && error.contains("the next launch may restore older text")),
        "the quit-time resync failed, so the exit report must say why the journal lags: {errors:?}"
    );
}

#[test]
fn a_heal_the_writer_queue_refuses_still_carries_its_reason() {
    let home = ScratchHome::new("hangup-heal-refused");
    let mut run = Launch::bare(&home.0);
    run.type_text("first");
    let stall = run.stall_store();
    run.type_text_unsettled(" second");
    let mut stall = Some(stall);

    let errors = run.hangup_showing_frames(&mut || {
        if let Some(stall) = stall.take() {
            stall.release();
        }
    });

    let lagging: Vec<&String> = errors
        .iter()
        .filter(|error| error.contains("the next launch may restore older text"))
        .collect();
    assert!(
        matches!(lagging.as_slice(), [lag] if lag.contains("(writer queue full)")),
        "the report must name the document once and say why the heal failed: {errors:?}"
    );
}

#[test]
fn a_journal_write_failing_after_the_quit_is_healed_so_nothing_is_reported_and_relaunch_shows_the_text()
 {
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
        errors.is_empty(),
        "the failed write was healed before exit, so there is nothing to report: {errors:?}"
    );
    run.relaunch_after_hangup();
    assert_eq!(run.active_text(), "hello one two");
}

#[test]
fn typing_into_a_draft_that_is_still_binding_survives_a_hangup() {
    let home = ScratchHome::new("hangup-binding");
    let mut run = Launch::bare(&home.0);
    run.type_text("first");
    run.new_draft_unsettled();
    run.type_text_unsettled("sec");
    run.type_text_unsettled("ond");

    run.hangup();
    run.relaunch_after_hangup();

    let mut texts = run.texts();
    texts.sort();
    assert_eq!(texts, ["first", "second"]);
}

#[test]
fn a_store_failure_that_lands_after_the_exit_report_is_written_is_shown_once_by_the_next_launch() {
    let home = ScratchHome::new("hangup-late-store-failure");
    let disk = Arc::new(Mem::new());
    disk.save_atomic(Path::new(NOTES), b"hello")
        .expect("seed the file");
    let mut run = Launch::named(&home.0, Arc::clone(&disk) as _, NOTES);
    let fault = Fault::inject(&run.db_path(), "documents", "UPDATE");
    run.set_busy_timeout(std::time::Duration::from_secs(60));
    let lock = WriteLock::hold(&run.db_path());
    run.toggle_wrap_unsettled();
    let mut lock = Some(lock);

    let errors = run.hangup_showing_frames(&mut || drop(lock.take()));
    drop(fault);

    assert!(
        errors.iter().any(|error| error.contains("injected")),
        "test setup: the write failed after the store closed its report: {errors:?}"
    );
    run.relaunch_after_hangup();
    let shown = run.error_messages();
    assert!(
        shown.iter().any(|line| line.starts_with("last exit: recovery store:")
            && line.contains("injected")),
        "the next launch shows what failed after the store closed: {shown:?}"
    );

    run.relaunch();

    let again = run.error_messages();
    assert!(
        !again.iter().any(|line| line.starts_with("last exit:")),
        "a shown report is deleted: {again:?}"
    );
}

#[test]
fn a_hangup_after_the_store_died_keeps_what_was_lost_for_the_next_launch() {
    let home = ScratchHome::new("hangup-dead-store");
    let mut run = Launch::bare(&home.0);
    run.type_text("first");
    run.kill_store();
    run.type_text(" second");

    let errors = run.hangup_reporting_store_errors();
    run.relaunch_after_hangup();

    let lost: Vec<&String> = errors
        .iter()
        .filter(|error| !error.contains("exit report"))
        .collect();
    assert!(
        !lost.is_empty(),
        "test setup: the quit reports a loss: {errors:?}"
    );
    let shown = run.error_messages();
    assert!(
        lost.iter()
            .all(|line| shown.contains(&format!("last exit: {line}"))),
        "the next launch shows what the dead store could not keep: {shown:?}"
    );
}
