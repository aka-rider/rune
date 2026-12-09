//! In-memory undo journal. The durable store persists every step and hands
//! the replayable lineage back on load, which `Journal::from_parts` installs.

use crate::assert_invariant;
use crate::buffer::{
    AppliedEdit, Buffer, BufferError, Edit, SortedEdits, duplicate_applied_start, edit_delta,
};
use crate::cursor::Cursor;
use std::collections::VecDeque;
use std::ops::Range;

use crate::undo_group::Entry;

/// Merge every pair of adjacent/overlapping edits where the EARLIER edit
/// is a PURE DELETE (`insert` empty) into one covering their union,
/// keeping the LATER edit's insert — the one shape
/// `Buffer::apply_edits`' `DuplicateEditStart` guard exists to refuse
/// downstream: two touching one-byte deletes are individually valid,
/// non-overlapping edits, but collapse to the identical post-edit `start`
/// once the earlier one's shift is accounted for. Merging first removes
/// the illegal state at its source instead of asking a caller to
/// disambiguate an already-collided pair. Chokepoint shared by
/// `inverse_edits` below (where two touching PURE-INSERT `AppliedEdit`s —
/// deliberately left un-merged going forward, in `rune-tui`'s own
/// `edit_core::coalesce_touching_edits`, so per-cursor identity survives a
/// clone-line-style batch — invert into two touching PURE DELETES, which
/// DO need merging: undo restores cursors from the step's own recorded
/// `cursors_before`, never from the inverse batch, so there is no cursor
/// identity left to lose here) and by that same `rune-tui` function, so
/// the merge rule itself is defined exactly once. `meta` rides along each
/// edit — a cursor id in `rune-tui`, `()` here — and `merge_meta` decides
/// how two merged edits' metadata combine.
pub fn coalesce_touching_deletes<T>(
    edits: Vec<(Edit, T)>,
    merge_meta: impl Fn(T, T) -> T,
) -> Vec<(Edit, T)> {
    if edits.len() <= 1 {
        return edits;
    }
    let mut sorted = edits;
    sorted.sort_by(|a, b| a.0.start.cmp(&b.0.start).then(a.0.end.cmp(&b.0.end)));

    let mut merged = Vec::with_capacity(sorted.len());
    let mut iter = sorted.into_iter();
    let Some(mut current) = iter.next() else {
        return merged;
    };
    for next in iter {
        if current.0.insert.is_empty() && current.0.end >= next.0.start {
            let start = current.0.start.min(next.0.start);
            let end = current.0.end.max(next.0.end);
            let insert = next.0.insert;
            let meta = merge_meta(current.1, next.1);
            current = (Edit { start, end, insert }, meta);
        } else {
            merged.push(current);
            current = next;
        }
    }
    merged.push(current);
    merged
}

/// Build the inverse edit batch for an applied-edit batch (undo): each
/// edit's insert becomes a delete range, and its deleted text becomes the
/// new insert.
///
/// Returns `BufferError::OutOfBounds` instead of panicking if
/// `ae.start + ae.insert.len()` would overflow `usize`. Unreachable from
/// any edit `apply_edits` itself produced (every real `start`/`len` is
/// bounded by a live document's byte length), but `edits` is `pub fn`
/// -reachable data — a lineage read back from SQLite — and
/// adversarial input must never panic the process, however unreachable
/// that path is for a well-formed journal.
///
/// Runs `coalesce_touching_deletes` on the raw inverse batch before
/// sorting/returning it: a forward step recording two touching PURE
/// INSERTS (legitimate — e.g. two multicursor `clone-line` edits on
/// adjacent lines, each landing at its own distinct post-edit `start`, so
/// the forward apply never collides) inverts into two touching PURE
/// DELETES, which — left separate — WOULD collide on `apply_edits`'
/// `DuplicateEditStart` check the moment this batch is applied. Merging
/// here means undo is total for exactly the batches the forward path
/// legitimately allowed to be recorded, without weakening
/// `DuplicateEditStart` itself: any batch that still collides after this
/// merge (e.g. a corrupted/adversarial persisted journal row) is still
/// refused by `apply_edits`, unchanged.
pub fn inverse_edits(edits: &[AppliedEdit]) -> Result<SortedEdits, BufferError> {
    let mut raw = Vec::with_capacity(edits.len());
    for ae in edits {
        let end = ae
            .start
            .checked_add(ae.insert.len())
            .ok_or(BufferError::OutOfBounds {
                start: ae.start,
                end: usize::MAX,
                len: usize::MAX,
            })?;
        raw.push((
            Edit {
                start: ae.start,
                end,
                insert: ae.deleted.clone(),
            },
            (),
        ));
    }
    let merged = coalesce_touching_deletes(raw, |(), ()| ());
    let plain: Vec<Edit> = merged.into_iter().map(|(e, ())| e).collect();
    Ok(SortedEdits::sort(&plain))
}

