use crate::snapshot::Snapshot;

use super::discharge::{
    discharge_history_ack, discharge_pending_highlight, discharge_pending_read,
    discharge_pending_rename, discharge_pending_reply, discharge_pending_save,
    discharge_pending_trash,
};
use super::session::{Outcome, State};
use super::step_exec::step_and_check;
use super::store_ops::drain_all_db_ops;

fn settled(state: &State, outcome: &Outcome) -> bool {
    outcome.violation.is_some() || state.app.should_quit
}

pub(super) fn discharge_in_flight(state: &mut State, prev: &mut Snapshot, outcome: &mut Outcome) {
    loop {
        drain_all_db_ops(state, prev, outcome);
        let mut saved = false;
        while !settled(state, outcome) {
            let Some((msg, tag, source)) = discharge_pending_save(state) else {
                break;
            };
            saved = true;
            step_and_check(state, prev, msg, tag, source, outcome);
        }
        if !saved || settled(state, outcome) {
            break;
        }
    }

    if !settled(state, outcome)
        && let Some((msg, tag)) = discharge_pending_rename(state)
    {
        step_and_check(state, prev, msg, tag, None, outcome);
    }

    if !settled(state, outcome)
        && let Some((msg, tag)) = discharge_pending_trash(state)
    {
        step_and_check(state, prev, msg, tag, None, outcome);
    }

    while !settled(state, outcome) {
        let Some((msg, tag)) = discharge_pending_highlight(state) else {
            break;
        };
        step_and_check(state, prev, msg, tag, None, outcome);
    }

    while !settled(state, outcome) {
        let Some((msg, tag)) = discharge_pending_read(state)
            .or_else(|| discharge_pending_reply(state))
            .or_else(|| discharge_history_ack(state))
        else {
            break;
        };
        step_and_check(state, prev, msg, tag, None, outcome);
    }

    drain_all_db_ops(state, prev, outcome);
}
