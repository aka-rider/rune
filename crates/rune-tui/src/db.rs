use std::collections::VecDeque;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};

use rune_db::{DbEvent, ObsId, OnEvent, Store};

use crate::document::DocumentId;
use crate::runtime::Msg;

enum Sink {
    Buffering(VecDeque<DbEvent>),
    Live(Sender<Msg>),
}

pub struct DbBridge {
    sink: Mutex<Sink>,
    arrived: Condvar,
}

impl DbBridge {
    pub fn bootstrap() -> Arc<DbBridge> {
        Arc::new(DbBridge {
            sink: Mutex::new(Sink::Buffering(VecDeque::new())),
            arrived: Condvar::new(),
        })
    }

    pub fn on_event(self: &Arc<Self>) -> OnEvent {
        let bridge = Arc::clone(self);
        Box::new(move |evt| bridge.deliver(evt))
    }

    fn deliver(&self, evt: DbEvent) {
        let mut sink = self
            .sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.route(&mut sink, evt);
    }

    fn route(&self, sink: &mut Sink, evt: DbEvent) {
        match sink {
            Sink::Buffering(buf) => {
                buf.push_back(evt);
                self.arrived.notify_all();
            }
            Sink::Live(tx) => {
                if let Err(mpsc::SendError(Msg::Db(undelivered))) = tx.send(Msg::Db(evt)) {
                    *sink = Sink::Buffering(VecDeque::from([undelivered]));
                }
            }
        }
    }

    pub fn detach(&self) {
        let mut sink = self
            .sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if matches!(*sink, Sink::Live(_)) {
            *sink = Sink::Buffering(VecDeque::new());
        }
    }

    pub fn take_undelivered_errors(&self) -> Vec<String> {
        let mut sink = self
            .sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Sink::Buffering(buf) = &mut *sink else {
            return Vec::new();
        };
        buf.drain(..)
            .filter_map(|evt| match evt {
                DbEvent::Err { error, .. } => Some(error.message),
                DbEvent::Fatal { error } => Some(error),
                DbEvent::Ok { .. } => None,
            })
            .collect()
    }

    pub fn wait_for_bootstrap_event(&self, mut pred: impl FnMut(&DbEvent) -> bool) -> DbEvent {
        self.wait_bootstrap(|buf| {
            let pos = buf.iter().position(&mut pred)?;
            buf.remove(pos)
        })
    }

    pub fn call_blocking(
        &self,
        enqueue: impl FnOnce() -> Result<u64, rune_db::Error>,
    ) -> Result<rune_db::OpOutcome, rune_db::DbFailure> {
        let op_id = enqueue().map_err(|e| rune_db::DbFailure::from(&e))?;
        match self.wait_for_bootstrap_event(|evt| match evt {
            DbEvent::Ok { id, .. } | DbEvent::Err { id, .. } => *id == op_id,
            DbEvent::Fatal { .. } => true,
        }) {
            DbEvent::Ok { result, .. } => Ok(result),
            DbEvent::Err { error, .. } => Err(error),
            DbEvent::Fatal { error } => Err(rune_db::DbFailure::new(
                rune_db::FailureKind::WriterGone,
                error,
            )),
        }
    }

    pub fn wait_until_bootstrap_event_arrived(&self, mut pred: impl FnMut(&DbEvent) -> bool) {
        self.wait_bootstrap(|buf| buf.iter().any(&mut pred).then_some(()));
    }

