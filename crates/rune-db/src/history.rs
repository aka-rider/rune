use std::fmt;
use std::time::SystemTime;

use rusqlite::{OptionalExtension, Transaction, params};

use rune_core::buffer::{Buffer, BufferError, clamp_to_char_boundary};
use rune_core::coords::BufferOffset;
use rune_core::cursor::Cursor;
use rune_core::undo::{Step, UNDO_WINDOW, reapply_verified};

use crate::Error;
use crate::ids::{DocId, Seq, SessionId};
use crate::journal::{self, EditRow};
use crate::snapshot::{self, Anchor};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineageStep {
    pub seq: Seq,
    pub step: Step,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lineage {
    pub base_seq: Seq,
    pub done: Vec<LineageStep>,
    pub undone: Vec<LineageStep>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryLoss {
    Unreplayable(ReplayFault),
    Unreadable,
    BaselineMissing,
    PositionRepaired,
    RedoTailDropped,
    Truncated,
    MergeNotResumed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplayFault {
    Step { seq: Seq, error: BufferError },
    Diverged,
}

impl fmt::Display for ReplayFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReplayFault::Step { seq, error } => write!(f, "step {seq}: {error}"),
            ReplayFault::Diverged => write!(f, "it replays to other text than the document shows"),
        }
    }
}

impl Lineage {
    pub fn position_seq(&self) -> Seq {
        self.done.last().map_or(self.base_seq, |s| s.seq)
    }

    pub fn seqs(&self) -> impl Iterator<Item = Seq> + '_ {
        self.done.iter().chain(&self.undone).map(|s| s.seq)
    }
}

struct Floor {
    seq: Seq,
    content: String,
}

#[derive(Default)]
struct Excess {
    floor: Option<Floor>,
    redo_cut: Option<Seq>,
}

impl Excess {
    fn is_empty(&self) -> bool {
        self.floor.is_none() && self.redo_cut.is_none()
    }
}

pub(crate) struct Replay {
    pub(crate) lineage: Lineage,
    pub(crate) loss: Option<HistoryLoss>,
    excess: Excess,
}

impl Replay {
    fn lost(position: Seq, loss: HistoryLoss) -> Replay {
        Replay {
            lineage: Lineage {
                base_seq: position,
                ..Lineage::default()
            },
            loss: Some(loss),
            excess: Excess::default(),
        }
    }
}

struct Window {
    anchor: Anchor,
    floor_seq: Option<Seq>,
    redo_cut: Option<Seq>,
    rows: Vec<EditRow>,
}

/// The lineage of `session_id`'s `doc_id` for a tab that shows `shown`. A
/// history that is lost is lost once: a rebase snapshot of `shown` is
/// written at the current position, so the next read starts there instead
/// of failing on the same rows again. No row is deleted, and the snapshot is
/// written only when the journal itself recovers `shown` at that position,
/// so it can never change what recovery returns.
pub(crate) fn read_lineage(
    tx: &Transaction<'_>,
    session_id: SessionId,
    doc_id: DocId,
    shown: &str,
    now: SystemTime,
) -> Result<(Lineage, Option<HistoryLoss>), Error> {
    let Replay {
        lineage,
        loss,
        excess,
    } = replay(tx, session_id, doc_id, shown)?;
    if loss.is_some() {
        rebase_at(tx, session_id, doc_id, shown, lineage.position_seq(), now)?;
    }
    let loss = loss.or_else(|| (!excess.is_empty()).then_some(HistoryLoss::Truncated));
    Ok((lineage, loss))
}

fn rebase_at(
    tx: &Transaction<'_>,
    session_id: SessionId,
    doc_id: DocId,
    shown: &str,
    position: Seq,
    now: SystemTime,
) -> Result<(), Error> {
    if snapshot::has_rebase_at(tx, session_id, doc_id, position)? {
        return Ok(());
    }
    let journal_agrees = match snapshot::recover_document(tx, session_id, doc_id) {
        Ok(recovered) => recovered.content == shown,
        Err(e) if e.is_stored_data_damage() => false,
        Err(e) => return Err(e),
    };
    if journal_agrees {
        snapshot::create_rebase_snapshot(tx, session_id, now, doc_id, shown, position)?;
    }
    Ok(())
}

