//! Recovery-anchor snapshots and `recover_document`'s forward replay. A
//! snapshot is a PURE recovery anchor: it exists only to bound how far
//! `recover_document` ever has to replay, never a source-of-truth taxonomy
//! (that lives in `observations`, WP4). Every snapshot's content flows
//! through `blob::put_blob` before it's ever discarded from the journal's
//! live window (`journal::append_edit`'s future-truncation deletes both
//! `events` and `snapshots` rows, but the blob a surviving snapshot still
//! points to is untouched).

use std::time::SystemTime;

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use rune_core::buffer::Buffer;
use rune_core::codec;
use rune_core::cursor::Cursor;
use rune_core::undo::reapply;

use crate::Error;
use crate::blob::{get_blob, put_blob};
use crate::ids::{DocId, Seq, SessionId};
use crate::journal::edits_in_range;
use crate::session::format_rfc3339_nanos;

/// Stores a recovery anchor for `doc_id` at journal position `seq`, tagged
/// with `session_id` — a snapshot anchors ONE session's own replay window;
/// two sessions editing the same `doc_id` keep entirely separate anchor
/// chains. `seq` should be the most recently returned seq from
/// `journal::append_edit` so `recover_document` can find this snapshot as
/// the closest anchor for any replay.
pub(crate) fn create_snapshot(
    tx: &Transaction<'_>,
    session_id: SessionId,
    now: SystemTime,
    doc_id: DocId,
    content: &str,
    seq: Seq,
) -> Result<i64, Error> {
    insert_snapshot(tx, session_id, now, doc_id, content, seq, None)
}

pub(crate) fn create_rebase_snapshot(
    tx: &Transaction<'_>,
    session_id: SessionId,
    now: SystemTime,
    doc_id: DocId,
    content: &str,
    seq: Seq,
) -> Result<i64, Error> {
    insert_snapshot(tx, session_id, now, doc_id, content, seq, Some(1))
}

fn insert_snapshot(
    tx: &Transaction<'_>,
    session_id: SessionId,
    now: SystemTime,
    doc_id: DocId,
    content: &str,
    seq: Seq,
    rebased: Option<i64>,
) -> Result<i64, Error> {
    let hash = put_blob(tx, &codec::encode(content))?;
    let at = format_rfc3339_nanos(now);
    tx.execute(
        "INSERT INTO snapshots(doc_id, session_id, blob_hash, seq, created_at, rebased) \
         VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
        params![doc_id, session_id, hash, seq, at, rebased],
    )?;
    Ok(tx.last_insert_rowid())
}

/// A document reconstructed from the journal: the replayed content and the
/// caret state the editing session last journaled alongside it. An empty
/// `cursors` means the journal holds no caret for this reconstruction — the
/// caller keeps whatever caret it already had.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recovered {
    pub content: String,
    pub cursors: Vec<Cursor>,
}

pub(crate) fn snapshot_content(conn: &Connection, hash: &str) -> Result<String, Error> {
    Ok(codec::decode(get_blob(conn, hash)?))
}

pub(crate) struct Anchor {
    pub(crate) seq: Seq,
    pub(crate) content: String,
}

impl Anchor {
    pub(crate) fn empty() -> Anchor {
        Anchor {
            seq: Seq(0),
            content: String::new(),
        }
    }
}

fn anchor_row(
    conn: &Connection,
    query: &str,
    params: &[&dyn rusqlite::ToSql],
) -> Result<Option<Anchor>, Error> {
    let row: Option<(Seq, String)> = conn
        .query_row(query, params, |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    row.map(|(seq, hash)| {
        Ok(Anchor {
            seq,
            content: snapshot_content(conn, &hash)?,
        })
    })
    .transpose()
}

/// The newest snapshot of `session_id` with `seq <= target`, tie-broken
/// `seq DESC, id DESC` — separate call sites (`writer.rs`'s periodic
/// snapshot, `sync.rs`, `inherit.rs`, `load_anchor.rs`) can each create a
/// snapshot anchored at the SAME seq with no edit landing in between, so
/// `id DESC` picks the freshest row at that seq, never an arbitrary tie.
pub(crate) fn newest_anchor_at(
    conn: &Connection,
    session_id: SessionId,
    doc_id: DocId,
    target: Seq,
) -> Result<Option<Anchor>, Error> {
    anchor_row(
        conn,
        "SELECT seq, blob_hash FROM snapshots \
         WHERE doc_id=?1 AND session_id=?2 AND seq <= ?3 \
         ORDER BY seq DESC, id DESC LIMIT 1",
        params![doc_id, session_id, target],
    )
}

pub(crate) fn newest_rebase_anchor_at(
    conn: &Connection,
    session_id: SessionId,
    doc_id: DocId,
    target: Seq,
) -> Result<Option<Anchor>, Error> {
    anchor_row(
        conn,
        "SELECT seq, blob_hash FROM snapshots \
         WHERE doc_id=?1 AND session_id=?2 AND seq <= ?3 AND rebased IS NOT NULL \
         ORDER BY seq DESC, id DESC LIMIT 1",
        params![doc_id, session_id, target],
    )
}

pub(crate) fn has_rebase_at(
    conn: &Connection,
    session_id: SessionId,
    doc_id: DocId,
    seq: Seq,
) -> Result<bool, Error> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM snapshots \
         WHERE doc_id=?1 AND session_id=?2 AND seq=?3 AND rebased IS NOT NULL)",
        params![doc_id, session_id, seq],
        |r| r.get(0),
    )
    .map_err(Error::from)
}

pub(crate) fn oldest_anchor(
    conn: &Connection,
    session_id: SessionId,
    doc_id: DocId,
) -> Result<Option<Anchor>, Error> {
    anchor_row(
        conn,
        "SELECT seq, blob_hash FROM snapshots WHERE doc_id=?1 AND session_id=?2 \
         ORDER BY seq ASC, id ASC LIMIT 1",
        params![doc_id, session_id],
    )
}

