use rune_core::undo::Step;

use crate::db::DocDb;

pub(crate) enum PendingStep {
    Edit(Step),
    Move {
        local_pos: usize,
        content_changed: bool,
    },
}

pub(crate) enum Replica {
    Detached,
    Binding {
        base: String,
        pending: Vec<PendingStep>,
        opened_on_empty_journal: bool,
    },
    Bound(DocDb),
}

impl Replica {
    pub(crate) fn binding(base: String, journal_len: usize) -> Replica {
        Replica::Binding {
            base,
            pending: Vec::new(),
            opened_on_empty_journal: journal_len == 0,
        }
    }

    pub(crate) fn is_detached(&self) -> bool {
        matches!(self, Replica::Detached)
    }

    pub(crate) fn is_binding(&self) -> bool {
        matches!(self, Replica::Binding { .. })
    }

    pub(crate) fn record_edit(&mut self, step: Step) {
        if let Replica::Binding { pending, .. } = self {
            pending.push(PendingStep::Edit(step));
        }
    }

    pub(crate) fn record_move(&mut self, local_pos: usize, content_changed: bool) {
        if let Replica::Binding { pending, .. } = self {
            pending.push(PendingStep::Move {
                local_pos,
                content_changed,
            });
        }
    }

    pub(crate) fn is_bound(&self) -> bool {
        matches!(self, Replica::Bound(_))
    }

    pub(crate) fn doc_db(&self) -> Option<&DocDb> {
        match self {
            Replica::Bound(db) => Some(db),
            Replica::Detached | Replica::Binding { .. } => None,
        }
    }

    pub(crate) fn doc_db_mut(&mut self) -> Option<&mut DocDb> {
        match self {
            Replica::Bound(db) => Some(db),
            Replica::Detached | Replica::Binding { .. } => None,
        }
    }

    pub(crate) fn take_window(&mut self) -> ReplicaWindow {
        match std::mem::replace(self, Replica::Detached) {
            Replica::Binding {
                base,
                pending,
                opened_on_empty_journal,
            } => ReplicaWindow {
                base: Some(base),
                pending,
                opened_on_empty_journal,
            },
            Replica::Detached | Replica::Bound(_) => ReplicaWindow {
                base: None,
                pending: Vec::new(),
                opened_on_empty_journal: false,
            },
        }
    }
}

pub(crate) struct ReplicaWindow {
    pub base: Option<String>,
    pub pending: Vec<PendingStep>,
    pub opened_on_empty_journal: bool,
}

impl ReplicaWindow {
    pub(crate) fn mirrors_journal_at(&self, journal_pos: usize) -> bool {
        self.base.is_some()
            && self.opened_on_empty_journal
            && !self.pending.is_empty()
            && self.depth_after_replay() == journal_pos
    }

    fn depth_after_replay(&self) -> usize {
        self.pending.iter().fold(0, |depth, step| match step {
            PendingStep::Edit(_) => depth + 1,
            PendingStep::Move { local_pos, .. } => *local_pos,
        })
    }
}

#[cfg(test)]
#[path = "replica_tests.rs"]
mod tests;
