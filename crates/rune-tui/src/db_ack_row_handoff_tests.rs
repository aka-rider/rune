#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;

use super::rebind_tests::{app_bound_at_old_md, drain_db_ops, pump_next_load_ack};
use super::*;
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
    assert_eq!(app.doc_db_id(b), None, "the new tab waits for the row");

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
    assert_eq!(
        app.doc_db_id(b),
        None,
        "the new tab still waits for the row"
    );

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
