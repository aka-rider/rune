use rusqlite::ffi;

use super::*;
use crate::error::{CorruptPayloadReason, SessionEstablishReason};

fn sqlite(extended_code: i32) -> Error {
    Error::Sqlite(rusqlite::Error::SqliteFailure(
        ffi::Error::new(extended_code),
        None,
    ))
}

fn kind(error: &Error) -> FailureKind {
    DbFailure::from(error).kind
}

#[test]
fn a_lock_that_outlasts_the_busy_timeout_is_busy_and_never_store_wide() {
    for code in [
        ffi::SQLITE_BUSY,
        ffi::SQLITE_BUSY_SNAPSHOT,
        ffi::SQLITE_LOCKED,
    ] {
        assert_eq!(kind(&sqlite(code)), FailureKind::Busy);
    }
    assert_eq!(kind(&Error::WriterQueueFull), FailureKind::Busy);
    assert!(!FailureKind::Busy.is_store_wide());
}

#[test]
fn a_vanished_parent_row_is_row_gone_but_other_constraints_are_rejected() {
    assert_eq!(
        kind(&sqlite(ffi::SQLITE_CONSTRAINT_FOREIGNKEY)),
        FailureKind::RowGone
    );
    assert_eq!(kind(&Error::NotFound("obs 9".into())), FailureKind::RowGone);
    assert_eq!(
        kind(&sqlite(ffi::SQLITE_CONSTRAINT_TRIGGER)),
        FailureKind::Rejected
    );
    assert_eq!(
        kind(&Error::Invalid("no path".into())),
        FailureKind::Rejected
    );
}

#[test]
fn corruption_and_a_dead_disk_or_thread_are_store_wide() {
    let damaged = [
        sqlite(ffi::SQLITE_CORRUPT),
        sqlite(ffi::SQLITE_NOTADB),
        Error::CorruptPayload(CorruptPayloadReason::InvalidCursorId { id: 0 }),
        Error::BlobHashMismatch {
            hash: "a".into(),
            got: "b".into(),
        },
    ];
    for error in &damaged {
        assert_eq!(kind(error), FailureKind::Damaged);
    }
    let io = [
        sqlite(ffi::SQLITE_FULL),
        sqlite(ffi::SQLITE_IOERR),
        sqlite(ffi::SQLITE_READONLY),
        Error::Io(std::io::Error::other("gone")),
        Error::ReaderGone,
        Error::SessionEstablish(SessionEstablishReason::NoStartTime { pid: 1 }),
    ];
    for error in &io {
        assert_eq!(kind(error), FailureKind::Io);
    }
    assert_eq!(kind(&Error::WriterGone), FailureKind::WriterGone);
    for store_wide in [
        FailureKind::Damaged,
        FailureKind::Io,
        FailureKind::WriterGone,
    ] {
        assert!(store_wide.is_store_wide());
    }
}

#[test]
fn the_message_is_the_errors_own_display() {
    let failure = DbFailure::from(&Error::WriterGone);
    assert_eq!(failure.to_string(), Error::WriterGone.to_string());
}

#[test]
fn a_journal_that_does_not_replay_damages_its_document_and_never_the_whole_store() {
    let error = Error::ReplayFailed(Box::new(crate::error::ReplayFailure {
        doc_id: crate::DocId(1),
        session_id: crate::SessionId(1),
        seq: crate::Seq(1),
        source: rune_core::buffer::BufferError::DuplicateEditStart { start: 0 },
    }));
    assert_eq!(kind(&error), FailureKind::DocumentDamaged);
    assert!(!FailureKind::DocumentDamaged.is_store_wide());
}
