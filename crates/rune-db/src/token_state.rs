use std::collections::HashMap;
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

/// This writer thread's own record of one [`BindingToken`]'s LOCAL
/// undo-position numbering, scoped to THIS process's session (never shared
/// or persisted). A token is minted fresh by the app on every bind/rebind
/// (`rune-tui`'s `DocDb::new`), so this map starts every token from its
/// [`TokenOrigin`] — two tokens sharing one [`DocId`] (unreachable via any
/// real open path, but not structurally prevented) each get their own
/// independent entry rather than racing to fill one shared sequence.
/// `base_seq` is the durable seq local position `forgotten` resolves to;
/// `local_seq[i]` is the durable seq local position `forgotten + i + 1` resolves to —
/// first the origin's stored history, then each `AppendEdit` THIS writer
/// thread has run for this token, in the order they ran. Rebuilding this
/// table from ops this thread has ALREADY executed — rather than trusting a
/// value carried in from the app, which can only know an op's outcome once
/// its ack has round-tripped — is what makes `OpKind::MoveUndoPos`'s
/// resolution exact instead of a guess at an in-flight ack.
#[derive(Clone)]
pub(crate) struct DocUndoState {
    pub(crate) base_seq: Seq,
    pub(crate) local_seq: Vec<Seq>,
    pub(crate) pos: usize,
    forgotten: usize,
    poisoned: bool,
}

impl DocUndoState {
    fn seeded(origin: &TokenOrigin) -> DocUndoState {
        DocUndoState {
            base_seq: origin.base,
            local_seq: origin.history.to_vec(),
            pos: origin.pos,
            forgotten: 0,
            poisoned: false,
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

    /// The durable seq LOCAL undo position `local_pos` resolves to, or
    /// `None` if this state has no entry for it — `local_pos` is deeper than
    /// any `AppendEdit` this thread has actually run for this token, an
    /// invariant violation the writer's single FIFO queue should make
    /// unreachable (see `OpKind::MoveUndoPos`'s doc comment) — never
    /// silently approximated.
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
        assert_invariant!(self.local_seq.last().is_none_or(|&last| seq > last), || {
            format!(
                "append_edit doc {doc_id}: seq {seq} did not advance past local_seq.last() {:?}",
                self.local_seq.last()
            )
        });
        self.local_seq.push(seq);
        self.pos = self.local_seq.len();
        self.forget_past_window();
    }

    pub(crate) fn pushed(&self, doc_id: DocId, seq: Seq) -> DocUndoState {
        let mut next = self.clone();
        next.push_seq(doc_id, seq);
        next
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
    }
}

/// Looks up `token`'s [`DocUndoState`], seeding it from `origin` on first
/// sight — a token's numbering starts the instant its first op reaches the
/// front of the writer's queue, whichever op that is.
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
