use rune_core::undo::Step;

use crate::db::DocDb;

pub(crate) enum PendingStep {
    Edit(Step),
    Move { local_pos: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Backing {
    Draft,
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScratchRow {
    Absent,
    MayRemain,
}

pub(crate) enum Replica {
    Detached(Backing, ScratchRow),
    Binding {
        backing: Backing,
        base: String,
        pending: Vec<PendingStep>,
        opened_at: usize,
    },
    Bound(DocDb),
}

impl Replica {
    pub(crate) fn binding(backing: Backing, base: String, opened_at: usize) -> Replica {
        Replica::Binding {
            backing,
            base,
            pending: Vec::new(),
            opened_at,
        }
    }

    pub(crate) fn is_detached_draft(&self) -> bool {
        matches!(self, Replica::Detached(Backing::Draft, _))
    }

    fn backing(&self) -> Backing {
        match self {
            Replica::Detached(backing, _) | Replica::Binding { backing, .. } => *backing,
            Replica::Bound(db) if db.draft_row().is_some() => Backing::Draft,
            Replica::Bound(_) => Backing::File,
        }
    }

    fn scratch_row(&self) -> ScratchRow {
        match self {
            Replica::Detached(_, row) => *row,
            Replica::Binding {
                backing: Backing::Draft,
                ..
            } => ScratchRow::MayRemain,
            Replica::Binding {
                backing: Backing::File,
                ..
            } => ScratchRow::Absent,
            Replica::Bound(db) if db.draft_row().is_some() => ScratchRow::MayRemain,
            Replica::Bound(_) => ScratchRow::Absent,
        }
    }

    pub(crate) fn detach(&mut self) {
        *self = Replica::Detached(self.backing(), self.scratch_row());
    }

    pub(crate) fn detach_as_file(&mut self) {
        *self = Replica::Detached(Backing::File, self.scratch_row());
    }

    pub(crate) fn draft_row_may_outlive_publish(&self) -> bool {
        self.scratch_row() == ScratchRow::MayRemain
    }

    pub(crate) fn file_now_exists(&mut self) {
        if let Replica::Detached(backing, _) = self {
            *backing = Backing::File;
        }
    }

    pub(crate) fn is_binding(&self) -> bool {
        matches!(self, Replica::Binding { .. })
    }

    pub(crate) fn is_binding_with_unjournaled_steps(&self) -> bool {
        matches!(self, Replica::Binding { pending, .. } if !pending.is_empty())
    }

    pub(crate) fn record_edit(&mut self, step: Step) {
        if let Replica::Binding { pending, .. } = self {
            pending.push(PendingStep::Edit(step));
        }
    }

    pub(crate) fn record_move(&mut self, local_pos: usize) {
        if let Replica::Binding { pending, .. } = self {
            pending.push(PendingStep::Move { local_pos });
        }
    }

    pub(crate) fn is_bound(&self) -> bool {
        matches!(self, Replica::Bound(_))
    }

    pub(crate) fn doc_db(&self) -> Option<&DocDb> {
        match self {
            Replica::Bound(db) => Some(db),
            Replica::Detached(..) | Replica::Binding { .. } => None,
        }
    }

    pub(crate) fn doc_db_mut(&mut self) -> Option<&mut DocDb> {
        match self {
            Replica::Bound(db) => Some(db),
            Replica::Detached(..) | Replica::Binding { .. } => None,
        }
    }

    pub(crate) fn take_window(&mut self) -> ReplicaWindow {
        let detached = Replica::Detached(self.backing(), self.scratch_row());
        match std::mem::replace(self, detached) {
            Replica::Binding {
                base,
                pending,
                opened_at,
                ..
            } => ReplicaWindow {
                base: Some(base),
                pending,
                opened_at,
            },
            Replica::Detached(..) | Replica::Bound(_) => ReplicaWindow {
                base: None,
                pending: Vec::new(),
                opened_at: 0,
            },
        }
    }
}

pub(crate) struct ReplicaWindow {
    pub base: Option<String>,
    pub pending: Vec<PendingStep>,
    pub opened_at: usize,
}

impl ReplicaWindow {
    pub(crate) fn mirrored_steps(&self, journal_pos: usize) -> Option<usize> {
        self.base.as_ref()?;
        if self.pending.is_empty() {
            return None;
        }
        let mut depth = self.opened_at;
        let mut tip = self.opened_at;
        for step in &self.pending {
            match step {
                PendingStep::Edit(_) => {
                    depth += 1;
                    tip = depth;
                }
                PendingStep::Move { local_pos } => {
                    if !(self.opened_at..=tip).contains(local_pos) {
                        return None;
                    }
                    depth = *local_pos;
                }
            }
        }
        (depth == journal_pos).then(|| depth - self.opened_at)
    }
}

#[cfg(test)]
#[path = "replica_tests.rs"]
mod tests;