/// Reads the durable history of `session_id`'s `doc_id` as a replayable
/// lineage, proving that the content at the undo position is `shown`. A
/// pure read: it never deletes or rewrites a row, because a live binding
/// elsewhere may already number its undo positions against those rows. A
/// history that cannot be read or does not replay is reported as a loss
/// and replaced by an empty lineage at the current position; it is never
/// pruned. The replay starts at the newest rebase snapshot, so rows below
/// one are never read.
pub(crate) fn replay(
    tx: &Transaction<'_>,
    session_id: SessionId,
    doc_id: DocId,
    shown: &str,
) -> Result<Replay, Error> {
    let position = journal::current_seq(tx, session_id, doc_id)?;
    let window = match read_window(tx, session_id, doc_id, position) {
        Ok(Some(window)) => window,
        Ok(None) => return Ok(Replay::lost(position, HistoryLoss::Unreadable)),
        Err(e) if e.is_stored_data_damage() => {
            return Ok(Replay::lost(position, HistoryLoss::Unreadable));
        }
        Err(e) => return Err(e),
    };
    Ok(fold(window, position, shown)
        .unwrap_or_else(|fault| Replay::lost(position, HistoryLoss::Unreplayable(fault))))
}

/// Deletes the steps `replay` kept out of the lineage because of the cap: the
/// done steps older than the window, leaving a snapshot of the content at the
/// new floor, and the redo steps past its far end. Only a session that no
/// binding has numbered positions against yet may call this: the rows it
/// deletes are rows a live token could still map an undo onto.
pub(crate) fn trim_to_cap(
    tx: &Transaction<'_>,
    session_id: SessionId,
    doc_id: DocId,
    replay: &Replay,
    now: SystemTime,
) -> Result<bool, Error> {
    let Excess { floor, redo_cut } = &replay.excess;
    if let Some(floor) = floor {
        cut_below(tx, session_id, doc_id, floor.seq)?;
        snapshot::create_snapshot(tx, session_id, now, doc_id, &floor.content, floor.seq)?;
    }
    if let Some(cut) = redo_cut {
        tx.execute(
            "DELETE FROM events WHERE doc_id=?1 AND session_id=?2 AND seq >= ?3",
            params![doc_id, session_id, cut],
        )?;
        tx.execute(
            "DELETE FROM snapshots WHERE doc_id=?1 AND session_id=?2 AND seq >= ?3",
            params![doc_id, session_id, cut],
        )?;
    }
    Ok(!replay.excess.is_empty())
}

fn cut_below(
    tx: &Transaction<'_>,
    session_id: SessionId,
    doc_id: DocId,
    floor: Seq,
) -> Result<(), Error> {
    tx.execute(
        "DELETE FROM events WHERE doc_id=?1 AND session_id=?2 AND seq <= ?3",
        params![doc_id, session_id, floor],
    )?;
    tx.execute(
        "DELETE FROM snapshots WHERE doc_id=?1 AND session_id=?2 AND seq <= ?3",
        params![doc_id, session_id, floor],
    )?;
    Ok(())
}

// A live binding has forgotten every step at or below `floor`, so those rows
// can go. They go in batches of a whole window, so the snapshot that anchors
// the new floor is written once per window of steps instead of once per edit.
pub(crate) fn forget_below(
    tx: &Transaction<'_>,
    session_id: SessionId,
    doc_id: DocId,
    floor: Seq,
    now: SystemTime,
) -> Result<(), Error> {
    let batch_full: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE doc_id=?1 AND session_id=?2 AND seq <= ?3 \
         ORDER BY seq DESC LIMIT 1 OFFSET ?4)",
        params![doc_id, session_id, floor, UNDO_WINDOW - 1],
        |r| r.get(0),
    )?;
    if !batch_full {
        return Ok(());
    }
    let Some(anchor) = snapshot::anchor_at(tx, session_id, doc_id, floor)? else {
        return cut_below(tx, session_id, doc_id, floor);
    };
    let at_floor = snapshot::replay_onto(tx, session_id, doc_id, anchor, floor)?;
    cut_below(tx, session_id, doc_id, floor)?;
    snapshot::create_snapshot(tx, session_id, now, doc_id, &at_floor.content, floor)?;
    Ok(())
}

fn capped_floor(
    tx: &Transaction<'_>,
    session_id: SessionId,
    doc_id: DocId,
    position: Seq,
    base: Seq,
) -> Result<Option<Seq>, Error> {
    tx.query_row(
        "SELECT seq FROM events WHERE doc_id=?1 AND session_id=?2 \
         AND seq > ?4 AND seq <= ?5 \
         ORDER BY seq DESC LIMIT 1 OFFSET ?3",
        params![doc_id, session_id, UNDO_WINDOW, base, position],
        |r| r.get(0),
    )
    .optional()
    .map_err(Error::from)
}

