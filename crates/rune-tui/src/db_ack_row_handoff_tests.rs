#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;

use super::rebind_tests::{
    app_bound_at_old_md, app_bound_at_old_md_in, drain_db_ops, pump_next_load_ack,
};
use super::*;
use rune_db::{DbEvent, OpOutcome, Store};
use rune_vfs::Vfs;

fn dirty(app: &mut App, id: DocumentId) {
    let doc = app.doc_mut(id).expect("doc exists");
    let edited = doc.buffer().insert(0, "!! ").expect("edit applies");
    doc.install(edited, doc.cursors().clone());
}

fn open_after_external_rename(app: &mut App, vfs: &dyn Vfs) -> DocumentId {
    vfs.rename_excl(Path::new("/old.md"), Path::new("/new.md"))
        .expect("external rename");
    let b = crate::workspace::open_path(app, Path::new("/new.md")).expect("new.md opens");
    pump_next_load_ack(app);
    drain_db_ops(app);
    b
}

fn begin_save(app: &mut App, id: DocumentId) {
    let doc = app.doc_mut(id).expect("doc exists");
    let (version, content) = (doc.buffer().version(), Arc::from(doc.buffer().content()));
    doc.begin_save(version, content);
}

fn settle(app: &mut App) {
    crate::app::update(
        app,
        crate::runtime::Msg::Resize(80, 24),
        &mut crate::runtime::Effects::default(),
    );
    drain_db_ops(app);
}

fn assert_waits_on_own_draft(app: &App, b: DocumentId, file_row: Option<i64>) {
    let draft = app.doc_db_id(b);
    assert!(
        draft.is_some(),
        "the waiting tab journals its edits somewhere"
    );
    assert_ne!(draft, file_row, "the waiting tab never shares the held row");
}

fn assert_own_rows(app: &App, a: DocumentId, b: DocumentId, file_row: Option<i64>) {
    assert_eq!(
        app.doc_db_id(b),
        file_row,
        "the new tab holds the file's row"
    );
    assert!(
        app.doc_db_id(a).is_some(),
        "the old-path tab stays recoverable"
    );
    assert_ne!(app.doc_db_id(a), app.doc_db_id(b));
}

#[test]
fn a_holder_saving_keeps_the_row_until_its_save_resolves_and_then_hands_it_over() {
    let (mut app, a, vfs) = app_bound_at_old_md("the user's words");
    let file_row = app.doc_db_id(a);
    dirty(&mut app, a);
    begin_save(&mut app, a);

    let b = open_after_external_rename(&mut app, vfs.as_ref());

    assert_eq!(app.doc_db_id(a), file_row, "a saving tab is never moved");
    assert_waits_on_own_draft(&app, b, file_row);

    app.doc_mut(a).expect("doc exists").abandon_save();
    settle(&mut app);

    assert_own_rows(&app, a, b, file_row);
}

#[test]
fn a_holder_that_starts_a_merge_while_the_new_tab_waits_keeps_the_row_until_the_merge_ends() {
    let (mut app, a, vfs) = app_bound_at_old_md("the user's words");
    let file_row = app.doc_db_id(a);
    dirty(&mut app, a);
    begin_save(&mut app, a);
    let b = open_after_external_rename(&mut app, vfs.as_ref());
    crate::workspace::switch_to(&mut app, a);
    app.merge = crate::merge::MergeState::Pending {
        doc: a,
        generation: crate::generation::MergeGen::default(),
        intent: crate::merge::MergeIntent::Merge,
    };

    app.doc_mut(a).expect("doc exists").abandon_save();
    settle(&mut app);

    assert_eq!(app.doc_db_id(a), file_row, "a merging tab is never moved");
    assert_waits_on_own_draft(&app, b, file_row);

    crate::merge::auto_exit(&mut app);
    settle(&mut app);

    assert_own_rows(&app, a, b, file_row);
}

#[test]
fn a_holder_that_closes_while_the_new_tab_waits_leaves_the_row_to_it() {
    let (mut app, a, vfs) = app_bound_at_old_md("the user's words");
    let file_row = app.doc_db_id(a);
    dirty(&mut app, a);
    begin_save(&mut app, a);
    let b = open_after_external_rename(&mut app, vfs.as_ref());

    let _ = crate::workspace::close_now(&mut app, a, &mut crate::runtime::Effects::default());
    settle(&mut app);

    assert_eq!(app.doc_db_id(b), file_row);
}

#[test]
fn a_settled_holder_hands_the_row_over_within_the_same_load() {
    let (mut app, a, vfs) = app_bound_at_old_md("the user's words");
    let file_row = app.doc_db_id(a);
    dirty(&mut app, a);

    let b = open_after_external_rename(&mut app, vfs.as_ref());

    assert_own_rows(&app, a, b, file_row);
}

static NEXT_STORE_DIR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn fresh_db_path() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rune-tui-row-handoff-{}-{}",
        std::process::id(),
        NEXT_STORE_DIR.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("create the store dir");
    dir.join(rune_db::db_file_name(rune_db::SCHEMA_VERSION))
}

fn store_at(db_path: &Path, vfs: Arc<dyn Vfs + Send + Sync>, on_event: rune_db::OnEvent) -> Store {
    Store::open(db_path, vfs, on_event).expect("open store").0
}

struct Recovered {
    drafts: Vec<String>,
    new_md: String,
}