    fn wait_bootstrap<R>(&self, mut take: impl FnMut(&mut VecDeque<DbEvent>) -> Option<R>) -> R {
        let mut sink = self
            .sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if let Sink::Buffering(buf) = &mut *sink
                && let Some(found) = take(buf)
            {
                return found;
            }
            sink = self
                .arrived
                .wait(sink)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    pub fn attach(&self, tx: Sender<Msg>) {
        let mut sink = self
            .sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let backlog = match std::mem::replace(&mut *sink, Sink::Live(tx)) {
            Sink::Buffering(buf) => buf,
            Sink::Live(_) => VecDeque::new(),
        };
        for evt in backlog {
            self.route(&mut sink, evt);
        }
    }
}

// `Rebaseline` must never hydrate: replacing the buffer's live content with
// a stale row the instant the round trip lands would overwrite the user's
// own typing. `expect_row` pins the row this op was enqueued against, so
// both sides judge "same row" from one fact instead of two samplings.
#[derive(Clone, Copy)]
pub enum LoadPurpose {
    Recover,
    Rebaseline { expect_row: Option<i64> },
}

pub struct LoadIssue {
    pub issued_version: u64,
    pub purpose: LoadPurpose,
    pub path: crate::resolved::ResolvedPath,
}

pub struct PendingOp {
    pub doc: DocumentId,
    pub load: Option<LoadIssue>,
    // Each probe reads the whole file and inserts a fresh observation, so a
    // document already probing skips a redundant second one rather than
    // growing the store unboundedly for no new information.
    pub is_probe: bool,
    // Set only for a `Probe`/`MaterializePrepare` ack: if the CAS baseline
    // has moved on by the time the reply lands, the verdict no longer
    // describes the current world and the reply is dropped rather than
    // trusted.
    pub baseline_epoch: Option<u32>,
    // Set only for a `MergePrep`: the ack is trusted only if this still
    // matches the document's current pending attempt, so a later attempt
    // superseding this one can't have a stale ack mistaken for the live one.
    pub merge_gen: Option<crate::generation::MergeGen>,
    // True for an op that only reads one document's disk/journal state:
    // its failure means this document's read didn't land, never that the
    // store itself can no longer be trusted for recovery.
    pub doc_scoped: bool,
    pub is_append: bool,
    pub write_token: Option<rune_db::BindingToken>,
    pub scratch_name: Option<std::path::PathBuf>,
}

impl PendingOp {
    pub fn new(doc: DocumentId) -> PendingOp {
        PendingOp {
            doc,
            load: None,
            is_probe: false,
            baseline_epoch: None,
            merge_gen: None,
            doc_scoped: false,
            is_append: false,
            write_token: None,
            scratch_name: None,
        }
    }

    pub fn create_scratch(doc: DocumentId, scratch_name: Option<std::path::PathBuf>) -> PendingOp {
        PendingOp {
            scratch_name,
            ..PendingOp::new(doc)
        }
    }

    pub fn append(doc: DocumentId, token: rune_db::BindingToken) -> PendingOp {
        PendingOp {
            is_append: true,
            write_token: Some(token),
            ..PendingOp::new(doc)
        }
    }

    pub fn load(doc: DocumentId, issue: LoadIssue) -> PendingOp {
        PendingOp {
            load: Some(issue),
            doc_scoped: true,
            ..PendingOp::new(doc)
        }
    }

    pub fn probe(doc: DocumentId, baseline_epoch: u32) -> PendingOp {
        PendingOp {
            is_probe: true,
            baseline_epoch: Some(baseline_epoch),
            doc_scoped: true,
            ..PendingOp::new(doc)
        }
    }

    pub fn prepare(doc: DocumentId, baseline_epoch: u32) -> PendingOp {
        PendingOp {
            baseline_epoch: Some(baseline_epoch),
            ..PendingOp::new(doc)
        }
    }

    pub fn move_undo_pos(doc: DocumentId, token: rune_db::BindingToken) -> PendingOp {
        PendingOp {
            doc_scoped: true,
            write_token: Some(token),
            ..PendingOp::new(doc)
        }
    }

    pub fn housekeeping(doc: DocumentId) -> PendingOp {
        PendingOp {
            doc_scoped: true,
            ..PendingOp::new(doc)
        }
    }

    pub fn merge_prep(doc: DocumentId, generation: crate::generation::MergeGen) -> PendingOp {
        PendingOp {
            merge_gen: Some(generation),
            doc_scoped: true,
            ..PendingOp::new(doc)
        }
    }
}

pub struct Db {
    pub store: Store,
    pub bridge: Arc<DbBridge>,
    // Sticky for the process lifetime once set: there is no
    // reopen/reconnect path once this store can no longer be trusted for
    // recovery.
    pub degraded: bool,
}

impl Db {
    pub fn new(store: Store, bridge: Arc<DbBridge>, degraded: bool) -> Db {
        Db {
            store,
            bridge,
            degraded,
        }
    }