pub fn apply_inverse(buf: &Buffer, edits: &[AppliedEdit]) -> Result<Buffer, BufferError> {
    let mut work = buf.clone();
    apply_inverse_in_place(&mut work, edits)?;
    Ok(work)
}

pub fn apply_inverse_in_place(buf: &mut Buffer, edits: &[AppliedEdit]) -> Result<(), BufferError> {
    buf.apply_edits_in_place(&inverse_edits(edits)?)
}

pub fn reapply(buf: &Buffer, edits: &[AppliedEdit]) -> Result<Buffer, BufferError> {
    replay(buf, edits, DeletedText::Trusted)
}

pub fn reapply_verified(buf: &Buffer, edits: &[AppliedEdit]) -> Result<Buffer, BufferError> {
    replay(buf, edits, DeletedText::Verified)
}

pub fn reapply_in_place(buf: &mut Buffer, edits: &[AppliedEdit]) -> Result<(), BufferError> {
    replay_in_place(buf, edits, DeletedText::Trusted)
}

#[derive(Clone, Copy)]
enum DeletedText {
    Trusted,
    Verified,
}

fn replay(
    buf: &Buffer,
    edits: &[AppliedEdit],
    deleted: DeletedText,
) -> Result<Buffer, BufferError> {
    let mut work = buf.clone();
    replay_in_place(&mut work, edits, deleted)?;
    Ok(work)
}

fn replay_in_place(
    buf: &mut Buffer,
    edits: &[AppliedEdit],
    deleted: DeletedText,
) -> Result<(), BufferError> {
    let forward = forward_edits(buf.content(), edits, deleted)?;
    buf.apply_edits_in_place(&forward)
}

fn forward_edits(
    content: &str,
    edits: &[AppliedEdit],
    deleted: DeletedText,
) -> Result<SortedEdits, BufferError> {
    if let Some(start) = duplicate_applied_start(edits) {
        return Err(BufferError::DuplicateEditStart { start });
    }
    let mut ascending: Vec<&AppliedEdit> = edits.iter().collect();
    ascending.sort_by_key(|e| e.start);
    let mut shift: isize = 0;
    let mut forward = Vec::with_capacity(ascending.len());
    for e in ascending {
        let out_of_bounds = BufferError::OutOfBounds {
            start: e.start,
            end: usize::MAX,
            len: content.len(),
        };
        let start = shift
            .checked_neg()
            .and_then(|back| e.start.checked_add_signed(back))
            .ok_or(out_of_bounds.clone())?;
        let end = start
            .checked_add(e.deleted.len())
            .ok_or(out_of_bounds.clone())?;
        if let DeletedText::Verified = deleted {
            check_deleted_text(content, start..end, e)?;
        }
        shift = shift
            .checked_add(edit_delta(e.deleted.len(), e.insert.len()))
            .ok_or(out_of_bounds)?;
        forward.push(Edit {
            start,
            end,
            insert: e.insert.clone(),
        });
    }
    forward.reverse();
    SortedEdits::validate(forward)
}

fn check_deleted_text(
    content: &str,
    range: Range<usize>,
    edit: &AppliedEdit,
) -> Result<(), BufferError> {
    match content.get(range.clone()) {
        Some(held) if held == edit.deleted => Ok(()),
        Some(_) => Err(BufferError::DeletedTextMismatch { start: edit.start }),
        None => Err(BufferError::OutOfBounds {
            start: range.start,
            end: range.end,
            len: content.len(),
        }),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditKind {
    Insert,
    DeleteLeft,
    DeleteRight,
    DeleteWordLeft,
    DeleteWordRight,
    Paste,
    Cut,
    StripTrailingWhitespace,
    #[default]
    Other,
}

/// One undo/redo unit: the edits applied plus cursor state before/after, so
/// undo/redo restores selection alongside content.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Step {
    pub edits: Vec<AppliedEdit>,
    pub cursors_before: Vec<Cursor>,
    pub cursors_after: Vec<Cursor>,
    pub kind: EditKind,
    pub seals_before: bool,
}

pub const UNDO_WINDOW: u16 = 1000;

#[derive(Debug, Clone, Copy)]
pub struct JournalCommit(usize);

impl JournalCommit {
    pub fn target(&self) -> usize {
        self.0
    }
}

/// In-memory undo/redo journal. `push` truncates any redo tail, matching a
/// normal editor undo stack (the durable store adds persistence behind the
/// same peek-then-commit shape, not a new one).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Journal {
    entries: VecDeque<Entry>,
    pos: usize,
    sealed: bool,
    forgotten: usize,
}