fn recovered_after_crash(db_path: &Path, vfs: Arc<dyn Vfs + Send + Sync>) -> Recovered {
    let bridge = crate::db::DbBridge::bootstrap();
    let store = store_at(db_path, vfs, bridge.on_event());
    store.set_liveness_check(Arc::new(|_pid, _started_at| false));
    let call = |op: Result<u64, rune_db::Error>| {
        let op = op.expect("enqueue");
        match bridge.wait_for_bootstrap_event(|evt| match evt {
            DbEvent::Ok { id, .. } | DbEvent::Err { id, .. } => *id == op,
            DbEvent::Fatal { .. } => true,
        }) {
            DbEvent::Ok { result, .. } => result,
            other => panic!("the restarted store must answer, got {other:?}"),
        }
    };
    let OpOutcome::Ids(ids) = call(store.recoverable_scratch(0)) else {
        panic!("RecoverableScratch answers with ids");
    };
    let drafts = ids
        .into_iter()
        .filter_map(
            |row| match call(store.reconstruct_scratch(rune_db::DocId(row))) {
                OpOutcome::Reconstructed(recovery) => recovery.map(|r| r.recovered.content),
                other => panic!("ReconstructScratch answers with a recovery, got {other:?}"),
            },
        )
        .collect();
    let OpOutcome::Load(load) = call(store.load(Path::new("/new.md"))) else {
        panic!("Load answers with a load result");
    };
    store.shutdown();
    Recovered {
        drafts,
        new_md: load.recovered.content,
    }
}

#[test]
fn a_crash_while_the_new_tab_waits_for_the_row_recovers_what_was_typed_in_it() {
    let db_path = fresh_db_path();
    let (mut app, a, vfs) = app_bound_at_old_md_in("the user's words", |vfs, on_event| {
        store_at(&db_path, vfs, on_event)
    });
    dirty(&mut app, a);
    begin_save(&mut app, a);
    let b = open_after_external_rename(&mut app, vfs.as_ref());
    assert_eq!(app.active, b, "test setup: the new tab has focus");

    crate::find::test_support::type_str(&mut app, "typed while waiting");
    drain_db_ops(&mut app);

    let recovered = recovered_after_crash(&db_path, Arc::clone(&vfs));
    assert!(
        recovered
            .drafts
            .iter()
            .any(|draft| draft.contains("typed while waiting")),
        "the waiting tab's edits survive a crash, recovered: {:?}",
        recovered.drafts
    );
}

#[test]
fn saving_the_waiting_tab_is_refused_with_a_reason_until_the_holder_settles() {
    let (mut app, a, vfs) = app_bound_at_old_md("the user's words");
    dirty(&mut app, a);
    begin_save(&mut app, a);
    let b = open_after_external_rename(&mut app, vfs.as_ref());
    crate::find::test_support::type_str(&mut app, "typed while waiting");

    let start = crate::save::trigger_save(
        &mut app,
        b,
        crate::save::SaveMode::Normal,
        crate::save::SaveOrigin::Interactive,
        &mut crate::runtime::Effects::default(),
    );

    assert_eq!(start, crate::save::SaveStart::Refused);
    assert!(
        crate::messages::newest_text(&app)
            .is_some_and(|text| text.contains("another tab is still saving or merging")
                && text.contains("kept in recovery")),
        "the refusal says why, got {:?}",
        crate::messages::newest_text(&app)
    );
}

#[test]
fn the_handed_over_tab_keeps_its_text_and_leaves_no_draft_behind() {
    let db_path = fresh_db_path();
    let (mut app, a, vfs) = app_bound_at_old_md_in("the user's words", |vfs, on_event| {
        store_at(&db_path, vfs, on_event)
    });
    let file_row = app.doc_db_id(a);
    dirty(&mut app, a);
    begin_save(&mut app, a);
    let b = open_after_external_rename(&mut app, vfs.as_ref());
    crate::find::test_support::type_str(&mut app, "typed while waiting");
    drain_db_ops(&mut app);
    let typed = app
        .doc(b)
        .expect("doc exists")
        .buffer()
        .content()
        .to_string();

    app.doc_mut(a).expect("doc exists").abandon_save();
    settle(&mut app);

    assert_own_rows(&app, a, b, file_row);
    assert_eq!(app.doc(b).expect("doc exists").buffer().content(), typed);
    let recovered = recovered_after_crash(&db_path, Arc::clone(&vfs));
    assert!(
        !recovered
            .drafts
            .iter()
            .any(|draft| draft.contains("typed while waiting")),
        "the temporary draft is forgotten once the file's row carries the text, recovered: {:?}",
        recovered.drafts
    );
    assert!(
        recovered.new_md.contains("typed while waiting"),
        "the file's row carries the handed-over text, recovered: {:?}",
        recovered.new_md
    );
}

#[test]
fn a_waiting_tab_the_store_cannot_record_does_not_claim_its_edits_are_in_recovery() {
    let (mut app, a, vfs) = app_bound_at_old_md("the user's words");
    dirty(&mut app, a);
    begin_save(&mut app, a);
    vfs.rename_excl(Path::new("/old.md"), Path::new("/new.md"))
        .expect("external rename");
    let b = crate::workspace::open_path(&mut app, Path::new("/new.md")).expect("new.md opens");
    app.db.as_mut().expect("store").degraded = true;
    pump_next_load_ack(&mut app);

    crate::save::trigger_save(
        &mut app,
        b,
        crate::save::SaveMode::Normal,
        crate::save::SaveOrigin::Interactive,
        &mut crate::runtime::Effects::default(),
    );

    let said = crate::messages::newest_text(&app).unwrap_or_default();
    assert!(said.contains("another tab is still saving"), "{said}");
    assert!(!said.contains("kept in recovery"), "{said}");
}
