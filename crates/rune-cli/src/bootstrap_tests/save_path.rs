use super::harness::Launch;
use super::*;

const NOTES: &str = "/vault/notes.md";

fn notes_with_a_draft_behind_it(home: &Path) -> (Launch, Arc<Mem>) {
    let disk = Arc::new(Mem::new());
    disk.save_atomic(Path::new(NOTES), b"hello")
        .expect("seed the file");
    let mut run = Launch::named(home, Arc::clone(&disk) as _, NOTES);
    run.caret_to_end();
    run.type_text(" world");
    run.new_draft();
    run.type_text("a doomed draft");
    run.switch_to_tab(0);
    (run, disk)
}

#[test]
fn a_save_the_writer_cannot_queue_is_refused_and_recovery_stays_on_for_every_document() {
    let home = ScratchHome::new("save-queue-full");
    let (mut run, disk) = notes_with_a_draft_behind_it(&home.0);

    let stall = run.stall_store();
    run.save();

    assert!(
        run.recovery_enabled(),
        "one document's save must not switch recovery off for the others"
    );
    assert!(!run.save_in_flight(), "the refused save started nothing");
    assert!(
        run.newest_message().starts_with("save not started"),
        "the user must be told the save did not happen: {}",
        run.newest_message()
    );
    assert_eq!(
        disk.read(Path::new(NOTES)).expect("read the file"),
        b"hello"
    );

    run.unstall_store(stall);
    run.save();
    assert!(
        run.save_in_flight(),
        "the same save works once the writer drains"
    );
    run.switch_to_tab(1);
    run.close_discard();
    run.relaunch();

    assert_eq!(run.texts(), ["hello world"]);
}