impl Journal {
    pub fn new() -> Journal {
        Journal::default()
    }

    pub fn from_parts(done: Vec<Step>, undone: Vec<Step>) -> Journal {
        let pos = done.len();
        let mut journal = Journal::new();
        for step in done.into_iter().chain(undone) {
            journal.append(step);
        }
        journal.pos = pos;
        journal
    }

    /// Record a new step, discarding any redo tail past the current
    /// position.
    pub fn push(&mut self, mut step: Step) -> &Step {
        self.entries.truncate(self.pos);
        step.seals_before |= std::mem::take(&mut self.sealed);
        self.make_room();
        self.pos += 1;
        self.append(step).step()
    }

    fn make_room(&mut self) {
        let excess = (self.pos + 1).saturating_sub(usize::from(UNDO_WINDOW));
        self.entries.drain(..excess);
        self.pos -= excess;
        self.forgotten += excess;
    }

    pub fn seal(&mut self) {
        self.sealed = true;
    }

    fn append(&mut self, step: Step) -> &Entry {
        let entry = Entry::after(self.entries.back(), step);
        self.entries.push_back_mut(entry)
    }

    pub fn undo_group_len(&self) -> usize {
        match self.pos.checked_sub(1) {
            Some(newest_done) => self.pos - self.group_around(newest_done).start,
            None => 0,
        }
    }

    pub fn redo_group_len(&self) -> usize {
        if self.pos < self.entries.len() {
            self.group_around(self.pos).end - self.pos
        } else {
            0
        }
    }

    pub fn group_of(&self, step: usize) -> Option<Range<usize>> {
        let kept = step.checked_sub(self.forgotten)?;
        (kept < self.entries.len()).then(|| {
            let group = self.group_around(kept);
            group.start + self.forgotten..group.end + self.forgotten
        })
    }

    fn group_around(&self, step: usize) -> Range<usize> {
        let joined_before = self
            .entries
            .iter()
            .take(step + 1)
            .skip(1)
            .rev()
            .take_while(|e| !e.starts_group())
            .count();
        let joined_after = self
            .entries
            .iter()
            .skip(step + 1)
            .take_while(|e| !e.starts_group())
            .count();
        step - joined_before..step + 1 + joined_after
    }

    pub fn undo_steps(&self, count: usize) -> impl Iterator<Item = (&Step, JournalCommit)> {
        self.entries
            .iter()
            .enumerate()
            .take(self.pos)
            .skip(self.pos.saturating_sub(count))
            .rev()
            .map(|(i, e)| (e.step(), JournalCommit(self.forgotten + i)))
    }

    pub fn redo_steps(&self, count: usize) -> impl Iterator<Item = (&Step, JournalCommit)> {
        self.entries
            .iter()
            .enumerate()
            .skip(self.pos)
            .take(count)
            .map(|(i, e)| (e.step(), JournalCommit(self.forgotten + i + 1)))
    }

    pub fn undo_peek(&self) -> Option<(&Step, JournalCommit)> {
        self.undo_steps(1).next()
    }

    pub fn redo_peek(&self) -> Option<(&Step, JournalCommit)> {
        self.redo_steps(1).next()
    }

    pub fn commit(&mut self, token: JournalCommit) {
        let kept = token.0.checked_sub(self.forgotten);
        assert_invariant!(kept.is_some(), || format!(
            "commit: position {} lies below the undo floor {}",
            token.0, self.forgotten
        ));
        self.pos = kept.unwrap_or(0);
        self.sealed = true;
    }

    pub fn pos(&self) -> usize {
        self.forgotten + self.pos
    }

    pub fn floor(&self) -> usize {
        self.forgotten
    }

    pub fn steps(&self) -> impl DoubleEndedIterator<Item = &Step> + ExactSizeIterator {
        self.entries.iter().map(Entry::step)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
#[path = "undo_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "undo_in_place_tests.rs"]
mod in_place_tests;

#[cfg(test)]
#[path = "undo_window_tests.rs"]
mod window_tests;
