#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;

use rune_core::buffer::Buffer;
use rune_db::{
    ClockFn, Confirmation, DbEvent, MatResult, ObsOrigin, Observation, OpOutcome, Store,
};
use rune_vfs::{Mem, Vfs};

use super::handle_materialize_ack;
use crate::app::App;
use crate::db::{Db, DbBridge, DocDb};
use crate::document::Replica;
use crate::messages;

fn racer_observation(doc_id: i64) -> Observation {
    Observation {
        id: rune_db::ObsId::new(1).expect("nonzero"),
        doc_id: rune_db::DocId(doc_id),
        session_id: rune_db::SessionId(1),
        blob_hash: rune_db::BlobHash("racer".to_string()),
        seq: None,
        size: Some(11),
        mtime: Some("t".to_string()),
        inode: None,
        device: None,
        nlink: None,
        origin: ObsOrigin::Save,
        parent_a: None,
        parent_b: None,
        at: "t".to_string(),
        confirmed: Confirmation::Confirmed,
    }
}

fn app_bound_to(mem: &Arc<Mem>, path: &str) -> (App, i64) {
    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::clone(mem) as Arc<dyn Vfs + Send + Sync>;
    let clock: ClockFn = Arc::new(std::time::SystemTime::now);
    let bridge = DbBridge::bootstrap();
    let store = Store::open_in_memory(clock, Arc::clone(&vfs), bridge.on_event()).expect("store");

    store.create_scratch().expect("enqueue create_scratch");
    let row_id = match bridge.wait_for_bootstrap_event(|_| true) {
        DbEvent::Ok {
            result: OpOutcome::ScratchDocId(doc_id),
            ..
        } => doc_id.0,
        other => panic!("expected a ScratchDocId ack, got {other:?}"),
    };

    let mut app = App::new(
        Buffer::new("unpublished body"),
        Some(
            crate::resolved::ResolvedPath::resolve(
                vfs.as_ref(),
                std::path::Path::new(&PathBuf::from(path)),
            )
            .expect("the launch path resolves"),
        ),
        vfs,
        Some(Db::new(store, Arc::clone(&bridge), false)),
    );
    app.active_doc_mut().replica = Replica::Bound(DocDb::new(
        row_id,
        crate::db::PublishMode::CreateOnly,
        rune_db::Seq(0),
    ));
    app.install_file_binding(row_id, None);
    (app, row_id)
}

#[test]
fn a_racer_path_another_tab_already_holds_keeps_the_plain_refusal() {
    let mem = Arc::new(Mem::new());
    let (mut app, row_id) = app_bound_to(&mem, "/root/nope.md");
    let id = app.active;
    let claimed = crate::resolved::ResolvedPath::resolve(
        app.vfs.as_ref(),
        std::path::Path::new("/root/nope.md"),
    )
    .expect("Mem resolves any spelling");
    app.open_document_bound(Buffer::new("another tab's body"), claimed);

    handle_materialize_ack(
        &mut app,
        id,
        &MatResult::Refused {
            fresh: racer_observation(row_id),
        },
        &mut crate::runtime::Effects::default(),
    );

    assert!(
        messages::newest_text(&app).is_some_and(|m| m.contains("F2")),
        "got {:?}",
        messages::newest_text(&app)
    );
    assert!(
        app.doc(id)
            .unwrap()
            .doc_db()
            .unwrap()
            .publish_mode
            .is_create_only(),
        "no hand-off happened, so the document must stay create-only"
    );
    assert!(
        app.db_ops.is_empty(),
        "no Load must have been enqueued when another tab holds the racer's path"
    );
}

#[test]
fn a_resolvable_racer_path_hands_off_to_a_load() {
    let mem = Arc::new(Mem::new());
    let (mut app, row_id) = app_bound_to(&mem, "/root/nope.md");
    let id = app.active;

    handle_materialize_ack(
        &mut app,
        id,
        &MatResult::Refused {
            fresh: racer_observation(row_id),
        },
        &mut crate::runtime::Effects::default(),
    );

    assert!(
        messages::newest_text(&app).is_some_and(|m| m.contains(&crate::global::label_for(
            crate::keymap::GlobalCommand::Merge
        ))),
        "got {:?}",
        messages::newest_text(&app)
    );
    assert!(
        !app.db_ops.is_empty(),
        "a resolvable racer path must hand off to a Load"
    );
}

fn committed_result(nlink: Option<i64>) -> MatResult {
    MatResult::Committed {
        saved: Some(Observation {
            nlink,
            ..racer_observation(1)
        }),
    }
}

/// A committed save of a document whose stored `nlink` fact was `> 1` must
/// warn once that the file's other names still hold the previous content,
/// then refresh the fact from the publish's own observation so a second
/// save doesn't repeat a stale claim.
#[test]
fn committed_save_warns_once_for_a_hardlinked_document_then_stops() {
    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(Mem::new());
    let mut app = App::new(
        Buffer::new("body"),
        Some(
            crate::resolved::ResolvedPath::resolve(
                vfs.as_ref(),
                std::path::Path::new(&PathBuf::from("/doc.md")),
            )
            .expect("the launch path resolves"),
        ),
        vfs,
        None,
    );
    let id = app.active;
    app.doc_mut(id).unwrap().nlink = Some(2);

    handle_materialize_ack(
        &mut app,
        id,
        &committed_result(Some(1)),
        &mut crate::runtime::Effects::default(),
    );

    assert_eq!(
        messages::newest_text(&app),
        Some(
            "saved \u{2014} this file was hard-linked; its other names still hold the previous content"
        )
    );
    assert_eq!(app.doc(id).unwrap().nlink, Some(1));

    let posts_before_second_save = messages::posts(&app);
    handle_materialize_ack(
        &mut app,
        id,
        &committed_result(Some(1)),
        &mut crate::runtime::Effects::default(),
    );

    assert_eq!(
        messages::posts(&app),
        posts_before_second_save,
        "a second save must not repeat the hardlink warning once the fact refreshed"
    );
}

#[test]
fn a_deferred_close_of_a_document_that_is_already_gone_says_so() {
    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(Mem::new());
    let mut app = App::new(Buffer::new(""), None, vfs, None);
    let gone = app.open_document(Buffer::new("second"));
    let mut effects = crate::runtime::Effects::default();
    let outcome = crate::workspace::close_now(&mut app, gone, &mut effects);
    assert!(matches!(outcome, crate::workspace::CloseOutcome::Closed));
    app.pending_close_on_save = Some(gone);

    super::resolve_continuations(&mut app, gone, None, true);

    assert_eq!(
        messages::newest_text(&app),
        Some("close skipped \u{2014} that document is no longer open")
    );
}
