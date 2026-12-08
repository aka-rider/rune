#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;
use crate::tests::ScratchHome;
use rune_db::DbEvent;
use rune_vfs::Mem;

fn open_store_at(home: &Path) -> (Arc<DbBridge>, Store) {
    let db_path = db_path_for(Some(home)).expect("db path for a real home");
    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(Mem::new());
    let bridge = DbBridge::bootstrap();
    let (store, _warning) = Store::open(&db_path, vfs, bridge.on_event()).expect("open store");
    (bridge, store)
}

fn await_ack(bridge: &DbBridge, op_id: u64) -> OpOutcome {
    match bridge
        .wait_for_bootstrap_event(|evt| matches!(evt, DbEvent::Ok { id, .. } if *id == op_id))
    {
        DbEvent::Ok { result, .. } => result,
        other => panic!("expected an Ok ack for op {op_id}, got {other:?}"),
    }
}

fn mark_every_session_dead(db_path: &Path) {
    let raw =
        rune_db::open_raw_connection_at_path_for_test(db_path).expect("open db file directly");
    raw.execute("UPDATE sessions SET pid = -1", [])
        .expect("mark every recorded session dead");
}

fn launched_drafts(vfs: &Arc<dyn Vfs + Send + Sync>, home: &Path) -> Vec<(Option<i64>, String)> {
    let (app, _banner) = crate::open::open_untitled(vfs, Some(home));
    let order = app.documents.order().to_vec();
    order
        .into_iter()
        .map(|id| {
            (
                app.doc_db_id(id),
                app.doc(id)
                    .expect("ordered doc exists")
                    .buffer()
                    .content()
                    .to_string(),
            )
        })
        .collect()
}

#[test]
fn db_path_for_rejects_an_empty_home() {
    assert!(
        db_path_for(Some(Path::new(""))).is_none(),
        "an empty $HOME must never be treated as a usable recovery-store home"
    );
}

#[test]
fn db_path_for_is_none_without_a_home() {
    assert!(db_path_for(None).is_none());
}

#[test]
fn degrade_formats_the_banner() {
    let home = ScratchHome::new("degrade-banner");
    let (_bridge, store) = open_store_at(&home.0);

    let result = degrade(store, "boom");

    assert_eq!(result.banner.as_deref(), Some("recovery disabled: boom"));
}

#[test]
fn bootstrap_store_only_surfaces_the_degraded_banner() {
    let home = ScratchHome::new("store-only-degraded");
    let app_support = home.0.join("Library").join("Application Support");
    std::fs::create_dir_all(&app_support).expect("create Application Support");
    std::fs::write(app_support.join("rune"), b"occupying the directory slot")
        .expect("occupy the rune directory slot with a plain file");

    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(Mem::new());
    let result = bootstrap_store_only(vfs, Some(&home.0));

    assert!(
        result.banner.is_some(),
        "a store that can only open through its in-memory fallback must still banner"
    );
}

#[test]
fn bootstrap_untitled_db_drops_a_whitespace_only_dead_session_draft() {
    let home = ScratchHome::new("untitled-whitespace");
    let db_path = db_path_for(Some(&home.0)).expect("db path for a real home");

    let old_db_id = {
        let (bridge, store) = open_store_at(&home.0);
        let create_op = store.create_scratch().expect("enqueue create_scratch");
        let doc_id = match await_ack(&bridge, create_op) {
            OpOutcome::ScratchDocId(id) => id.0,
            other => panic!("expected a CreateScratch ack, got {other:?}"),
        };
        let snapshot_op = store
            .create_snapshot(rune_db::DocId(doc_id), "   ")
            .expect("enqueue create_snapshot");
        await_ack(&bridge, snapshot_op);
        store.shutdown();
        doc_id
    };

    mark_every_session_dead(&db_path);

    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(Mem::new());
    let drafts = launched_drafts(&vfs, &home.0);

    assert_eq!(
        drafts.len(),
        1,
        "bootstrap must always leave the user with exactly one draft, minting a fresh empty one once the whitespace-only row is dropped"
    );
    assert!(
        drafts[0].1.is_empty(),
        "the whitespace-only draft must never resurrect as if it carried real content"
    );

    let (bridge2, store2) = open_store_at(&home.0);
    let reconstruct_op = store2
        .reconstruct_scratch(rune_db::DocId(old_db_id))
        .expect("enqueue reconstruct_scratch");
    match await_ack(&bridge2, reconstruct_op) {
        OpOutcome::Reconstructed(None) => {}
        other => panic!("expected the forgotten row to reconstruct to None, got {other:?}"),
    }
    store2.shutdown();
}

