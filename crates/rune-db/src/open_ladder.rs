use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use rusqlite::Connection;

use crate::Error;
use crate::conn::{self, RecoveryTarget};
use crate::draft_ledger::DraftLedger;
use crate::store::DEGRADED_WARNING;

const RECOVERY_DIR_MODE: u32 = 0o700;

pub(crate) struct LadderResult {
    pub(crate) writer_conn: Connection,
    /// What the reader thread opens: a plain file path for a file-backed
    /// store, or the same `cache=shared` memory URI the writer just created
    /// for a degraded one.
    pub(crate) reader_target: String,
    pub(crate) warning: Option<String>,
    pub(crate) ledger: Option<DraftLedger>,
}

pub(crate) fn open_ladder(path: &Path) -> Result<LadderResult, Error> {
    // `reader_target` must round-trip through UTF-8 (A4/[rune-db 6] — the
    // same checked conversion every persisted path goes through, not
    // `to_string_lossy`): a mangled reader target would open the reader
    // thread against a DIFFERENT path than the writer's, silently. A
    // conversion failure here degrades to the next rung exactly like an
    // open failure would — `open_ladder` never hard-fails except at the
    // final in-memory rung.
    if let Some(parent) = path.parent() {
        secure_dir_if_present(parent);
    }

    if let Ok(conn) = conn::open_recovery_store(RecoveryTarget::File(path))
        && let Ok(reader_target) = crate::paths::to_db_string(path)
    {
        return Ok(LadderResult {
            writer_conn: conn,
            reader_target,
            warning: None,
            ledger: Some(DraftLedger::beside(path)),
        });
    }

    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_ok()
    {
        secure_dir_if_present(parent);
        if let Ok(conn) = conn::open_recovery_store(RecoveryTarget::File(path))
            && let Ok(reader_target) = crate::paths::to_db_string(path)
        {
            return Ok(LadderResult {
                writer_conn: conn,
                reader_target,
                warning: None,
                ledger: Some(DraftLedger::beside(path)),
            });
        }
    }

    let uri = conn::memory_uri();
    let writer_conn = conn::open_recovery_store(RecoveryTarget::Memory(&uri))?;
    Ok(LadderResult {
        writer_conn,
        reader_target: uri,
        warning: Some(DEGRADED_WARNING.to_string()),
        ledger: None,
    })
}

fn secure_dir_if_present(dir: &Path) {
    if !dir.is_dir() {
        return;
    }
    if let Err(e) =
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(RECOVERY_DIR_MODE))
    {
        crate::diag::background_note(&format!(
            "could not restrict {} to mode 0700: {e} — the recovery store directory may be readable by other local users",
            dir.display()
        ));
    }
}
