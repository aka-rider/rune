use super::harness::Launch;
use super::*;

const NOTES: &str = "/vault/notes.md";
const THIRTY_ONE: &str = "0123456789012345678901234567890";

fn seeded(disk: &Mem, bytes: &[u8]) {
    disk.save_atomic(Path::new(NOTES), bytes)
        .expect("seed the file");
}

fn undo_to_the_start(run: &mut Launch) {
    for _ in 0..40 {
        run.undo();
    }
}

#[test]
fn a_draft_cut_to_under_half_of_the_file_is_recovered_with_its_undo_history() {
    let home = ScratchHome::new("recovered-shrink");
    let disk = Arc::new(Mem::new());
    seeded(&disk, THIRTY_ONE.as_bytes());
    let mut run = Launch::named(&home.0, Arc::clone(&disk) as _, NOTES);
    run.caret_to_end();
    run.backspace(25);
    assert_eq!(run.active_text(), "012345");

    run.hangup();
    run.relaunch_after_hangup();

    assert_eq!(run.active_text(), "012345");
    let log = run.message_log();
    assert!(
        !log.contains("crash recovery:"),
        "nothing was refused: {log}"
    );
    assert!(
        log.contains("much shorter than the file on disk"),
        "the user must be told the draft is a big cut: {log}"
    );
    undo_to_the_start(&mut run);
    assert_eq!(run.active_text(), THIRTY_ONE);
}

#[test]
fn a_draft_is_recovered_when_the_file_grew_past_double_its_length_meanwhile() {
    let home = ScratchHome::new("recovered-external-grow");
    let disk = Arc::new(Mem::new());
    seeded(&disk, b"hello");
    let mut run = Launch::named(&home.0, Arc::clone(&disk) as _, NOTES);
    run.type_text("x");
    run.hangup();
    seeded(
        &disk,
        b"hello, rewritten by another program into something long",
    );

    run.relaunch_after_hangup();

    assert_eq!(run.active_text(), "xhello");
    let log = run.message_log();
    assert!(
        !log.contains("crash recovery:"),
        "nothing was refused: {log}"
    );
    assert!(
        log.contains("the file on disk has changed"),
        "the user must be pointed at the merge: {log}"
    );
}

#[test]
fn a_clean_file_that_changed_on_disk_while_closed_shows_the_new_text_and_says_so() {
    let home = ScratchHome::new("clean-reload-notice");
    let disk = Arc::new(Mem::new());
    seeded(&disk, b"hello");
    let mut run = Launch::named(&home.0, Arc::clone(&disk) as _, NOTES);
    run.hangup();
    seeded(&disk, b"goodbye");

    run.relaunch_after_hangup();

    assert_eq!(run.active_text(), "goodbye");
    let log = run.message_log();
    assert!(
        log.contains(
            "notes.md changed on disk \u{2014} showing the new version (undo to see the previous)"
        ),
        "the user must hear the text on screen is not what they left: {log}"
    );
    run.undo();
    assert_eq!(run.active_text(), "hello");
}

#[test]
fn an_untouched_file_relaunches_without_a_changed_on_disk_notice() {
    let home = ScratchHome::new("clean-no-notice");
    let disk = Arc::new(Mem::new());
    seeded(&disk, b"hello");
    let mut run = Launch::named(&home.0, Arc::clone(&disk) as _, NOTES);
    run.hangup();

    run.relaunch_after_hangup();

    assert_eq!(run.active_text(), "hello");
    assert!(!run.message_log().contains("changed on disk"));
}
