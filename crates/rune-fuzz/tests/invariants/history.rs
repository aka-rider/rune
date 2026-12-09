use rune_fuzz::invariant::history_ack_settles;
use rune_fuzz::snapshot::Snapshot;
use rune_fuzz::step::{MsgTag, StepCtx};

use crate::support::{base_ctx, base_snapshot};

fn in_flight(ops: &[u64], posts: u64) -> Snapshot {
    let mut snap = base_snapshot("tea");
    snap.history_writes_in_flight = ops.to_vec();
    snap.message_posts = posts;
    snap
}

fn ack(op_id: u64, ok: bool) -> StepCtx {
    let mut ctx = base_ctx();
    ctx.msg = MsgTag::HistoryAck { op_id, ok };
    ctx
}

#[test]
fn history_ack_settles_detects_an_acknowledged_write_still_in_flight() {
    for ok in [true, false] {
        let v = history_ack_settles(&in_flight(&[7], 0), &in_flight(&[7], 1), &ack(7, ok))
            .expect("an acknowledged write must leave the in-flight set");
        assert_eq!(v.id, "HISTORY-ACK-SETTLES");
    }
}

#[test]
fn history_ack_settles_detects_a_silent_failure() {
    let v = history_ack_settles(&in_flight(&[7, 8], 3), &in_flight(&[8], 3), &ack(7, false))
        .expect("a failed history write must be reported");
    assert_eq!(v.id, "HISTORY-ACK-SETTLES");
}

#[test]
fn history_ack_settles_accepts_a_quiet_success_a_reported_failure_and_other_steps() {
    assert_eq!(
        history_ack_settles(&in_flight(&[0], 0), &in_flight(&[], 0), &ack(0, true)),
        None
    );
    assert_eq!(
        history_ack_settles(
            &in_flight(&[u64::MAX], 0),
            &in_flight(&[], 1),
            &ack(u64::MAX, false)
        ),
        None
    );
    assert_eq!(
        history_ack_settles(&in_flight(&[7], 0), &in_flight(&[7], 0), &base_ctx()),
        None,
        "only an ack step settles a write"
    );
}
