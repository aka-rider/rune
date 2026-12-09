#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::*;
use crate::WordWrap;
use crate::ids::DocId;

const DOCUMENTS_BEFORE_WORD_WRAP_COLUMN: &str = r#"
CREATE TABLE IF NOT EXISTS documents (
    id            INTEGER PRIMARY KEY,
    path          TEXT    NOT NULL DEFAULT '',
    inode         INTEGER,
    device        INTEGER,
    kind          TEXT    NOT NULL DEFAULT 'file' CHECK(kind IN ('file','scratch','chat')),
    intended_path TEXT,
    created_at    TEXT    NOT NULL,
    last_seen_at  TEXT    NOT NULL
);
"#;

fn seed_document(conn: &Connection, path: &str) -> DocId {
    conn.execute(
        "INSERT INTO documents(path, created_at, last_seen_at) VALUES (?1, 'x', 'x')",
        [path],
    )
    .expect("seed document");
    DocId(conn.last_insert_rowid())
}

#[test]
fn apply_adds_the_word_wrap_column_in_place_and_old_rows_read_no_choice() {
    let mut conn = Connection::open_in_memory().expect("open");
    conn.execute_batch(DOCUMENTS_BEFORE_WORD_WRAP_COLUMN)
        .expect("create the shape missing documents.word_wrap");
    let old = seed_document(&conn, "/old.md");

    apply(&mut conn).expect("apply reconciles the missing column");

    assert_eq!(
        crate::word_wrap::get(&conn, old).unwrap(),
        crate::StoredWrap::Unset
    );
    crate::word_wrap::set(&conn, old, WordWrap::Off).unwrap();
    let fresh = seed_document(&conn, "/fresh.md");
    assert_eq!(
        crate::word_wrap::get(&conn, fresh).unwrap(),
        crate::StoredWrap::Unset
    );

    apply(&mut conn).expect("a second apply against an already-reconciled file is a no-op");
    assert_eq!(
        crate::word_wrap::get(&conn, old).unwrap(),
        crate::StoredWrap::Chosen(WordWrap::Off)
    );
}

#[test]
fn an_older_binary_insert_that_omits_the_column_still_works_after_reconciliation() {
    let mut conn = Connection::open_in_memory().expect("open");
    conn.execute_batch(DOCUMENTS_BEFORE_WORD_WRAP_COLUMN)
        .expect("create the old shape");
    apply(&mut conn).expect("apply");

    let id = seed_document(&conn, "/older-binary.md");

    assert_eq!(
        crate::word_wrap::get(&conn, id).unwrap(),
        crate::StoredWrap::Unset
    );
}