    pub(crate) fn writable(&self) -> Result<&Store, Refused> {
        if self.degraded {
            Err(Refused::Disabled)
        } else {
            Ok(&self.store)
        }
    }

    pub fn shutdown(self) -> Vec<String> {
        self.store.shutdown();
        self.bridge.take_undelivered_errors()
    }
}

// CreateOnly until the first successful create commits (no CAS baseline
// exists yet, so the publish is an atomic no-clobber `rename_excl` that
// must not overwrite a concurrent creator's file); OverwriteExisting once
// an established baseline exists (an ordinary compare-and-swap overwrite).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PublishMode {
    CreateOnly,
    OverwriteExisting,
}

impl PublishMode {
    pub fn is_create_only(self) -> bool {
        matches!(self, PublishMode::CreateOnly)
    }

    pub(crate) fn materialize_target(
        self,
        expect_obs: Option<rune_db::ObsId>,
    ) -> Option<rune_db::MaterializeTarget> {
        match self {
            PublishMode::CreateOnly => Some(rune_db::MaterializeTarget::BindNew),
            PublishMode::OverwriteExisting => {
                expect_obs.map(|expect| rune_db::MaterializeTarget::Existing { expect })
            }
        }
    }
}

pub use crate::db_types::DraftRow;
pub use crate::db_types::{DocDb, FileBinding};
pub(crate) use crate::db_types::{JournalSync, Refused};

#[path = "db_app.rs"]
mod db_app;

#[cfg(test)]
#[allow(clippy::panic)]
mod tests {
    use std::sync::mpsc;

    use rune_db::{DbEvent, OpOutcome};

    use super::DbBridge;
    use crate::runtime::Msg;

    fn failure(error: &str) -> DbEvent {
        DbEvent::Err {
            id: 1,
            error: rune_db::DbFailure::new(rune_db::FailureKind::Io, error),
        }
    }

    #[test]
    fn a_failure_landing_after_the_loop_ended_is_kept_for_the_exit_report() {
        let bridge = DbBridge::bootstrap();
        let (tx, rx) = mpsc::channel();
        bridge.attach(tx);
        let on_event = bridge.on_event();
        drop(rx);

        on_event(DbEvent::Ok {
            id: 0,
            result: OpOutcome::None,
        });
        on_event(failure("disk full"));
        on_event(DbEvent::Fatal {
            error: "writer panicked".to_string(),
        });

        assert_eq!(
            bridge.take_undelivered_errors(),
            ["disk full", "writer panicked"]
        );
        assert!(bridge.take_undelivered_errors().is_empty());
    }

    #[test]
    fn a_detached_bridge_keeps_later_failures_and_the_loop_still_holds_earlier_ones() {
        let bridge = DbBridge::bootstrap();
        let (tx, rx) = mpsc::channel();
        bridge.attach(tx);
        let on_event = bridge.on_event();
        on_event(failure("before"));

        bridge.detach();
        on_event(failure("after"));

        let queued: Vec<String> = rx
            .try_iter()
            .map(|msg| match msg {
                Msg::Db(DbEvent::Err { error, .. }) => error.message,
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(queued, ["before"]);
        assert_eq!(bridge.take_undelivered_errors(), ["after"]);
    }

    #[test]
    fn events_reach_a_live_loop_and_leave_nothing_behind() {
        let bridge = DbBridge::bootstrap();
        let (tx, rx) = mpsc::channel();
        let on_event = bridge.on_event();
        on_event(failure("before attach"));
        bridge.attach(tx);

        on_event(failure("after attach"));

        let received: Vec<String> = rx
            .try_iter()
            .map(|msg| match msg {
                Msg::Db(DbEvent::Err { error, .. }) => error.message,
                other => panic!("unexpected message {other:?}"),
            })
            .collect();
        assert_eq!(received, ["before attach", "after attach"]);
        assert!(bridge.take_undelivered_errors().is_empty());
    }
}
