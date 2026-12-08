#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use rune_db::{DbEvent, OpOutcome, Store};
use rune_vfs::Mem;

use super::*;

static NEXT_HOME: AtomicU64 = AtomicU64::new(0);

struct StoreDir(PathBuf);

impl StoreDir {
    fn new() -> StoreDir {
        let dir = std::env::temp_dir().join(format!(
            "rune-tui-launch-{}-{}",
            std::process::id(),
            NEXT_HOME.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("create the store dir");
        StoreDir(dir)
    }

    fn db_path(&self) -> PathBuf {
        self.0.join(rune_db::db_file_name(rune_db::SCHEMA_VERSION))
    }

    fn open(&self) -> (Arc<DbBridge>, Store) {
        let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(Mem::new());
        let bridge = DbBridge::bootstrap();
        let (store, _warning) =
            Store::open(&self.db_path(), vfs, bridge.on_event()).expect("open store");
        (bridge, store)
    }
}

impl Drop for StoreDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch_id(outcome: OpOutcome) -> i64 {
    match outcome {
        OpOutcome::ScratchDocId(id) => id.0,
        other => panic!("expected a CreateScratch ack, got {other:?}"),
    }
}

#[test]
fn a_blank_draft_claimed_by_a_live_session_is_kept_without_a_complaint() {
    let dir = StoreDir::new();
    let (claiming_bridge, claiming_store) = dir.open();
    let db_id = scratch_id(
        claiming_bridge
            .call_blocking(|| claiming_store.create_scratch())
            .expect("create the draft"),
    );

    let (own_bridge, own_store) = dir.open();
    let mut notes = Vec::new();
    forget_blank(&own_bridge, &own_store, db_id, &mut notes);
    own_store.shutdown();

    let raw = rune_db::open_raw_connection_at_path_for_test(&dir.db_path())
        .expect("open db file directly");
    let still_present: bool = raw
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM documents WHERE id=?1)",
            [db_id],
            |r| r.get(0),
        )
        .expect("check document row");
    claiming_store.shutdown();

    assert!(
        still_present,
        "a draft claimed by a live session must survive"
    );
    assert!(notes.is_empty(), "{notes:?}");
}

#[test]
fn a_blocking_call_never_takes_a_different_operations_ack() {
    let dir = StoreDir::new();
    let (bridge, store) = dir.open();
    let op1 = store.create_scratch().expect("enqueue op1");
    let op2 = store.create_scratch().expect("enqueue op2");

    let first = bridge.call_blocking(|| Ok(op1)).expect("op1 acks");

    let leftover = bridge.wait_for_bootstrap_event(|_| true);
    let DbEvent::Ok {
        id,
        result: OpOutcome::ScratchDocId(other_doc),
    } = leftover
    else {
        panic!("expected the other CreateScratch ack, got {leftover:?}");
    };
    store.shutdown();

    assert_eq!(id, op2);
    assert_ne!(scratch_id(first), other_doc.0);
}
