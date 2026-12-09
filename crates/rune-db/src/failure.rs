use std::fmt;

use rusqlite::ErrorCode;
use rusqlite::ffi;

use crate::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    Busy,
    RowGone,
    Rejected,
    Damaged,
    DocumentDamaged,
    Io,
    WriterGone,
}

impl FailureKind {
    pub fn is_store_wide(self) -> bool {
        match self {
            FailureKind::Damaged | FailureKind::Io | FailureKind::WriterGone => true,
            FailureKind::Busy
            | FailureKind::RowGone
            | FailureKind::Rejected
            | FailureKind::DocumentDamaged => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbFailure {
    pub kind: FailureKind,
    pub message: String,
}

impl DbFailure {
    pub fn new(kind: FailureKind, message: impl Into<String>) -> DbFailure {
        DbFailure {
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for DbFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<&Error> for DbFailure {
    fn from(error: &Error) -> DbFailure {
        DbFailure::new(kind_of(error), error.to_string())
    }
}

fn kind_of(error: &Error) -> FailureKind {
    match error {
        Error::Sqlite(e) => sqlite_kind(e),
        Error::WriterQueueFull => FailureKind::Busy,
        Error::NotFound(_) => FailureKind::RowGone,
        Error::Invalid(_) => FailureKind::Rejected,
        Error::WriterGone => FailureKind::WriterGone,
        Error::CorruptPayload(_)
        | Error::BlobHashMismatch { .. }
        | Error::BlobUndecodable { .. } => FailureKind::Damaged,
        Error::ReplayFailed(_) => FailureKind::DocumentDamaged,
        Error::Io(_)
        | Error::ReaderGone
        | Error::SessionEstablish(_)
        | Error::WalModeUnavailable(_) => FailureKind::Io,
    }
}

fn sqlite_kind(error: &rusqlite::Error) -> FailureKind {
    if error.sqlite_extended_error_code() == Some(ffi::SQLITE_CONSTRAINT_FOREIGNKEY) {
        return FailureKind::RowGone;
    }
    match error.sqlite_error_code() {
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => FailureKind::Busy,
        Some(ErrorCode::ConstraintViolation | ErrorCode::TypeMismatch | ErrorCode::TooBig)
        | None => FailureKind::Rejected,
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => FailureKind::Damaged,
        Some(_) => FailureKind::Io,
    }
}

#[cfg(test)]
#[path = "failure_tests.rs"]
mod tests;
