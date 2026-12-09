use super::Violation;
use crate::snapshot::Snapshot;
use crate::step::{MsgTag, StepCtx};

pub fn history_ack_settles(prev: &Snapshot, next: &Snapshot, ctx: &StepCtx) -> Option<Violation> {
    let MsgTag::HistoryAck { op_id, ok } = ctx.msg else {
        return None;
    };
    if next.history_writes_in_flight.contains(&op_id) {
        return Some(Violation::new(
            "HISTORY-ACK-SETTLES",
            format!("history write {op_id} was acknowledged (ok: {ok}) but is still in flight"),
        ));
    }
    if !ok && next.message_posts <= prev.message_posts {
        return Some(Violation::new(
            "HISTORY-ACK-SETTLES",
            format!("history write {op_id} failed and no message reported it"),
        ));
    }
    None
}
