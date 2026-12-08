use rune_core::undo::Step;

use crate::db::DocDb;

pub(crate) enum Replica {
    Detached,
    Binding { base: String, pending: Vec<Step> },
    Bound(DocDb),
}

impl Replica {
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
            Replica::Binding { base, pending } => ReplicaWindow {
                base: Some(base),
                pending,
            },
            Replica::Detached | Replica::Bound(_) => ReplicaWindow {
                base: None,
                pending: Vec::new(),
            },
        }
    }
}

pub(crate) struct ReplicaWindow {
    pub base: Option<String>,
    pub pending: Vec<Step>,
}
