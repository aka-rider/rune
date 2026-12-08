use std::time::SystemTime;

use rusqlite::Connection;

use crate::Error;
use crate::ids::{DocId, SessionId};
use crate::store::LivenessCheckFn;
use crate::writer_ops::OpOutcome;

pub(crate) fn create_scratch(
    conn: &mut Connection,
    session_id: SessionId,
    now: SystemTime,
    intended_path: Option<String>,
) -> Result<OpOutcome, Error> {
    let id = crate::scratch::create_scratch_with_intent(
        conn,
        session_id,
        now,
        intended_path.as_deref(),
    )?;
    Ok(OpOutcome::ScratchDocId(id))
}

pub(crate) fn gc_empty_scratch(
    conn: &mut Connection,
    keep_id: i64,
    liveness_check: &LivenessCheckFn,
) -> Result<OpOutcome, Error> {
    crate::scratch::gc_empty_scratch(conn, keep_id, liveness_check.as_ref())?;
    Ok(OpOutcome::None)
}

pub(crate) fn recoverable_scratch(
    conn: &mut Connection,
    exclude_id: i64,
) -> Result<OpOutcome, Error> {
    let ids = crate::scratch::recoverable_scratch(conn, exclude_id)?;
    Ok(OpOutcome::Ids(ids))
}

pub(crate) fn find_named_scratch(
    conn: &mut Connection,
    intended_path: &str,
) -> Result<OpOutcome, Error> {
    let ids = crate::scratch::find_named_scratch(conn, intended_path)?;
    Ok(OpOutcome::Ids(ids))
}

pub(crate) fn reconstruct_scratch(
    conn: &mut Connection,
    liveness_check: &LivenessCheckFn,
    session_id: SessionId,
    doc_id: DocId,
    now: SystemTime,
) -> Result<OpOutcome, Error> {
    let recovery = crate::scratch::reconstruct_scratch(
        conn,
        liveness_check.as_ref(),
        session_id,
        doc_id,
        now,
    )?;
    Ok(OpOutcome::Reconstructed(recovery))
}

pub(crate) fn forget_scratch(
    conn: &mut Connection,
    session_id: SessionId,
    doc_id: DocId,
    liveness_check: &LivenessCheckFn,
) -> Result<OpOutcome, Error> {
    let outcome = crate::scratch::forget_scratch(conn, session_id, doc_id, liveness_check.as_ref())
        .map_err(|e| Error::Invalid(format!("forget draft {doc_id}: {e}")))?;
    Ok(OpOutcome::Forget(outcome))
}
