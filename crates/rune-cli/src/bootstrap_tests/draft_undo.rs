use super::harness::{Fault, Launch};
use super::*;

const NOTES: &str = "/vault/notes.md";

fn notes_launch(home: &Path) -> Launch {
    let mem = Mem::new();
    mem.save_atomic(Path::new(NOTES), b"hello")
        .expect("seed the file");
    Launch::named(home, Arc::new(mem), NOTES)
}

#[test]
#[ignore = "repro H5: a recovered draft has no undo lineage"]
fn a_draft_relaunched_after_quit_undoes_its_edits_step_by_step() {
    let home = ScratchHome::new("draft-undo");
    let mut run = Launch::bare(&home.0);
    run.type_text("one");
    run.type_text(" two");
    run.type_text(" three");

    run.relaunch();
    assert_eq!(run.active_text(), "one two three");
    run.undo();

    assert_eq!(run.active_text(), "one two");
}

#[test]
fn an_undo_survives_relaunch() {
    let home = ScratchHome::new("undo-survives");
    let mut run = notes_launch(&home.0);
    run.caret_to_end();
    run.type_text(" world");
    run.type_text("!");
    run.undo();
    assert_eq!(run.active_text(), "hello world");

    run.relaunch();
    assert_eq!(run.active_text(), "hello world");
    run.redo();

    assert_eq!(run.active_text(), "hello world!");
}

#[test]
#[ignore = "repro H6: a failed undo-pointer write leaves the undone edit in the journal"]
fn an_undo_whose_pointer_write_fails_does_not_resurrect_the_undone_edit_after_relaunch() {
    let home = ScratchHome::new("undo-pointer-fails");
    let mut run = notes_launch(&home.0);
    run.caret_to_end();
    run.type_text(" one");
    run.type_text(" two");
    {
        let _fault = Fault::inject(&run.db_path(), "session_documents", "INSERT");
        run.undo();
    }
    run.type_text(" three");
    let on_screen = run.active_text();
    assert_eq!(on_screen, "hello one three");

    run.relaunch();

    assert_eq!(run.active_text(), on_screen);
}
