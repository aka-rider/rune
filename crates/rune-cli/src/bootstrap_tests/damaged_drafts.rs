use super::dead_session_recovery::{db_path_under, mark_every_session_dead};
use super::harness::{Fault, Launch};
use super::*;

const OLDER: &str = "older draft";
const NEWER: &str = "newer draft";

fn leave_two_drafts_to_a_dead_session(home: &Path) -> PathBuf {
    let mut run = Launch::bare(home);
    run.type_text(OLDER);
    run.new_draft();
    run.type_text(NEWER);
    run.quit();
    let db_path = db_path_under(home);
    mark_every_session_dead(&db_path);
    db_path
}

fn older_draft_id(db_path: &Path) -> i64 {
    let conn = rune_db::open_raw_connection_at_path_for_test(db_path).expect("open db file");
    conn.query_row(
        "SELECT MIN(id) FROM documents WHERE kind = 'scratch'",
        [],
        |row| row.get(0),
    )
    .expect("the older draft row")
}

fn relaunch(home: &Path) -> AppGuard {
    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(Mem::new());
    bootstrap(&vfs, std::iter::empty(), Path::new("/"), Some(home)).expect("launch succeeds")
}

fn open_texts(app: &mut AppGuard) -> Vec<String> {
    let order = app.documents.order().to_vec();
    order
        .into_iter()
        .map(|id| app.doc(id).expect("doc").buffer().content().to_string())
        .collect()
}

fn recovery_is_on(app: &AppGuard) -> bool {
    app.db.as_ref().is_some_and(|db| !db.degraded)
}

fn errors(app: &AppGuard) -> Vec<String> {
    rune_tui::messages::errors_since(app, 0)
        .into_iter()
        .map(str::to_string)
        .collect()
}

fn corrupt_edits_of(db_path: &Path, doc_id: i64, edits: &str) {
    let conn = rune_db::open_raw_connection_at_path_for_test(db_path).expect("open db file");
    conn.execute(
        "UPDATE events SET edits = ?1 WHERE doc_id = ?2",
        rusqlite::params![edits, doc_id],
    )
    .expect("corrupt the journal rows");
    conn.execute("DELETE FROM snapshots WHERE doc_id = ?1", [doc_id])
        .expect("drop the snapshots that would hide the damage");
}

#[test]
fn a_draft_the_store_refuses_is_skipped_and_the_others_open_with_recovery_on() {
    let home = ScratchHome::new("draft-refused");
    let db_path = leave_two_drafts_to_a_dead_session(&home.0);
    let older = older_draft_id(&db_path);
    let _fault = Fault::inject_when(
        &db_path,
        "session_documents",
        "INSERT",
        &format!("NEW.doc_id = {older}"),
    );

    let mut app = relaunch(&home.0);

    assert_eq!(open_texts(&mut app), [NEWER]);
    assert!(recovery_is_on(&app));
    assert!(
        errors(&app).iter().any(|e| e.contains("skipped")),
        "the user must hear a draft was skipped: {:?}",
        errors(&app)
    );
}

#[test]
fn a_draft_whose_journal_cannot_replay_is_skipped_and_the_others_open_with_recovery_on() {
    let home = ScratchHome::new("draft-unreplayable");
    let db_path = leave_two_drafts_to_a_dead_session(&home.0);
    let older = older_draft_id(&db_path);
    corrupt_edits_of(
        &db_path,
        older,
        r#"[{"Start":900,"End":900,"Deleted":"","Insert":"x"}]"#,
    );

    let mut app = relaunch(&home.0);

    assert_eq!(open_texts(&mut app), [NEWER]);
    assert!(recovery_is_on(&app));
    assert!(errors(&app).iter().any(|e| e.contains("skipped")));
}

#[test]
fn a_store_wide_failure_keeps_every_recovered_draft_open_and_leaves_them_recoverable() {
    let home = ScratchHome::new("store-wide-mid-recovery");
    let db_path = leave_two_drafts_to_a_dead_session(&home.0);
    let older = older_draft_id(&db_path);
    corrupt_edits_of(&db_path, older, "{");

    let mut app = relaunch(&home.0);

    assert_eq!(open_texts(&mut app), [NEWER]);
    assert!(!recovery_is_on(&app));
    assert!(errors(&app).iter().any(|e| e.contains("recovery disabled")));
    drop(app);

    mark_every_session_dead(&db_path);
    let mut again = relaunch(&home.0);
    assert_eq!(open_texts(&mut again), [NEWER]);
}

fn press_undo(app: &mut AppGuard) {
    let undo = rune_tui::keymap::KeyInput {
        code: rune_tui::keymap::KeyCode::Char('z'),
        mods: rune_tui::keymap::Mods {
            shift: false,
            alt: false,
            ctrl: true,
            sup: false,
        },
    };
    rune_tui::app::update(
        app,
        rune_tui::runtime::Msg::Key(undo),
        &mut rune_tui::runtime::Effects::default(),
    );
}

#[test]
fn a_draft_kept_open_when_recovery_is_disabled_still_undoes_its_earlier_edits() {
    let home = ScratchHome::new("store-wide-keeps-undo");
    let mut run = Launch::bare(&home.0);
    run.type_text(OLDER);
    run.new_draft();
    run.type_text("one");
    run.type_text(" two");
    run.quit();
    let db_path = db_path_under(&home.0);
    mark_every_session_dead(&db_path);
    corrupt_edits_of(&db_path, older_draft_id(&db_path), "{");

    let mut app = relaunch(&home.0);
    assert!(!recovery_is_on(&app));
    assert_eq!(open_texts(&mut app), ["one two"]);
    press_undo(&mut app);

    assert_eq!(open_texts(&mut app), ["one"]);
}