// `None` only when snapshots exist but all of them lie above `target`: the rows
// below the oldest snapshot are then anchored by nothing, and recovery never
// reads them.
pub(crate) fn anchor_at(
    conn: &Connection,
    session_id: SessionId,
    doc_id: DocId,
    target: Seq,
) -> Result<Option<Anchor>, Error> {
    if let Some(anchor) = newest_anchor_at(conn, session_id, doc_id, target)? {
        return Ok(Some(anchor));
    }
    Ok(oldest_anchor(conn, session_id, doc_id)?
        .is_none()
        .then(Anchor::empty))
}

struct ReplayStart {
    target: Seq,
    anchor: Anchor,
    stranded: bool,
}

/// Where `session_id`'s replay of `doc_id` starts. A session with no
/// snapshot at all starts from the empty document. An undo position lying
/// below every snapshot cannot be replayed to — nothing anchors it — and
/// replaying from "" instead would reconstruct a wrong, truncated text, so
/// the replay goes to the head: the most text the journal can vouch for.
/// `stranded` reports that fallback so the owner of the position can
/// repair it before the next append truncates everything past it.
fn replay_start(
    conn: &Connection,
    session_id: SessionId,
    doc_id: DocId,
) -> Result<ReplayStart, Error> {
    let current_seq: Option<Seq> = conn
        .query_row(
            "SELECT current_seq FROM session_documents WHERE session_id=?1 AND doc_id=?2",
            params![session_id, doc_id],
            |r| r.get::<_, Option<Seq>>(0),
        )
        .optional()?
        .flatten();
    let target = current_seq.unwrap_or(Seq(i64::MAX));
    if let Some(anchor) = newest_anchor_at(conn, session_id, doc_id, target)? {
        return Ok(ReplayStart {
            target,
            anchor,
            stranded: false,
        });
    }
    let head = Seq(i64::MAX);
    Ok(match newest_anchor_at(conn, session_id, doc_id, head)? {
        Some(anchor) => ReplayStart {
            target: head,
            anchor,
            stranded: true,
        },
        None => ReplayStart {
            target,
            anchor: Anchor::empty(),
            stranded: false,
        },
    })
}

/// Moves a stranded undo position (see [`replay_start`]) to the journal
/// head, so what [`recover_document`] reconstructs is also what the next
/// append extends. Deletes nothing. Returns whether a repair was needed.
pub(crate) fn repair_stranded_position(
    tx: &Transaction<'_>,
    session_id: SessionId,
    doc_id: DocId,
) -> Result<bool, Error> {
    if !replay_start(tx, session_id, doc_id)?.stranded {
        return Ok(false);
    }
    let head: Seq = tx.query_row(
        "SELECT MAX(seq) FROM ( \
            SELECT seq FROM events WHERE doc_id=?1 AND session_id=?2 \
            UNION ALL \
            SELECT seq FROM snapshots WHERE doc_id=?1 AND session_id=?2)",
        params![doc_id, session_id],
        |r| r.get(0),
    )?;
    crate::journal::move_undo_pos(tx, session_id, doc_id, head)?;
    Ok(true)
}

/// Reconstructs `doc_id`'s content AS SEEN BY `session_id`:
///
/// 1. Read `session_id`'s own current undo position from
///    `session_documents` (no row, or NULL, means "at head" → use
///    `i64::MAX`), and the anchor [`replay_start`] picks for it.
/// 2. Gather `session_id`'s own edit batches with `seq` in
///    `(anchor_seq, target]`.
/// 3. Forward-replay those batches onto the anchor content, one row at a
///    time, using `rune_core::undo::reapply`'s edit-application semantics
///    (ascending by `start` within a row, against a running buffer) —
///    replay surfaces an out-of-range edit as corruption instead of
///    silently clamping or skipping it. Every row here was produced by
///    this crate's own `append_edit`, so a replay failure means a
///    genuinely corrupt/inconsistent journal, which must be surfaced
///    rather than silently reconstructing wrong content.
///
/// Takes `&Connection` rather than `&Transaction` — this is a pure read, so
/// `rusqlite`'s `Transaction: Deref<Target=Connection>` lets writer-thread
/// callers (inside `retry::with_retry`'s `&Transaction`) and read-only
/// callers (`reader.rs`, a plain `&Connection`) share this ONE
/// implementation instead of two copies of the same query sequence.
pub fn recover_document(
    conn: &Connection,
    session_id: SessionId,
    doc_id: DocId,
) -> Result<Recovered, Error> {
    let ReplayStart { target, anchor, .. } = replay_start(conn, session_id, doc_id)?;
    replay_onto(conn, session_id, doc_id, anchor, target)
}

pub(crate) fn replay_onto(
    conn: &Connection,
    session_id: SessionId,
    doc_id: DocId,
    anchor: Anchor,
    target: Seq,
) -> Result<Recovered, Error> {
    let rows = edits_in_range(conn, session_id, doc_id, anchor.seq, target)?;

    let mut buf = Buffer::new(anchor.content);
    let mut cursors = Vec::new();
    for row in rows {
        let seq = row.seq;
        buf = reapply(&buf, &row.step.edits).map_err(|e| {
            Error::ReplayFailed(Box::new(crate::error::ReplayFailure {
                doc_id,
                session_id,
                seq,
                source: e,
            }))
        })?;
        cursors = row.step.cursors_after;
    }
    Ok(Recovered {
        content: buf.content().to_string(),
        cursors,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
#[path = "snapshot_tests.rs"]
mod tests;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
#[path = "snapshot_caret_tests.rs"]
mod caret_tests;
