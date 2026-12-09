//! `execute_op`'s arm bodies, grouped by the natural clusters they fall
//! into (journal/edit ops, sync/merge ops, materialize/rename ops,
//! document-lifecycle ops) — `writer.rs`'s own match stays a thin routing
//! table into these. A signature that would otherwise grow past seven
//! parameters bundles its extra fields into a small args struct, the same
//! idiom `load_anchor::LoadContext` already uses.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

use rusqlite::{Connection, Transaction};

use rune_core::undo::Step;
use rune_vfs::{Stat, Vfs};

use crate::Error;
use crate::failure::DbFailure;
use crate::ids::{BindingToken, BlobHash, DocId, ExitReportId, ObsId, Seq, SessionId};
use crate::materialize::{MaterializeOutcome, MaterializeTarget};
use crate::retry;
use crate::store::LivenessCheckFn;
use crate::token_state::{DocUndoState, TokenOrigin, ensure_token_state};
use crate::writer_ops::{LoadSource, OpOutcome};

// ---------------------------------------------------------------------
// Edit ops: the journal itself (append, undo-position resolution, the
// snapshot-autosave anchor).
// ---------------------------------------------------------------------

#[cfg(test)]
pub(crate) fn noop(conn: &mut Connection) -> Result<OpOutcome, Error> {
    retry::with_retry(conn, |_tx| Ok(()))?;
    Ok(OpOutcome::None)
}

pub(crate) struct AppendEditArgs {
    pub(crate) session_id: SessionId,
    pub(crate) now: SystemTime,
    pub(crate) doc_id: DocId,
    pub(crate) step: Step,
    pub(crate) token: BindingToken,
    pub(crate) token_origin: TokenOrigin,
}

pub(crate) fn append_edit(
    conn: &mut Connection,
    undo_state: &mut HashMap<BindingToken, DocUndoState>,
    args: AppendEditArgs,
) -> Result<OpOutcome, Error> {
    let state = ensure_token_state(undo_state, args.token, &args.token_origin);
    record_append(conn, state, args.session_id, args.doc_id, args.now, |tx| {
        crate::journal::append_edit(tx, args.session_id, args.now, args.doc_id, &args.step)
    })
}

