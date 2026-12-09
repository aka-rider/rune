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

const WORDS: &str = "words kept in the file";
const REAPPEAR_WARNING: &str = "may reappear as an Untitled draft";

fn draft_named_in(run: &mut Launch, mem: &Mem) {
    run.name_draft("fresh");
    let file = mem
        .read(Path::new("/fresh.md"))
        .expect("the draft was created");
    assert!(file.starts_with(WORDS.as_bytes()));
}

#[test]
fn a_draft_named_while_the_store_is_healthy_gives_no_reappear_warning() {
    let home = ScratchHome::new("named-healthy");
    let mem = Arc::new(Mem::new());
    let mut run = Launch::bare_on(&home.0, mem.clone());
    run.type_text(WORDS);

    draft_named_in(&mut run, &mem);

    assert!(!run.message_log().contains(REAPPEAR_WARNING));
    run.relaunch();
    assert!(run.texts().iter().all(|text| !text.contains(WORDS)));
}

#[test]
fn a_draft_named_after_the_store_died_warns_that_its_row_may_come_back() {
    let home = ScratchHome::new("named-dead");
    let mem = Arc::new(Mem::new());
    let mut run = Launch::bare_on(&home.0, mem.clone());
    run.type_text(WORDS);
    run.kill_store();

    draft_named_in(&mut run, &mem);

    let log = run.message_log();
    assert!(log.contains(REAPPEAR_WARNING), "{log}");
    run.relaunch();
    assert!(
        run.texts().iter().any(|text| text.contains(WORDS)),
        "the row the dead store could not forget is offered back, never lost"
    );
}

#[test]
fn a_draft_named_while_the_store_is_degraded_warns_that_its_row_may_come_back() {
    let home = ScratchHome::new("named-degraded");
    let mem = Arc::new(Mem::new());
    let mut run = Launch::bare_on(&home.0, mem.clone());
    run.type_text(WORDS);
    run.kill_store();
    run.type_text("!");
    assert!(!run.recovery_enabled(), "test setup: the store degraded");

    draft_named_in(&mut run, &mem);

    let log = run.message_log();
    assert!(log.contains(REAPPEAR_WARNING), "{log}");
}

#[test]
fn a_draft_named_after_the_store_failed_before_acking_its_row_warns_that_the_row_may_come_back() {
    let home = ScratchHome::new("named-unacked");
    let mem = Arc::new(Mem::new());
    let mut run = Launch::bare_on(&home.0, mem.clone());
    run.open_draft_while_the_store_dies();
    assert!(!run.recovery_enabled(), "test setup: the store degraded");
    run.type_text(WORDS);

    draft_named_in(&mut run, &mem);

    let log = run.message_log();
    assert!(log.contains(REAPPEAR_WARNING), "{log}");
}

#[test]
fn saving_a_named_draft_after_the_store_died_warns_that_its_row_may_come_back() {
    let home = ScratchHome::new("named-save-dead");
    let mem = Arc::new(Mem::new());
    let mut run = Launch::named(&home.0, mem.clone(), NEW);
    run.type_text(WORDS);
    run.kill_store();

    run.save_and_settle();

    assert!(
        mem.read(Path::new(NEW))
            .expect("file saved")
            .starts_with(WORDS.as_bytes())
    );
    let log = run.message_log();
    assert!(log.contains(REAPPEAR_WARNING), "{log}");
}

#[test]
fn renaming_a_named_draft_after_the_store_died_warns_that_its_row_may_come_back() {
    let home = ScratchHome::new("named-rename-dead");
    let mem = Arc::new(Mem::new());
    let mut run = Launch::named(&home.0, mem.clone(), NEW);
    run.type_text(WORDS);
    mem.save_atomic(Path::new(NEW), WORDS.as_bytes())
        .expect("the file appears beside the draft");
    run.kill_store();

    run.name_draft("2");

    assert!(mem.read(Path::new("/vault/new2.md")).is_ok());
    let log = run.message_log();
    assert!(log.contains(REAPPEAR_WARNING), "{log}");
}

#[test]
fn saving_a_named_draft_while_the_store_is_healthy_gives_no_reappear_warning() {
    let home = ScratchHome::new("named-save-healthy");
    let mem = Arc::new(Mem::new());
    let mut run = Launch::named(&home.0, mem, NEW);
    run.type_text(WORDS);

    run.save_and_settle();

    assert!(!run.message_log().contains(REAPPEAR_WARNING));
}
