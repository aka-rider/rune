use rune_core::buffer::AppliedEdit;
use rune_core::cursor::Cursor;
use rune_core::undo::EditKind;

use crate::db::DocDb;

pub(crate) struct ReplicaStep {
    pub edits: Vec<AppliedEdit>,
    pub cursors_before: Vec<Cursor>,
    pub cursors_after: Vec<Cursor>,
    pub kind: EditKind,
}

impl ReplicaStep {
    pub(crate) fn new(
        edits: &[AppliedEdit],
        cursors_before: &[Cursor],
        cursors_after: &[Cursor],
        kind: EditKind,
    ) -> ReplicaStep {
        ReplicaStep {
            edits: edits.to_vec(),
            cursors_before: cursors_before.to_vec(),
            cursors_after: cursors_after.to_vec(),
            kind,
        }
    }
}

pub(crate) enum PendingStep {
    Edit(ReplicaStep),
    Move { local_pos: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Backing {
    Draft,
    File,
}

pub(crate) enum Replica {
    Detached(Backing),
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
        matches!(self, Replica::Detached(Backing::Draft))
    }

    fn backing(&self) -> Backing {
        match self {
            Replica::Detached(backing) | Replica::Binding { backing, .. } => *backing,
            Replica::Bound(db) if db.draft_row().is_some() => Backing::Draft,
            Replica::Bound(_) => Backing::File,
        }
    }

    pub(crate) fn detach(&mut self) {
        *self = Replica::Detached(self.backing());
    }

    pub(crate) fn file_now_exists(&mut self) {
        if let Replica::Detached(backing) = self {
            *backing = Backing::File;
        }
    }

    pub(crate) fn is_binding(&self) -> bool {
        matches!(self, Replica::Binding { .. })
    }

    pub(crate) fn is_binding_with_unjournaled_steps(&self) -> bool {
        matches!(self, Replica::Binding { pending, .. } if !pending.is_empty())
    }

    pub(crate) fn record_edit(&mut self, step: ReplicaStep) {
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
            Replica::Detached(_) | Replica::Binding { .. } => None,
        }
    }

    pub(crate) fn doc_db_mut(&mut self) -> Option<&mut DocDb> {
        match self {
            Replica::Bound(db) => Some(db),
            Replica::Detached(_) | Replica::Binding { .. } => None,
        }
    }

    pub(crate) fn take_window(&mut self) -> ReplicaWindow {
        let backing = self.backing();
        match std::mem::replace(self, Replica::Detached(backing)) {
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
            Replica::Detached(_) | Replica::Bound(_) => ReplicaWindow {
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