#[test]
fn bootstrap_untitled_db_keeps_the_draft_with_words_and_drops_the_emptied_one() {
    let home = ScratchHome::new("untitled-mixed");
    let db_path = db_path_for(Some(&home.0)).expect("db path for a real home");

    let (kept_id, emptied_id) = {
        let (bridge, store) = open_store_at(&home.0);

        let kept_create = store.create_scratch().expect("enqueue create_scratch");
        let kept_id = match await_ack(&bridge, kept_create) {
            OpOutcome::ScratchDocId(id) => id.0,
            other => panic!("expected a CreateScratch ack, got {other:?}"),
        };
        let kept_snapshot = store
            .create_snapshot(rune_db::DocId(kept_id), "real text")
            .expect("enqueue create_snapshot");
        await_ack(&bridge, kept_snapshot);

        let emptied_create = store.create_scratch().expect("enqueue create_scratch");
        let emptied_id = match await_ack(&bridge, emptied_create) {
            OpOutcome::ScratchDocId(id) => id.0,
            other => panic!("expected a CreateScratch ack, got {other:?}"),
        };
        let emptied_snapshot = store
            .create_snapshot(rune_db::DocId(emptied_id), "")
            .expect("enqueue create_snapshot");
        await_ack(&bridge, emptied_snapshot);

        store.shutdown();
        (kept_id, emptied_id)
    };

    mark_every_session_dead(&db_path);

    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(Mem::new());
    let drafts = launched_drafts(&vfs, &home.0);

    assert_eq!(
        drafts.len(),
        1,
        "only the draft with real words must be offered back"
    );
    assert_eq!(drafts[0].0, Some(kept_id));
    assert_eq!(drafts[0].1, "real text");

    let (bridge2, store2) = open_store_at(&home.0);
    let reconstruct_op = store2
        .reconstruct_scratch(rune_db::DocId(emptied_id))
        .expect("enqueue reconstruct_scratch");
    match await_ack(&bridge2, reconstruct_op) {
        OpOutcome::Reconstructed(None) => {}
        other => panic!("expected the emptied draft's row to be forgotten, got {other:?}"),
    }
    store2.shutdown();
}

#[test]
fn bootstrap_untitled_db_never_resurrects_a_row_with_no_journaled_history() {
    let home = ScratchHome::new("untitled-never-edited");
    let db_path = db_path_for(Some(&home.0)).expect("db path for a real home");

    let old_db_id = {
        let (bridge, store) = open_store_at(&home.0);
        let create_op = store.create_scratch().expect("enqueue create_scratch");
        let doc_id = match await_ack(&bridge, create_op) {
            OpOutcome::ScratchDocId(id) => id.0,
            other => panic!("expected a CreateScratch ack, got {other:?}"),
        };
        store.shutdown();
        doc_id
    };

    mark_every_session_dead(&db_path);

    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(Mem::new());
    let drafts = launched_drafts(&vfs, &home.0);

    assert_eq!(
        drafts.len(),
        1,
        "a row with no snapshot and no edit ever journaled behind it has nothing to recover"
    );
    assert_ne!(
        drafts[0].0,
        Some(old_db_id),
        "a never-edited scratch row must never resurrect as if it carried real content"
    );
}

#[test]
fn bootstrap_new_file_offers_back_a_whitespace_only_named_draft() {
    let home = ScratchHome::new("named-draft-whitespace");
    let db_path = db_path_for(Some(&home.0)).expect("db path for a real home");
    let intended_path = Path::new("/vault/notes.md");

    let old_db_id = {
        let (bridge, store) = open_store_at(&home.0);
        let create_op = store
            .create_named_scratch(&intended_path.to_string_lossy())
            .expect("enqueue create_named_scratch");
        let doc_id = match await_ack(&bridge, create_op) {
            OpOutcome::ScratchDocId(id) => id.0,
            other => panic!("expected a CreateScratch ack, got {other:?}"),
        };
        let snapshot_op = store
            .create_snapshot(rune_db::DocId(doc_id), "   ")
            .expect("enqueue create_snapshot");
        await_ack(&bridge, snapshot_op);
        store.shutdown();
        doc_id
    };

    mark_every_session_dead(&db_path);

    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(Mem::new());
    let result = bootstrap_new_file(vfs, intended_path, Some(&home.0));

    let draft = result.draft.expect("a scratch row must still be bound");
    assert_eq!(
        draft.db_id, old_db_id,
        "the crashed session's whitespace-only draft is backed by a real snapshot and must be inherited, never orphaned under a fresh row"
    );
    assert_eq!(draft.recovery.recovered.content, "   ");
}

#[test]
fn bootstrap_new_file_never_resurrects_a_named_row_with_no_journaled_history() {
    let home = ScratchHome::new("named-draft-never-edited");
    let db_path = db_path_for(Some(&home.0)).expect("db path for a real home");
    let intended_path = Path::new("/vault/notes.md");

    let old_db_id = {
        let (bridge, store) = open_store_at(&home.0);
        let create_op = store
            .create_named_scratch(&intended_path.to_string_lossy())
            .expect("enqueue create_named_scratch");
        let doc_id = match await_ack(&bridge, create_op) {
            OpOutcome::ScratchDocId(id) => id.0,
            other => panic!("expected a CreateScratch ack, got {other:?}"),
        };
        store.shutdown();
        doc_id
    };

    mark_every_session_dead(&db_path);

    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(Mem::new());
    let result = bootstrap_new_file(vfs, intended_path, Some(&home.0));

    let draft = result.draft.expect("a scratch row must still be bound");
    assert_ne!(
        draft.db_id, old_db_id,
        "a never-edited named scratch row must never be inherited as if it carried real content"
    );
    assert!(
        draft.recovery.recovered.content.is_empty(),
        "a fresh named scratch row has no journaled content to offer back"
    );
}