pub(crate) fn record_append(
    conn: &mut Connection,
    state: &mut DocUndoState,
    session_id: SessionId,
    doc_id: DocId,
    now: SystemTime,
    append: impl FnMut(&Transaction<'_>) -> Result<Seq, Error>,
) -> Result<OpOutcome, Error> {
    state.ensure_sound()?;
    let seq = state.settle(retry::with_retry(conn, append))?;
    state.push_seq(doc_id, seq);
    let floor = state.base_seq;
    let trim = if state.trim_due() {
        retry::with_retry(conn, |tx| {
            crate::history::forget_below_in_window_batches(tx, session_id, doc_id, floor, now)
        })
        .map_err(|e| DbFailure::from(&e))
    } else {
        Ok(())
    };
    Ok(OpOutcome::Appended { seq, trim })
}

pub(crate) fn move_undo_pos(
    conn: &mut Connection,
    undo_state: &mut HashMap<BindingToken, DocUndoState>,
    session_id: SessionId,
    doc_id: DocId,
    token: BindingToken,
    token_origin: TokenOrigin,
    local_pos: i64,
) -> Result<OpOutcome, Error> {
    let state = ensure_token_state(undo_state, token, &token_origin);
    state.ensure_sound()?;
    let moved = state
        .resolve(local_pos)
        .ok_or_else(|| {
            Error::Invalid(format!(
                "move_undo_pos: doc {doc_id} has no durable seq for local position {local_pos}"
            ))
        })
        .and_then(|target_seq| {
            retry::with_retry(conn, |tx| {
                crate::journal::move_undo_pos(tx, session_id, doc_id, target_seq)
            })
        });
    state.settle(moved)?;
    state.commit_pos(local_pos);
    Ok(OpOutcome::None)
}

pub(crate) fn create_snapshot(
    conn: &mut Connection,
    session_id: SessionId,
    now: SystemTime,
    doc_id: DocId,
    content: String,
) -> Result<OpOutcome, Error> {
    let row_id = retry::with_retry(conn, |tx| {
        // Resolved fresh, inside the same transaction as the insert
        // — see `OpKind::CreateSnapshot`'s own doc comment.
        let seq = crate::journal::current_seq(tx, session_id, doc_id)?;
        crate::snapshot::create_snapshot(tx, session_id, now, doc_id, &content, seq)
    })?;
    Ok(OpOutcome::SnapshotRowId(row_id))
}

// ---------------------------------------------------------------------
// Sync/merge ops: the probe every disk-divergence decision is built on,
// and the merge-mode fresh-state read/progress/close it shares a shape
// with.
// ---------------------------------------------------------------------

pub(crate) fn probe(
    conn: &mut Connection,
    vfs: &dyn Vfs,
    session_id: SessionId,
    doc_id: DocId,
    now: SystemTime,
) -> Result<OpOutcome, Error> {
    let probed = crate::probe::probe_identified(conn, vfs, session_id, doc_id, now)?;
    Ok(OpOutcome::Probed(Box::new(probed)))
}

pub(crate) fn merge_prep(
    conn: &mut Connection,
    vfs: &dyn Vfs,
    session_id: SessionId,
    doc_id: DocId,
    now: SystemTime,
) -> Result<OpOutcome, Error> {
    let result = crate::merge_prep::merge_prep(conn, vfs, session_id, doc_id, now)?;
    Ok(OpOutcome::MergePrep(Box::new(result)))
}

pub(crate) struct MergeOpenArgs {
    pub(crate) session_id: SessionId,
    pub(crate) liveness_check: LivenessCheckFn,
    pub(crate) doc_id: DocId,
    pub(crate) base_obs: Option<ObsId>,
    pub(crate) theirs_obs: ObsId,
    pub(crate) marker_content: String,
    pub(crate) blocks_json: String,
    pub(crate) now: SystemTime,
}

pub(crate) fn merge_open(conn: &mut Connection, args: MergeOpenArgs) -> Result<OpOutcome, Error> {
    crate::merge_state::merge_open(
        conn,
        args.liveness_check.as_ref(),
        crate::merge_state::MergeOpenArgs {
            doc_id: args.doc_id,
            session_id: args.session_id,
            base_obs: args.base_obs,
            theirs_obs: args.theirs_obs,
            marker_content: &args.marker_content,
            blocks_json: &args.blocks_json,
        },
        args.now,
    )?;
    Ok(OpOutcome::None)
}

pub(crate) fn merge_progress(
    conn: &mut Connection,
    liveness_check: &LivenessCheckFn,
    doc_id: DocId,
    session_id: SessionId,
    marker_content: &str,
    blocks_json: &str,
) -> Result<OpOutcome, Error> {
    crate::merge_state::merge_progress(
        conn,
        liveness_check.as_ref(),
        doc_id,
        session_id,
        marker_content,
        blocks_json,
    )?;
    Ok(OpOutcome::None)
}

pub(crate) fn merge_close(
    conn: &mut Connection,
    liveness_check: &LivenessCheckFn,
    session_id: SessionId,
    doc_id: DocId,
    state: crate::merge_state::MergeCloseState,
) -> Result<OpOutcome, Error> {
    crate::merge_state::merge_close(conn, liveness_check.as_ref(), doc_id, session_id, state)?;
    Ok(OpOutcome::None)
}

// ---------------------------------------------------------------------
// Materialize ops: the save bookkeeping split either side of the caller's
// own `vfs` publish, plus rename/replace (a materialize-shaped transaction
// over a different destination).
// ---------------------------------------------------------------------

pub(crate) fn materialize_prepare(
    conn: &mut Connection,
    session_id: SessionId,
    doc_id: DocId,
    target: MaterializeTarget,
    pending_rebaseline_hash: Option<BlobHash>,
) -> Result<OpOutcome, Error> {
    let prep = crate::materialize::prepare_materialize(
        conn,
        crate::materialize::DocSession { doc_id, session_id },
        target,
        pending_rebaseline_hash,
    )?;
    Ok(OpOutcome::MaterializePrep(Box::new(prep)))
}

pub(crate) fn materialize_record(
    conn: &mut Connection,
    session_id: SessionId,
    doc_id: DocId,
    resolved_path: PathBuf,
    seq: i64,
    now: SystemTime,
    outcome: MaterializeOutcome,
) -> Result<OpOutcome, Error> {
    let result = crate::materialize::record_materialize_outcome(
        conn,
        crate::materialize::DocSession { doc_id, session_id },
        &resolved_path,
        seq,
        now,
        outcome,
    )?;
    Ok(OpOutcome::Materialize(Box::new(result)))
}

pub(crate) fn rename_file(
    conn: &mut Connection,
    vfs: &dyn Vfs,
    session_id: SessionId,
    doc_id: DocId,
    from: PathBuf,
    to: PathBuf,
    now: SystemTime,
) -> Result<OpOutcome, Error> {
    let outcome = crate::rename_bind::rename_bind(
        conn,
        vfs,
        crate::materialize::DocSession { doc_id, session_id },
        &from,
        &to,
        now,
    )?;
    Ok(OpOutcome::Rename(Box::new(outcome)))
}

pub(crate) struct RenameReplaceArgs {
    pub(crate) session_id: SessionId,
    pub(crate) doc_id: DocId,
    pub(crate) from: PathBuf,
    pub(crate) to: PathBuf,
    pub(crate) seen: Stat,
    pub(crate) now: SystemTime,
}

pub(crate) fn rename_replace(
    conn: &mut Connection,
    vfs: &dyn Vfs,
    args: RenameReplaceArgs,
) -> Result<OpOutcome, Error> {
    let outcome = crate::rename_replace::rename_replace(
        conn,
        vfs,
        crate::materialize::DocSession {
            doc_id: args.doc_id,
            session_id: args.session_id,
        },
        &args.from,
        &args.to,
        args.seen,
        args.now,
    )?;
    Ok(OpOutcome::Rename(Box::new(outcome)))
}

// ---------------------------------------------------------------------
// Document-lifecycle ops: bind/load, adoption, scratch bookkeeping,
// search history, shutdown.
// ---------------------------------------------------------------------

pub(crate) struct LoadArgs {
    pub(crate) session_id: SessionId,
    pub(crate) liveness_check: LivenessCheckFn,
    pub(crate) path: PathBuf,
    pub(crate) now: SystemTime,
    pub(crate) source: LoadSource,
}

pub(crate) fn load(
    conn: &mut Connection,
    vfs: &dyn Vfs,
    args: LoadArgs,
) -> Result<OpOutcome, Error> {
    let result = match args.source {
        LoadSource::Fresh => crate::load::load(
            conn,
            vfs,
            args.session_id,
            args.liveness_check.as_ref(),
            &args.path,
            args.now,
        )?,
        LoadSource::Taken(sighting) => {
            let read = crate::bracket::BracketedRead {
                data: sighting.bytes,
                stat: crate::bracket::stat_facts_from(sighting.sighted.stat()),
                confirmed: sighting.sighted.is_confirmed(),
            };
            crate::load::load_from_read(
                conn,
                vfs,
                args.session_id,
                args.liveness_check.as_ref(),
                &args.path,
                read,
                args.now,
            )?
        }
    };
    Ok(OpOutcome::Load(Box::new(result)))
}

pub(crate) fn resolve_adopt(
    conn: &mut Connection,
    session_id: SessionId,
    doc_id: DocId,
    obs: ObsId,
    edit_seq: Option<i64>,
    now: SystemTime,
) -> Result<OpOutcome, Error> {
    let observation = crate::adopt::resolve_adopt(conn, session_id, doc_id, obs, edit_seq, now)?;
    Ok(OpOutcome::Observation(Box::new(observation)))
}

pub(crate) fn resolve_abandon(
    conn: &mut Connection,
    session_id: SessionId,
    doc_id: DocId,
) -> Result<OpOutcome, Error> {
    crate::adopt::resolve_abandon(conn, session_id, doc_id)?;
    Ok(OpOutcome::None)
}

pub(crate) fn touch_search_query(
    conn: &mut Connection,
    query: &str,
    now: SystemTime,
) -> Result<OpOutcome, Error> {
    retry::with_retry(conn, |tx| crate::search_history::touch(tx, query, now))?;
    Ok(OpOutcome::None)
}

pub(crate) fn touch_command_name(
    conn: &mut Connection,
    name: &str,
    now: SystemTime,
) -> Result<OpOutcome, Error> {
    retry::with_retry(conn, |tx| crate::command_history::touch(tx, name, now))?;
    Ok(OpOutcome::None)
}

pub(crate) fn touch_replace_text(
    conn: &mut Connection,
    text: &str,
    now: SystemTime,
) -> Result<OpOutcome, Error> {
    retry::with_retry(conn, |tx| crate::replace_history::touch(tx, text, now))?;
    Ok(OpOutcome::None)
}

pub(crate) fn touch_doc_search_query(
    conn: &mut Connection,
    doc_id: DocId,
    query: &str,
    now: SystemTime,
) -> Result<OpOutcome, Error> {
    retry::with_retry(conn, |tx| {
        crate::doc_search_history::touch(tx, doc_id, query, now)
    })?;
    Ok(OpOutcome::None)
}

pub(crate) fn set_ui_setting(
    conn: &mut Connection,
    key: &str,
    value: &str,
) -> Result<OpOutcome, Error> {
    retry::with_retry(conn, |tx| crate::ui_settings::set(tx, key, value))?;
    Ok(OpOutcome::None)
}

pub(crate) fn set_word_wrap(
    conn: &mut Connection,
    doc_id: DocId,
    wrap: crate::WordWrap,
) -> Result<OpOutcome, Error> {
    retry::with_retry(conn, |tx| crate::word_wrap::set(tx, doc_id, wrap))?;
    Ok(OpOutcome::None)
}

pub(crate) fn append_exit_report(conn: &mut Connection, text: &str) -> Result<OpOutcome, Error> {
    retry::with_retry(conn, |tx| crate::exit_reports::append(tx, text))?;
    Ok(OpOutcome::None)
}

pub(crate) fn delete_exit_reports(
    conn: &mut Connection,
    ids: &[ExitReportId],
) -> Result<OpOutcome, Error> {
    retry::with_retry(conn, |tx| crate::exit_reports::delete(tx, ids))?;
    Ok(OpOutcome::None)
}

pub(crate) fn shutdown(
    conn: &mut Connection,
    session_id: SessionId,
    liveness_check: &LivenessCheckFn,
) -> Result<OpOutcome, Error> {
    crate::writer_lifecycle::run_shutdown_maintenance(conn, session_id, liveness_check.as_ref());
    Ok(OpOutcome::None)
}

#[cfg(test)]
#[path = "writer_exec_window_tests.rs"]
mod window_tests;
