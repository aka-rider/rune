use rune_tui::db::DbBridge;
use rune_tui::runtime::Msg;
use rune_vfs::Vfs;

use crate::step::MsgTag;

use super::session::{SaveSource, State};
use super::store_ops::{acks_op, wait_for_db_op};

pub(super) fn discharge_pending_save(
    state: &mut State,
) -> Option<(Msg, MsgTag, Option<SaveSource>)> {
    let (cmd, mut per_doc_source) = state.pending_saves.pop_front()?;
    let msg = cmd.run()?;
    match &msg {
        Msg::SaveDone {
            id,
            version,
            result,
            ..
        } => {
            let tag = MsgTag::SaveDone {
                id: *id,
                version: *version,
                ok: result.is_ok(),
            };
            let source = per_doc_source.remove(id);
            Some((msg, tag, source))
        }
        Msg::MaterializeVfsDone { id, outcome, .. } => {
            let committed = match outcome {
                rune_tui::materialize_ack::MaterializeVfsOutcome::Put { outcome, .. } => matches!(
                    outcome.as_ref(),
                    rune_vfs::PutOutcome::Committed { .. } | rune_vfs::PutOutcome::Raced { .. }
                ),
                _ => false,
            };
            let tag = MsgTag::MaterializeVfsDone { id: *id, committed };
            Some((msg, tag, None))
        }
        _ => None,
    }
}

pub(super) fn discharge_pending_rename(state: &mut State) -> Option<(Msg, MsgTag)> {
    let cmd = state.pending_rename.take()?;
    let msg = cmd.run()?;
    if !matches!(msg, Msg::RenameDone { .. }) {
        return None;
    }
    Some((msg, MsgTag::RenameDone))
}

pub(super) fn drain_one_db_op(state: &mut State, bridge: &DbBridge) -> Option<(Msg, MsgTag)> {
    let op_id = *state.app.db_ops.keys().min()?;
    let doc = state.app.db_ops.get(&op_id).map(|pending| pending.doc);
    let evt = wait_for_db_op(bridge, op_id);
    let save_committed = matches!(
        &evt,
        rune_db::DbEvent::Ok {
            result: rune_db::OpOutcome::Materialize(mat),
            ..
        } if matches!(
            mat.as_ref(),
            rune_db::MatResult::Committed { .. } | rune_db::MatResult::CommittedRaced { .. }
        )
    );
    Some((
        Msg::Db(evt),
        MsgTag::Db {
            op_id,
            doc,
            save_committed,
        },
    ))
}

pub(super) fn discharge_pending_trash(state: &mut State) -> Option<(Msg, MsgTag)> {
    let cmd = state.pending_trash.take()?;
    let seed_existed = state.mem.read(&state.path).is_ok();
    let msg = cmd.run()?;
    if seed_existed && state.mem.read(&state.path).is_err() {
        state.disk_diverged_since_publish = true;
    }
    if !matches!(msg, Msg::TrashDone { .. }) {
        return None;
    }
    Some((msg, MsgTag::TrashDone))
}

fn highlight_span_count(result: &rune_tui::highlight::PassOutcome) -> usize {
    let rune_tui::highlight::PassOutcome::Replace(reply) = result else {
        return 0;
    };
    reply
        .regions
        .iter()
        .map(|region| match &region.outcome {
            rune_tui::highlight::RegionOutcome::Replace(
                rune_tui::highlight::RegionPayload::Spans { spans, .. },
            ) => spans.len(),
            _ => 0,
        })
        .sum()
}

pub(super) fn discharge_pending_highlight(state: &mut State) -> Option<(Msg, MsgTag)> {
    let cmd = state.pending_highlights.pop_front()?;
    let msg = cmd.run()?;
    let Msg::Highlighted {
        version, result, ..
    } = &msg
    else {
        return None;
    };
    let tag = MsgTag::Highlighted {
        delivered_version: *version,
        span_count: highlight_span_count(result),
    };
    Some((msg, tag))
}

pub(super) fn discharge_pending_read(state: &mut State) -> Option<(Msg, MsgTag)> {
    while let Some(cmd) = state.pending_reads.pop_front() {
        let kind = cmd.kind();
        if let Some(msg) = cmd.run() {
            return Some((msg, MsgTag::ReadReply { kind }));
        }
    }
    None
}

pub(super) fn discharge_pending_reply(state: &mut State) -> Option<(Msg, MsgTag)> {
    while let Some(cmd) = state.pending_replies.pop_front() {
        let kind = cmd.kind();
        if kind == rune_tui::runtime::CmdKind::SearchHistory {
            await_history_writes(state);
        }
        if let Some(msg) = cmd.run() {
            return Some((msg, MsgTag::ReadReply { kind }));
        }
    }
    None
}

fn await_history_writes(state: &State) {
    for op_id in state.app.history_writes_in_flight() {
        state
            .bridge
            .wait_until_bootstrap_event_arrived(|evt| acks_op(evt, op_id));
    }
}

pub(super) fn discharge_history_ack(state: &mut State) -> Option<(Msg, MsgTag)> {
    let (op_id, evt) = take_oldest_history_ack(state)?;
    Some(history_ack(op_id, evt))
}

pub(super) fn discharge_history_failure(state: &mut State) -> Option<(Msg, MsgTag)> {
    let (op_id, evt) = take_oldest_history_ack(state)?;
    let failed = match evt {
        rune_db::DbEvent::Ok { id, .. } => rune_db::DbEvent::Err {
            id,
            error: rune_db::DbFailure::new(
                rune_db::FailureKind::Busy,
                "fuzz: injected history write failure",
            ),
        },
        other => other,
    };
    Some(history_ack(op_id, failed))
}

fn take_oldest_history_ack(state: &State) -> Option<(u64, rune_db::DbEvent)> {
    let op_id = *state.app.history_writes_in_flight().first()?;
    Some((op_id, wait_for_db_op(&state.bridge, op_id)))
}

fn history_ack(op_id: u64, evt: rune_db::DbEvent) -> (Msg, MsgTag) {
    let ok = matches!(evt, rune_db::DbEvent::Ok { .. });
    (Msg::Db(evt), MsgTag::HistoryAck { op_id, ok })
}
