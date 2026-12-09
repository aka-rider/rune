use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use rune_core::assert_invariant;
use rune_core::undo::UNDO_WINDOW;

use crate::Error;
use crate::history::Lineage;
use crate::ids::{BindingToken, DocId, Seq};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenOrigin {
    base: Seq,
    history: Arc<[Seq]>,
    pos: usize,
}

impl TokenOrigin {
    pub fn at(base: Seq) -> TokenOrigin {
        TokenOrigin {
            base,
            history: Arc::from([]),
            pos: 0,
        }
    }

    pub fn from_lineage(lineage: &Lineage) -> TokenOrigin {
        TokenOrigin {
            base: lineage.base_seq,
            history: lineage.seqs().collect(),
            pos: lineage.done.len(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct DocUndoState {
    pub(crate) base_seq: Seq,
    local_seq: VecDeque<Seq>,
    pos: usize,
    forgotten: usize,
    poisoned: bool,
    forgotten_since_trim: usize,
}

impl DocUndoState {
    fn seeded(origin: &TokenOrigin) -> DocUndoState {
        DocUndoState {
            base_seq: origin.base,
            local_seq: origin.history.iter().copied().collect(),
            pos: origin.pos,
            forgotten: 0,
            poisoned: false,
            forgotten_since_trim: 0,
        }
    }

    pub(crate) fn settle<T>(&mut self, outcome: Result<T, Error>) -> Result<T, Error> {
        if outcome.is_err() {
            self.poisoned = true;
        }
        outcome
    }

    pub(crate) fn ensure_sound(&self) -> Result<(), Error> {
        if self.poisoned {
            return Err(Error::Invalid(
                "an earlier write for this document failed; its journal must be re-bridged"
                    .to_string(),
            ));
        }
        Ok(())
    }

    pub(crate) fn trim_due(&mut self) -> bool {
        if self.forgotten_since_trim < usize::from(UNDO_WINDOW) {
            return false;
        }
        self.forgotten_since_trim = 0;
        true
    }

    pub(crate) fn resolve(&self, local_pos: i64) -> Option<Seq> {
        match self.position(local_pos)? {
            0 => Some(self.base_seq),
            pos => self.local_seq.get(pos - 1).copied(),
        }
    }

    pub(crate) fn commit_pos(&mut self, local_pos: i64) {
        let pos = self.position(local_pos);
        assert_invariant!(pos.is_some(), || format!(
            "commit_pos: local position {local_pos} was never resolved"
        ));
        if let Some(pos) = pos {
            self.pos = pos;
        }
    }

    fn position(&self, local_pos: i64) -> Option<usize> {
        usize::try_from(local_pos)
            .ok()?
            .checked_sub(self.forgotten)
            .filter(|&pos| pos <= self.local_seq.len())
    }

    pub(crate) fn push_seq(&mut self, doc_id: DocId, seq: Seq) {
        self.local_seq.truncate(self.pos);
        assert_invariant!(self.local_seq.back().is_none_or(|&last| seq > last), || {
            format!(
                "append_edit doc {doc_id}: seq {seq} did not advance past the newest local seq {:?}",
                self.local_seq.back()
            )
        });
        self.local_seq.push_back(seq);
        self.pos = self.local_seq.len();
        self.forget_past_window();
    }

    fn forget_past_window(&mut self) {
        let excess = self.pos.saturating_sub(usize::from(UNDO_WINDOW));
        if let Some(&floor) = excess
            .checked_sub(1)
            .and_then(|newest| self.local_seq.get(newest))
        {
            self.base_seq = floor;
        }
        self.local_seq.drain(..excess);
        self.pos -= excess;
        self.forgotten += excess;
        self.forgotten_since_trim += excess;
    }
}

pub(crate) fn ensure_token_state<'a>(
    undo_state: &'a mut HashMap<BindingToken, DocUndoState>,
    token: BindingToken,
    origin: &TokenOrigin,
) -> &'a mut DocUndoState {
    undo_state
        .entry(token)
        .or_insert_with(|| DocUndoState::seeded(origin))
}

#[cfg(test)]
#[path = "token_state_tests.rs"]
mod tests;
