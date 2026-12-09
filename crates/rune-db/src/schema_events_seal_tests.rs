#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::*;
use crate::ids::{DocId, Seq, SessionId};

const SCHEMA_BEFORE_EVENTS_SEALS_BEFORE_COLUMN: &str = r#"
CREATE TABLE IF NOT EXISTS documents (
    id           INTEGER PRIMARY KEY,
    path         TEXT    NOT NULL DEFAULT '',
    inode        INTEGER,
    device       INTEGER,
    kind         TEXT    NOT NULL DEFAULT 'file' CHECK(kind IN ('file','scratch','chat')),
    created_at   TEXT    NOT NULL,
    last_seen_at TEXT    NOT NULL
);
CREATE TABLE IF NOT EXISTS sessions (
    id              INTEGER PRIMARY KEY,
    pid             INTEGER NOT NULL,
    proc_started_at TEXT    NOT NULL,
    opened_at       TEXT    NOT NULL
);
CREATE TABLE IF NOT EXISTS events (
    seq            INTEGER PRIMARY KEY AUTOINCREMENT,
    doc_id         INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
    session_id     INTEGER NOT NULL REFERENCES sessions(id)  ON DELETE CASCADE,
    edits          BLOB NOT NULL,
    cursors_before BLOB,
    cursors_after  BLOB,
    kind           TEXT,
    at             TEXT NOT NULL
);
"#;

fn insert_without_the_marker(conn: &Connection, doc_id: i64, session_id: i64) {
    conn.execute(
        "INSERT INTO events(doc_id, session_id, edits, cursors_before, cursors_after, kind, at) \
         VALUES (?1, ?2, '[]', '[]', '[]', 'Insert', 'x')",
        rusqlite::params![doc_id, session_id],
    )
    .expect("insert a row the way a binary without the marker does");
}

fn seals(conn: &Connection, doc_id: i64, session_id: i64) -> Vec<bool> {
    crate::journal::edits_in_range(
        conn,
        SessionId(session_id),
        DocId(doc_id),
        Seq(0),
        Seq(i64::MAX),
    )
    .expect("read the rows back")
    .into_iter()
    .map(|row| row.step.seals_before)
    .collect()
}

#[test]
fn apply_adds_the_seal_marker_column_and_rows_without_it_read_back_unsealed() {
    let mut conn = Connection::open_in_memory().expect("open");
    conn.execute_batch(SCHEMA_BEFORE_EVENTS_SEALS_BEFORE_COLUMN)
        .expect("apply the shape missing events.seals_before");
    conn.execute(
        "INSERT INTO documents(path, created_at, last_seen_at) VALUES ('x', 'x', 'x')",
        [],
    )
    .expect("seed doc");
    let doc_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO sessions(pid, proc_started_at, opened_at) VALUES (1, 'x', 'x')",
        [],
    )
    .expect("seed session");
    let session_id = conn.last_insert_rowid();
    insert_without_the_marker(&conn, doc_id, session_id);

    apply(&mut conn).expect("apply reconciles the missing column");

    insert_without_the_marker(&conn, doc_id, session_id);
    conn.execute(
        "INSERT INTO events(doc_id, session_id, edits, cursors_before, cursors_after, kind, seals_before, at) \
         VALUES (?1, ?2, '[]', '[]', '[]', 'Insert', 1, 'x')",
        rusqlite::params![doc_id, session_id],
    )
    .expect("insert a sealed row");
    assert_eq!(seals(&conn, doc_id, session_id), [false, false, true]);

    apply(&mut conn).expect("a second apply against an already-reconciled file is a no-op");
    assert_eq!(seals(&conn, doc_id, session_id), [false, false, true]);
}