fn first_redo_step_past_cap(
    tx: &Transaction<'_>,
    session_id: SessionId,
    doc_id: DocId,
    position: Seq,
) -> Result<Option<Seq>, Error> {
    tx.query_row(
        "SELECT seq FROM events WHERE doc_id=?1 AND session_id=?2 AND seq > ?4 \
         ORDER BY seq ASC LIMIT 1 OFFSET ?3",
        params![doc_id, session_id, UNDO_WINDOW, position],
        |r| r.get(0),
    )
    .optional()
    .map_err(Error::from)
}

fn read_window(
    tx: &Transaction<'_>,
    session_id: SessionId,
    doc_id: DocId,
    position: Seq,
) -> Result<Option<Window>, Error> {
    let base = match snapshot::newest_rebase_anchor_at(tx, session_id, doc_id, position)? {
        Some(rebase) => Some(rebase),
        None => snapshot::oldest_anchor(tx, session_id, doc_id)?,
    };
    let floor_seq = capped_floor(
        tx,
        session_id,
        doc_id,
        position,
        base.as_ref().map_or(Seq(0), |anchor| anchor.seq),
    )?;
    let anchor = match floor_seq {
        Some(floor) => snapshot::newest_anchor_at(tx, session_id, doc_id, floor)?,
        None => Some(base.unwrap_or_else(Anchor::empty)),
    };
    let Some(anchor) = anchor else {
        return Ok(None);
    };
    let redo_cut = first_redo_step_past_cap(tx, session_id, doc_id, position)?;
    let newest_kept = redo_cut.map_or(Seq(i64::MAX), |cut| Seq(cut.0 - 1));
    let rows = journal::edits_in_range(tx, session_id, doc_id, anchor.seq, newest_kept)?;
    Ok(Some(Window {
        anchor,
        floor_seq,
        redo_cut,
        rows,
    }))
}

fn fold(window: Window, position: Seq, shown: &str) -> Result<Replay, ReplayFault> {
    let Window {
        anchor,
        floor_seq,
        redo_cut,
        rows,
    } = window;
    let dropped = floor_seq.map_or(0, |floor| rows.partition_point(|row| row.seq <= floor));
    let mut kept = rows;
    let older = kept.drain(..dropped);
    let mut buf = Buffer::new(anchor.content);
    for row in older {
        buf = replay_row(&buf, row.seq, &row.step)?;
    }
    let base_seq = floor_seq.unwrap_or(anchor.seq);
    let floor = floor_seq.map(|seq| Floor {
        seq,
        content: buf.content().to_string(),
    });

    let done_count = kept.partition_point(|row| row.seq <= position);
    let mut at_position = (done_count == 0).then(|| buf.content().to_string());
    let mut steps = Vec::with_capacity(kept.len());
    for (i, row) in kept.into_iter().enumerate() {
        let EditRow { seq, mut step } = row;
        step.cursors_before = clamp_cursors(buf.content(), step.cursors_before);
        buf = replay_row(&buf, seq, &step)?;
        step.cursors_after = clamp_cursors(buf.content(), step.cursors_after);
        steps.push(LineageStep { seq, step });
        if i + 1 == done_count {
            at_position = Some(buf.content().to_string());
        }
    }
    if at_position.as_deref() != Some(shown) {
        return Err(ReplayFault::Diverged);
    }
    let undone = steps.split_off(done_count);
    Ok(Replay {
        lineage: Lineage {
            base_seq,
            done: steps,
            undone,
        },
        loss: None,
        excess: Excess { floor, redo_cut },
    })
}

fn replay_row(buf: &Buffer, seq: Seq, step: &Step) -> Result<Buffer, ReplayFault> {
    reapply_verified(buf, &step.edits).map_err(|error| ReplayFault::Step { seq, error })
}

fn clamp_cursors(content: &str, cursors: Vec<Cursor>) -> Vec<Cursor> {
    let clamp = |offset: BufferOffset| BufferOffset(clamp_to_char_boundary(content, offset.get()));
    cursors
        .into_iter()
        .map(|cursor| Cursor {
            position: clamp(cursor.position),
            anchor: clamp(cursor.anchor),
            ..cursor
        })
        .collect()
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
