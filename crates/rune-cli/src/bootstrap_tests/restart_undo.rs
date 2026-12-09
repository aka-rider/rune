use super::dead_session_recovery::{db_path_under, mark_every_session_dead};
use super::*;
use rune_core::buffer::AppliedEdit;
use rune_core::undo::EditKind;
use rune_db::{BindingToken, EditBatch, OpOutcome, Seq, TokenOrigin};

fn wait_ok(bridge: &rune_tui::db::DbBridge, op: u64) -> OpOutcome {
    match bridge.wait_for_bootstrap_event(|evt| match evt {
        rune_db::DbEvent::Ok { id, .. } | rune_db::DbEvent::Err { id, .. } => *id == op,
        rune_db::DbEvent::Fatal { .. } => true,
    }) {
        rune_db::DbEvent::Ok { result, .. } => result,
        other => panic!("expected an Ok ack, got {other:?}"),
    }
}

/// A previous run that typed `typed` one chunk at a time over `path`'s
/// content and then died without saving.
fn dead_session_that_typed(
    db_path: &Path,
    vfs: &Arc<dyn Vfs + Send + Sync>,
    path: &Path,
    typed: &[&str],
) {
    let bridge = rune_tui::db::DbBridge::bootstrap();
    let (store, _warning) =
        rune_db::Store::open(db_path, Arc::clone(vfs), bridge.on_event()).expect("open store");
    let doc_id = match wait_ok(&bridge, store.load(path).expect("enqueue load")) {
        OpOutcome::Load(load) => load.doc_id,
        other => panic!("expected a Load ack, got {other:?}"),
    };
    let token = BindingToken::next();
    let mut len = vfs.read(path).expect("read the file").len();
    for chunk in typed {
        let edit = AppliedEdit {
            start: len,
            end: len,
            deleted: String::new(),
            insert: (*chunk).to_string(),
        };
        len += chunk.len();
        let op = store
            .append_edit(
                doc_id,
                token,
                &TokenOrigin::at(Seq(0)),
                EditBatch {
                    edits: &[edit],
                    cursors_before: &[],
                    cursors_after: &[],
                    kind: EditKind::Other,
                },
            )
            .expect("enqueue append");
        assert!(matches!(wait_ok(&bridge, op), OpOutcome::Seq(_)));
    }
    store.shutdown();
}

#[test]
fn a_file_relaunched_after_a_crash_undoes_the_dead_sessions_edits_step_by_step() {
    let home = ScratchHome::new("restart-undo");
    let db_path = db_path_under(&home.0);
    let path = Path::new("/vault/notes.md");
    let mem = Mem::new();
    mem.save_atomic(path, b"hello").expect("seed the file");
    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(mem);
    dead_session_that_typed(&db_path, &vfs, path, &[" world", "!"]);
    mark_every_session_dead(&db_path);

    let mut app = bootstrap(
        &vfs,
        vec![OsString::from(path)].into_iter(),
        Path::new("/"),
        Some(&home.0),
    )
    .expect("relaunch should succeed");

    let id = app.active;
    assert_eq!(app.active_doc().buffer().content(), "hello world!");
    rune_tui::commands::edit::undo(&mut app, id);
    assert_eq!(app.active_doc().buffer().content(), "hello world");
    rune_tui::commands::edit::undo(&mut app, id);
    assert_eq!(app.active_doc().buffer().content(), "hello");
}

#[test]
fn a_crashed_history_past_the_cap_relaunches_with_a_truncation_notice_and_the_latest_thousand_steps()
 {
    let home = ScratchHome::new("restart-undo-cap");
    let db_path = db_path_under(&home.0);
    let path = Path::new("/vault/notes.md");
    let mem = Mem::new();
    mem.save_atomic(path, b"hello").expect("seed the file");
    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(mem);
    let chunks = vec!["x"; 1005];
    dead_session_that_typed(&db_path, &vfs, path, &chunks);
    mark_every_session_dead(&db_path);

    let mut app = bootstrap(
        &vfs,
        vec![OsString::from(path)].into_iter(),
        Path::new("/"),
        Some(&home.0),
    )
    .expect("relaunch should succeed");

    let id = app.active;
    assert!(
        rune_tui::messages::log_text(&app).contains("the undo history was too long"),
        "the user must hear that older steps were dropped: {}",
        rune_tui::messages::log_text(&app)
    );
    for _ in 0..1000 {
        rune_tui::commands::edit::undo(&mut app, id);
    }
    assert_eq!(app.active_doc().buffer().content(), "helloxxxxx");
    rune_tui::commands::edit::undo(&mut app, id);
    assert_eq!(app.active_doc().buffer().content(), "helloxxxxx");
}

#[test]
fn undoing_a_no_op_edit_while_the_bridge_is_in_flight_keeps_the_undone_text_across_relaunch() {
    let home = ScratchHome::new("restart-noop-rebase");
    let disk = Arc::new(Mem::new());
    disk.save_atomic(Path::new("/vault/notes.md"), b"hello")
        .expect("seed the file");
    let mut run = harness::Launch::named(&home.0, Arc::clone(&disk) as _, "/vault/notes.md");
    run.caret_to_end();
    run.type_text("A");
    {
        let _fault = harness::Fault::inject(&run.db_path(), "events", "INSERT");
        run.type_text("B");
    }
    run.select_one_char_left();
    run.type_text_unsettled("B");
    run.undo();
    run.type_text("F");
    run.undo();
    assert_eq!(run.active_text(), "helloAB");

    run.hangup();
    run.relaunch_after_hangup();

    assert_eq!(run.active_text(), "helloAB");
}

#[test]
fn redoing_past_a_journal_rebase_raises_no_error_and_survives_relaunch() {
    let home = ScratchHome::new("restart-redo-past-rebase");
    let disk = Arc::new(Mem::new());
    disk.save_atomic(Path::new("/vault/notes.md"), b"hello")
        .expect("seed the file");
    let mut run = harness::Launch::named(&home.0, Arc::clone(&disk) as _, "/vault/notes.md");
    run.caret_to_end();
    run.type_text("A");
    {
        let _fault = harness::Fault::inject(&run.db_path(), "events", "INSERT");
        run.type_text("B");
    }
    run.select_one_char_left();
    run.type_text_unsettled("B");
    run.type_text("C");
    run.type_text("D");
    run.undo();
    run.undo();
    run.undo();
    assert_eq!(run.active_text(), "helloAB");
    run.redo();
    run.redo();
    run.redo();
    assert_eq!(run.active_text(), "helloABCD");
    let errors = run.error_messages();
    assert!(
        errors.is_empty(),
        "the injected write failure was healed by the redo's bridge, so nothing stands reported: {errors:?}"
    );

    run.hangup();
    let journal_rows: i64 = rune_db::open_raw_connection_at_path_for_test(&run.db_path())
        .expect("open db file")
        .query_row("SELECT COUNT(*) FROM events", [], |row| row.get(0))
        .expect("count the journal rows");
    assert_eq!(
        journal_rows, 6,
        "A, the first bridge, then one bridge per redo step and the one for the undo below the floor"
    );
    run.relaunch_after_hangup();

    assert_eq!(run.active_text(), "helloABCD");
    run.undo();
    assert_eq!(run.active_text(), "helloABC");
    for _ in 0..3 {
        run.undo();
    }
    assert_eq!(run.active_text(), "hello");
}
