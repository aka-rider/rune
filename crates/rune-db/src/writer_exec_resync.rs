use std::collections::HashMap;
use std::time::SystemTime;

use rusqlite::Connection;

use rune_core::buffer::AppliedEdit;
use rune_core::undo::EditKind;

use crate::Error;
use crate::ids::{BindingToken, DocId, SessionId};
use crate::journal_append::EditBatch;
use crate::retry;
use crate::token_state::{DocUndoState, TokenOrigin, ensure_token_state};
use crate::writer_ops::OpOutcome;

pub(crate) struct ResyncArgs {
    pub(crate) session_id: SessionId,
    pub(crate) now: SystemTime,
    pub(crate) doc_id: DocId,
    pub(crate) content: String,
    pub(crate) token: BindingToken,
    pub(crate) token_origin: TokenOrigin,
}

pub(crate) fn resync(
    conn: &mut Connection,
    undo_state: &mut HashMap<BindingToken, DocUndoState>,
    args: ResyncArgs,
) -> Result<OpOutcome, Error> {
    let state = ensure_token_state(undo_state, args.token, &args.token_origin);
    state.ensure_sound()?;
    let seq = state.settle(retry::with_retry(conn, |tx| {
        let durable = crate::snapshot::recover_document(tx, args.session_id, args.doc_id)?.content;
        crate::journal::append_edit(
            tx,
            args.session_id,
            args.now,
            args.doc_id,
            EditBatch {
                edits: &[AppliedEdit {
                    start: 0,
                    end: durable.len(),
                    deleted: durable,
                    insert: args.content.clone(),
                }],
                cursors_before: &[],
                cursors_after: &[],
                kind: EditKind::Other,
            },
        )
    }))?;
    state.push_seq(args.doc_id, seq);
    Ok(OpOutcome::Seq(seq))
}

#[cfg(test)]
#[path = "writer_exec_resync_tests.rs"]
mod tests;
