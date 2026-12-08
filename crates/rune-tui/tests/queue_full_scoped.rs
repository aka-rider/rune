#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod rename_common;

use rename_common::{
    active_path, app_with_store, bound_draft_session, commit_name, ctrl, next_event, send, sup,
    type_text,
};
use rune_db::SyncKind;
use rune_tui::merge::MergeState;
use rune_tui::messages;
use rune_tui::pane::Pane;
use rune_tui::runtime::{CmdKind, Msg};
use std::path::Path;

fn recovery_on(app: &rune_tui::app::App) -> bool {
    !app.db.as_ref().unwrap().degraded
}

#[test]
fn a_rename_the_writer_cannot_queue_is_refused_and_the_title_keeps_the_name_being_typed() {
    let mem = rename_common::seeded_vfs();
    let (mut app, _bridge) = app_with_store(&mem);
    let _stall = app
        .db
        .as_ref()
        .unwrap()
        .store
        .stall_writer_for_test()
        .unwrap();

    rename_common::rename_to(&mut app, "b.md");

    assert!(recovery_on(&app));
    assert!(
        messages::newest_text(&app)
            .unwrap()
            .starts_with("rename not started"),
        "{:?}",
        messages::newest_text(&app)
    );
    assert_eq!(app.focus(), Pane::Title, "the typed name stays editable");
    assert_eq!(active_path(&app).as_deref(), Some(Path::new("/root/a.md")));
}

#[test]
fn a_draft_name_the_writer_cannot_queue_is_refused_and_the_draft_stays_unnamed() {
    let (mut session, _mem) = bound_draft_session();
    let _stall = session
        .app()
        .db
        .as_ref()
        .unwrap()
        .store
        .stall_writer_for_test()
        .unwrap();

    commit_name(&mut session, "named");

    let app = session.app();
    assert!(recovery_on(app));
    assert!(
        messages::newest_text(app)
            .unwrap()
            .starts_with("name not applied"),
        "{:?}",
        messages::newest_text(app)
    );
    assert!(app.active_doc().path().is_none());
    assert_eq!(app.focus(), Pane::Title);
}

#[test]
fn a_merge_the_writer_cannot_queue_is_not_started_and_recovery_stays_on() {
    let mem = rename_common::seeded_vfs();
    let (mut app, _bridge) = app_with_store(&mem);
    app.active_doc_mut().last_sync = Some(SyncKind::Diverged);
    let _stall = app
        .db
        .as_ref()
        .unwrap()
        .store
        .stall_writer_for_test()
        .unwrap();

    send(&mut app, ctrl('m'));

    assert!(recovery_on(&app));
    assert_eq!(app.merge, MergeState::Inactive);
    assert!(
        messages::newest_text(&app)
            .unwrap()
            .starts_with("merge not started"),
        "{:?}",
        messages::newest_text(&app)
    );
}

#[test]
fn a_published_save_the_writer_cannot_record_says_so_and_keeps_recovery_on() {
    let mem = rename_common::seeded_vfs();
    let (mut app, bridge) = app_with_store(&mem);
    type_text(&mut app, "!");
    let mut effects = send(&mut app, sup('s'));
    let publish = loop {
        if let Some(at) = effects
            .cmds
            .iter()
            .position(|cmd| cmd.kind() == CmdKind::Save)
        {
            break effects.cmds.swap_remove(at);
        }
        rune_tui::app::update(&mut app, Msg::Db(next_event(&bridge)), &mut effects);
    };
    let _stall = app
        .db
        .as_ref()
        .unwrap()
        .store
        .stall_writer_for_test()
        .unwrap();

    send(&mut app, publish.run().expect("the publish Cmd replies"));

    assert!(recovery_on(&app));
    assert!(!app.active_doc().is_dirty(), "the file was written");
    let text = messages::newest_text(&app).unwrap();
    assert!(
        text.starts_with("saved") && text.contains("recovery could not record the save"),
        "{text}"
    );
}
