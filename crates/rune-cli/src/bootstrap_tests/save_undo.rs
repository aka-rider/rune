use super::harness::Launch;
use super::*;
use rune_db::SyncKind;

const NOTES: &str = "/vault/notes.md";

fn vault() -> (ScratchHome, Arc<Mem>) {
    let mem = Arc::new(Mem::new());
    mem.save_atomic(Path::new(NOTES), b"hello")
        .expect("seed the file");
    (ScratchHome::new("save-undo"), mem)
}

fn probe_by_leaving_and_returning(run: &mut Launch) {
    run.new_draft();
    run.switch_to_tab(0);
}

#[test]
fn a_file_saved_after_an_undo_relaunches_clean_with_its_undo_history() {
    let (home, mem) = vault();
    let mut run = Launch::named(&home.0, mem.clone(), NOTES);
    run.caret_to_end();
    run.type_text("A");
    run.type_text("B");
    run.undo();
    run.save_and_settle();

    run.relaunch();

    assert_eq!(run.active_text(), "helloA");
    assert!(!run.active_is_dirty());
    assert_eq!(run.active_sync(), Some(SyncKind::Clean));
    assert_eq!(mem.read(Path::new(NOTES)).expect("read"), b"helloA");
    run.undo();
    assert_eq!(run.active_text(), "hello");
    run.redo();
    run.redo();
    assert_eq!(run.active_text(), "helloAB");
}

#[test]
fn a_file_saved_after_an_undo_sees_a_later_disk_change_as_disk_ahead() {
    let (home, mem) = vault();
    let mut run = Launch::named(&home.0, mem.clone(), NOTES);
    run.caret_to_end();
    run.type_text("A");
    run.type_text("B");
    run.undo();
    run.save_and_settle();
    mem.save_atomic(Path::new(NOTES), b"helloA edited elsewhere")
        .expect("external edit");

    probe_by_leaving_and_returning(&mut run);

    assert_eq!(run.active_sync(), Some(SyncKind::DiskAhead));
}

#[test]
fn a_save_records_the_journal_position_of_the_text_it_wrote_even_with_writes_in_flight() {
    let (home, mem) = vault();
    let mut run = Launch::named(&home.0, mem, NOTES);
    run.caret_to_end();
    run.type_text("A");
    run.type_text_unsettled("B");
    run.save_and_settle();

    let conn = rune_db::open_raw_connection_at_path_for_test(&run.db_path()).expect("open db");
    let observed: i64 = conn
        .query_row(
            "SELECT seq FROM observations WHERE origin = 'save'",
            [],
            |row| row.get(0),
        )
        .expect("one save observation");
    let head: i64 = conn
        .query_row("SELECT MAX(seq) FROM events", [], |row| row.get(0))
        .expect("the journal has events");
    assert_eq!(observed, head);
}
