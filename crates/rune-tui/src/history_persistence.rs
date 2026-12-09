use std::borrow::Borrow;
use std::collections::HashSet;

use crate::db::Db;

pub struct HistoryPersistence<K = String> {
    pub(crate) last_persisted: Option<K>,
    pub(crate) newest_op: Option<u64>,
    pub(crate) ops: HashSet<u64>,
}

impl<K> HistoryPersistence<K> {
    pub fn new() -> HistoryPersistence<K> {
        HistoryPersistence {
            last_persisted: None,
            newest_op: None,
            ops: HashSet::new(),
        }
    }

    /// `None` means nothing was enqueued (debounced, no store, or
    /// degraded); `Some` carries `write`'s own result — the caller surfaces
    /// a failure itself, since only it knows the right noun ("search
    /// history" vs "command history").
    pub fn touch<Q>(
        &mut self,
        db: Option<&Db>,
        value: &Q,
        write: impl FnOnce(&Db) -> Result<u64, rune_db::Error>,
    ) -> Option<Result<u64, rune_db::Error>>
    where
        K: Borrow<Q>,
        Q: PartialEq + ToOwned<Owned = K> + ?Sized,
    {
        if self.last_persisted.as_ref().map(Borrow::borrow) == Some(value) {
            return None;
        }
        let db = db?;
        if db.degraded {
            return None;
        }
        match write(db) {
            Ok(op_id) => {
                self.ops.insert(op_id);
                self.last_persisted = Some(value.to_owned());
                self.newest_op = Some(op_id);
                Some(Ok(op_id))
            }
            Err(e) => Some(Err(e)),
        }
    }

    pub fn abandon_all(&mut self) {
        self.ops.clear();
        self.last_persisted = None;
        self.newest_op = None;
    }

    pub fn ack(&mut self, op_id: u64) -> bool {
        self.ops.remove(&op_id)
    }

    /// Rolls the debounce back on a failed write, so the same value is
    /// eligible to retry rather than being mistaken for already durable.
    /// Only the newest write owns the guard: an older write failing leaves
    /// the newer value's guard in place.
    pub fn fail(&mut self, op_id: u64) -> bool {
        if self.ops.remove(&op_id) {
            if self.newest_op == Some(op_id) {
                self.last_persisted = None;
                self.newest_op = None;
            }
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::db::DbBridge;
    use rune_db::{ClockFn, Store};
    use rune_vfs::{Mem, Vfs};
    use std::sync::Arc;

    fn live_db() -> Db {
        let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(Mem::new());
        let clock: ClockFn = Arc::new(std::time::SystemTime::now);
        let store = Store::open_in_memory(clock, vfs, Box::new(|_evt| {})).expect("open store");
        Db::new(store, DbBridge::bootstrap(), false)
    }

    fn two_writes_in_flight(db: &Db) -> HistoryPersistence {
        let mut hp: HistoryPersistence = HistoryPersistence::new();
        assert!(hp.touch(Some(db), "a", |_| Ok(1)).is_some());
        assert!(hp.touch(Some(db), "b", |_| Ok(2)).is_some());
        hp
    }

    #[test]
    fn a_failed_newest_write_lets_its_value_be_written_again() {
        let db = live_db();
        let mut hp = two_writes_in_flight(&db);

        assert!(hp.fail(2));

        assert!(hp.touch(Some(&db), "b", |_| Ok(3)).is_some());
    }

    #[test]
    fn a_failed_older_write_keeps_the_newer_value_from_being_written_twice() {
        let db = live_db();
        let mut hp = two_writes_in_flight(&db);

        assert!(hp.fail(1));

        assert!(hp.touch(Some(&db), "b", |_| Ok(3)).is_none());
        assert!(hp.ack(2));
    }

    #[test]
    fn no_store_never_calls_write() {
        let mut hp: HistoryPersistence = HistoryPersistence::new();
        let called = std::cell::Cell::new(false);
        assert!(
            hp.touch(None, "hi", |_| {
                called.set(true);
                Ok(1)
            })
            .is_none()
        );
        assert!(!called.get());
    }

    #[test]
    fn an_untracked_op_id_is_not_acked_or_failed() {
        let mut hp: HistoryPersistence = HistoryPersistence::new();
        assert!(!hp.fail(1));
        assert!(!hp.ack(1));
    }
}
