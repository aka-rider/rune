use std::collections::HashMap;

use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::document::DocumentId;
use crate::pointer::Clock;

use super::{LoopTx, Msg};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimerKey {
    Snapshot(DocumentId),
    Msg(TimerMsgKey),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimerMsgKey {
    SaveConfirm,
    QuitConfirm,
    MessagesCollapse,
    ProjectSearchSpinner,
    ProjectSearchDebounce,
    DragAutoscroll,
}

impl From<TimerMsgKey> for TimerKey {
    fn from(key: TimerMsgKey) -> TimerKey {
        TimerKey::Msg(key)
    }
}

struct TimerState {
    pending: HashMap<TimerKey, (Instant, Msg)>,
    tx: Option<LoopTx>,
    thread_spawned: bool,
}

pub struct TimerService {
    state: Mutex<TimerState>,
    condvar: Condvar,
    clock: Arc<dyn Clock + Send + Sync>,
}

impl TimerService {
    pub fn new(clock: Arc<dyn Clock + Send + Sync>) -> Arc<TimerService> {
        Arc::new(TimerService {
            state: Mutex::new(TimerState {
                pending: HashMap::new(),
                tx: None,
                thread_spawned: false,
            }),
            condvar: Condvar::new(),
            clock,
        })
    }

    pub fn attach(self: &Arc<Self>, tx: LoopTx) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.tx = Some(tx);
        if !state.thread_spawned {
            state.thread_spawned = true;
            let bg = Arc::clone(self);
            thread::spawn(move || bg.run());
        }
        drop(state);
        self.condvar.notify_one();
    }

    #[cfg(test)]
    fn nudge(&self) {
        let _pass_boundary = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.condvar.notify_one();
    }

    #[cfg(test)]
    pub(crate) fn armed_deadline(&self, key: TimerKey) -> Option<Instant> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.pending.get(&key).map(|&(deadline, _)| deadline)
    }

    pub fn arm(&self, key: TimerKey, delay: Duration, msg: Msg) {
        let deadline = self.clock.now() + delay;
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.pending.insert(key, (deadline, msg));
        drop(state);
        self.condvar.notify_one();
    }

    pub fn take_armed(&self, key: TimerKey) -> Option<Msg> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.pending.remove(&key).map(|(_, msg)| msg)
    }

    pub fn cancel(&self, key: TimerKey) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.pending.remove(&key);
    }

    fn run(self: Arc<Self>) {
        loop {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);

            let now = self.clock.now();
            let due_keys: Vec<TimerKey> = state
                .pending
                .iter()
                .filter(|&(_, &(deadline, _))| deadline <= now)
                .map(|(&key, _)| key)
                .collect();
            let mut due = Vec::new();
            for key in due_keys {
                if let Some((_, msg)) = state.pending.remove(&key) {
                    due.push(msg);
                }
            }

            if !due.is_empty() {
                if let Some(tx) = state.tx.clone() {
                    drop(state);
                    for msg in due {
                        tx.send(msg);
                    }
                }
                continue;
            }

            let next_deadline = state.pending.values().map(|&(d, _)| d).min();
            match next_deadline {
                Some(deadline) => {
                    let wait = deadline.saturating_duration_since(self.clock.now());
                    let (_state, _timed_out) = self
                        .condvar
                        .wait_timeout(state, wait)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
                None => {
                    let _state = self
                        .condvar
                        .wait(state)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::pointer::ManualClock;
    use crate::runtime::LoopRx;
    use std::num::NonZeroU64;

    const HOUR: Duration = Duration::from_secs(3600);

    fn doc_id(n: u64) -> DocumentId {
        DocumentId(NonZeroU64::new(n).expect("nonzero"))
    }

    fn snapshot_due(generation: u32) -> Msg {
        Msg::SnapshotDue {
            id: doc_id(1),
            generation,
        }
    }

    const SNAPSHOT: TimerKey = TimerKey::Snapshot(DocumentId(NonZeroU64::MIN));

    struct Rig {
        clock: Arc<ManualClock>,
        timer: Arc<TimerService>,
        rx: LoopRx,
    }

    fn rig() -> Rig {
        let clock = Arc::new(ManualClock::new());
        let timer = TimerService::new(Arc::clone(&clock) as Arc<dyn Clock + Send + Sync>);
        let (tx, rx) = crate::runtime::loop_channel(None);
        timer.attach(tx);
        Rig { clock, timer, rx }
    }

    impl Rig {
        fn pass(&self, by: Duration) -> Msg {
            self.clock.advance(by);
            self.timer.nudge();
            self.rx.recv().expect("the timer fires")
        }
    }

    fn generation_of(msg: Msg) -> u32 {
        match msg {
            Msg::SnapshotDue { generation, .. } => generation,
            other => panic!("expected Msg::SnapshotDue, got {other:?}"),
        }
    }

    #[test]
    fn arming_without_attach_never_panics_or_blocks() {
        let timer = TimerService::new(Arc::new(ManualClock::new()));
        timer.arm(SNAPSHOT, Duration::ZERO, snapshot_due(1));
    }

    #[test]
    fn fires_exactly_once_after_its_deadline() {
        let rig = rig();
        rig.timer.arm(SNAPSHOT, HOUR, snapshot_due(7));

        let fired = rig.pass(HOUR);

        assert_eq!(generation_of(fired), 7);
        assert_eq!(rig.timer.armed_deadline(SNAPSHOT), None);
    }

    #[test]
    fn does_not_fire_before_its_deadline() {
        let rig = rig();
        rig.timer.arm(SNAPSHOT, 2 * HOUR, snapshot_due(1));
        rig.timer.arm(
            TimerKey::from(TimerMsgKey::QuitConfirm),
            HOUR,
            Msg::Timer {
                key: TimerMsgKey::QuitConfirm,
                generation: 1,
            },
        );

        let fired = rig.pass(HOUR);

        assert!(matches!(fired, Msg::Timer { .. }), "{fired:?}");
        assert!(rig.timer.armed_deadline(SNAPSHOT).is_some());
    }

    #[test]
    fn rearming_the_same_key_replaces_its_deadline() {
        let rig = rig();
        rig.timer.arm(SNAPSHOT, 2 * HOUR, snapshot_due(1));
        rig.timer.arm(SNAPSHOT, HOUR, snapshot_due(2));

        let fired = rig.pass(HOUR);

        assert_eq!(generation_of(fired), 2, "the re-arm's generation must win");
        assert_eq!(
            rig.timer.armed_deadline(SNAPSHOT),
            None,
            "the superseded first arm must never fire on its own"
        );
    }

    #[test]
    fn distinct_keys_fire_independently() {
        let rig = rig();
        rig.timer.arm(SNAPSHOT, HOUR, snapshot_due(1));
        rig.timer.arm(
            TimerKey::from(TimerMsgKey::QuitConfirm),
            2 * HOUR,
            Msg::Timer {
                key: TimerMsgKey::QuitConfirm,
                generation: 1,
            },
        );

        let first = rig.pass(HOUR);
        let second = rig.pass(HOUR);

        assert!(matches!(first, Msg::SnapshotDue { .. }), "{first:?}");
        assert!(matches!(second, Msg::Timer { .. }), "{second:?}");
    }
}
