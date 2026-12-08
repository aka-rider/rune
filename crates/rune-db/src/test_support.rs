#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use rusqlite::{Connection, Transaction};

use rune_core::buffer::AppliedEdit;

use crate::ids::DocId;

pub(crate) fn open() -> Connection {
    crate::conn::open_recovery_store(crate::conn::RecoveryTarget::Memory(
        &crate::conn::memory_uri(),
    ))
    .expect("open")
}

pub(crate) fn insert_test_document(tx: &Transaction<'_>) -> DocId {
    tx.execute(
        "INSERT INTO documents(path, created_at, last_seen_at) VALUES ('', 'x', 'x')",
        [],
    )
    .expect("insert document");
    DocId(tx.last_insert_rowid())
}

pub(crate) fn always_dead(_pid: i64, _started_at: &str) -> bool {
    false
}

pub(crate) fn always_alive(_pid: i64, _started_at: &str) -> bool {
    true
}

pub(crate) fn text_insert(s: &str) -> Vec<AppliedEdit> {
    vec![AppliedEdit {
        start: 0,
        end: 0,
        deleted: String::new(),
        insert: s.to_string(),
    }]
}
