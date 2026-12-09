//! Untitled-draft lifecycle: minting a fresh scratch `documents` row,
//! sweeping empty leftover ones, listing genuinely recoverable ones from a
//! prior session, and reconstructing one's content across a session
//! boundary — the untitled-document counterpart to `load.rs`'s
//! disk-backed cross-session inheritance: an untitled document has no
//! backing file to fall back to at all, so `Load`'s own "seed the anchor
//! from raw disk" escape hatch does not exist here.

use std::time::SystemTime;

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::Error;
use crate::doc_kind::DocKind;
use crate::history::{HistoryLoss, Lineage, read_lineage};
use crate::ids::{DocId, SessionId};
use crate::inherit::{is_session_alive, most_recent_session_for_doc};
use crate::journal_append::claim_document;
use crate::retry;
use crate::session::format_rfc3339_nanos;
use crate::snapshot::Recovered;
use crate::succession::{Takeover, take_over_lineage};

pub fn is_blank(content: &str) -> bool {
    content.trim().is_empty()
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScratchRecovery {
    pub recovered: Recovered,
    pub history: Option<Lineage>,
    pub history_losses: Vec<HistoryLoss>,
    pub word_wrap: crate::StoredWrap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForgetOutcome {
    Forgotten,
    ClaimedByLiveSession,
    NotScratch,
}

/// Mints a brand-new unbound scratch `documents` row. `intended_path` is
/// `Some` when this scratch names a launch positional that does not exist
/// on disk yet — recorded so a LATER launch of the same path (this session
/// having died before ever materializing) can find its way back to this
/// exact row instead of starting over from an empty buffer — and `None` for
/// the plain bare-launch/quit-guard shape. `intended_path`'s value plays no
/// role in `path=''`'s own scratch-vs-bound meaning anywhere else in this
/// crate: every existing scratch predicate (`recoverable_scratch`,
/// `gc_empty_scratch`'s candidate filter, the evicted-bound-row guard) reads
/// `path`/`inode`, never this column.
pub fn create_scratch_with_intent(
    conn: &mut Connection,
    session_id: SessionId,
    now: SystemTime,
    intended_path: Option<&str>,
) -> Result<DocId, Error> {
    let at = format_rfc3339_nanos(now);
    retry::with_retry(conn, |tx| {
        tx.execute(
            "INSERT INTO documents(path, kind, intended_path, created_at, last_seen_at) VALUES('',?1,?2,?3,?3)",
            params![DocKind::Scratch.as_str(), intended_path, at],
        )?;
        let doc_id = DocId(tx.last_insert_rowid());
        tx.execute(
            "INSERT INTO session_documents(session_id, doc_id) VALUES(?1,?2)",
            params![session_id, doc_id],
        )?;
        Ok(doc_id)
    })
}

/// Lists scratch rows (`path=''`, never bound, `inode IS NULL` — the same
/// evicted-bound-row exclusion [`recoverable_scratch`] uses) recorded as
/// INTENDING `intended_path`, newest first, restricted to rows that
/// actually carry history the way [`recoverable_scratch`] is — a scratch
/// row nobody ever typed into has nothing worth adopting.
///
/// This alone does not decide adoption: the caller still runs each
/// candidate through [`reconstruct_scratch`], which is what actually
/// enforces "a live session's draft is never stolen" (its own
/// [`crate::inherit::is_session_alive`] check) — this only narrows the
/// candidate set by name.
pub fn find_named_scratch(conn: &Connection, intended_path: &str) -> Result<Vec<i64>, Error> {
    let mut stmt = conn.prepare(
        "SELECT id FROM documents \
         WHERE path='' AND inode IS NULL AND intended_path=?1 \
           AND (id IN (SELECT DISTINCT doc_id FROM events) \
             OR id IN (SELECT DISTINCT doc_id FROM snapshots)) \
         ORDER BY id DESC",
    )?;
    let ids = stmt
        .query_map(params![intended_path], |r| r.get(0))?
        .collect::<Result<Vec<i64>, _>>()?;
    Ok(ids)
}

fn has_live_claimant(
    tx: &Transaction<'_>,
    liveness_check: &dyn Fn(i64, &str) -> bool,
    doc_id: DocId,
    except: Option<SessionId>,
) -> Result<bool, Error> {
    let claimants: Vec<SessionId> = {
        let mut stmt = tx.prepare(
            "SELECT DISTINCT session_id FROM session_documents \
             WHERE doc_id=?1 AND session_id IS NOT ?2",
        )?;
        stmt.query_map(params![doc_id, except], |r| {
            r.get::<_, i64>(0).map(SessionId)
        })?
        .collect::<Result<Vec<SessionId>, _>>()?
    };
    for claimant in claimants {
        if is_session_alive(tx, liveness_check, claimant)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn gc_empty_scratch(
    conn: &mut Connection,
    keep_id: i64,
    liveness_check: &dyn Fn(i64, &str) -> bool,
) -> Result<i64, Error> {
    retry::with_retry(conn, |tx| {
        let candidates: Vec<i64> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM documents \
                 WHERE path='' AND inode IS NULL AND id!=?1 \
                   AND id NOT IN (SELECT DISTINCT doc_id FROM events) \
                   AND id NOT IN (SELECT DISTINCT doc_id FROM snapshots) \
                   AND id NOT IN (SELECT DISTINCT doc_id FROM observations) \
                   AND id NOT IN (SELECT DISTINCT doc_id FROM merges)",
            )?;
            stmt.query_map(params![keep_id], |r| r.get(0))?
                .collect::<Result<Vec<i64>, _>>()?
        };

        let mut deleted = 0i64;
        for doc_id in candidates {
            if has_live_claimant(tx, liveness_check, DocId(doc_id), None)? {
                continue;
            }

            let rows = tx.execute("DELETE FROM documents WHERE id=?1", params![doc_id])?;
            deleted += i64::try_from(rows).unwrap_or(i64::MAX);
        }
        Ok(deleted)
    })
}

pub fn forget_scratch(
    conn: &mut Connection,
    own_session: SessionId,
    doc_id: DocId,
    liveness_check: &dyn Fn(i64, &str) -> bool,
) -> Result<ForgetOutcome, Error> {
    retry::with_retry(conn, |tx| {
        match kept_from_forgetting(tx, liveness_check, own_session, doc_id)? {
            Some(Kept::NotScratch) => return Ok(ForgetOutcome::NotScratch),
            Some(Kept::ClaimedByLiveSession) => return Ok(ForgetOutcome::ClaimedByLiveSession),
            None => {}
        }
        tx.execute("DELETE FROM documents WHERE id=?1", params![doc_id])?;
        Ok(ForgetOutcome::Forgotten)
    })
}

pub(crate) enum PublishedRow {
    Settled,
    ClaimedByLiveSession,
    Differs,
}

pub(crate) enum OnDisk<'a> {
    StillPublished(&'a str),
    ChangedSince,
}

pub(crate) struct Published<'a> {
    pub(crate) row: DocId,
    pub(crate) on_disk: OnDisk<'a>,
}

pub(crate) fn forget_published(
    conn: &mut Connection,
    liveness_check: &dyn Fn(i64, &str) -> bool,
    own_session: SessionId,
    published: &Published<'_>,
) -> Result<PublishedRow, Error> {
    let doc_id = published.row;
    retry::with_retry(conn, |tx| {
        match kept_from_forgetting(tx, liveness_check, own_session, doc_id)? {
            Some(Kept::ClaimedByLiveSession) => return Ok(PublishedRow::ClaimedByLiveSession),
            Some(Kept::NotScratch) => return Ok(PublishedRow::Settled),
            None => {}
        }
        let Some(last_writer) = most_recent_session_for_doc(tx, doc_id)? else {
            return Ok(PublishedRow::Settled);
        };
        let OnDisk::StillPublished(hash) = published.on_disk else {
            return Ok(PublishedRow::Differs);
        };
        let recovered = crate::snapshot::recover_document(tx, last_writer, doc_id)?;
        let row_hash =
            crate::observation::hash_bytes(&rune_core::codec::encode(&recovered.content));
        if row_hash != hash {
            return Ok(PublishedRow::Differs);
        }
        tx.execute("DELETE FROM documents WHERE id=?1", params![doc_id])?;
        Ok(PublishedRow::Settled)
    })
}

enum Kept {
    NotScratch,
    ClaimedByLiveSession,
}

fn kept_from_forgetting(
    tx: &Transaction<'_>,
    liveness_check: &dyn Fn(i64, &str) -> bool,
    own_session: SessionId,
    doc_id: DocId,
) -> Result<Option<Kept>, Error> {
    let scratch_row: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM documents WHERE id=?1 AND path='' AND inode IS NULL",
            params![doc_id],
            |r| r.get(0),
        )
        .optional()?;
    if scratch_row.is_none() {
        return Ok(Some(Kept::NotScratch));
    }
    if has_live_claimant(tx, liveness_check, doc_id, Some(own_session))? {
        return Ok(Some(Kept::ClaimedByLiveSession));
    }
    Ok(None)
}

/// Lists genuine untitled scratch rows carrying history (events or
/// snapshots) from a prior session — unsaved work the user can recover on
/// the next launch — excluding `exclude_id`. Newest first.
///
/// The `inode IS NULL` filter is load-bearing: `rebind.rs`/`document.rs`
/// also blank `path` on eviction, and those orphaned BOUND rows keep a real
/// inode — without this filter they would surface as fake untitled tabs
/// holding real-file content.
pub fn recoverable_scratch(conn: &Connection, exclude_id: i64) -> Result<Vec<i64>, Error> {
    let mut stmt = conn.prepare(
        "SELECT id FROM documents \
         WHERE path='' AND id!=?1 AND inode IS NULL \
           AND (id IN (SELECT DISTINCT doc_id FROM events) \
             OR id IN (SELECT DISTINCT doc_id FROM snapshots)) \
         ORDER BY id DESC",
    )?;
    let ids = stmt
        .query_map(params![exclude_id], |r| r.get(0))?
        .collect::<Result<Vec<i64>, _>>()?;
    Ok(ids)
}

pub fn reconstruct_scratch(
    conn: &mut Connection,
    liveness_check: &dyn Fn(i64, &str) -> bool,
    session_id: SessionId,
    doc_id: DocId,
    now: SystemTime,
) -> Result<Option<ScratchRecovery>, Error> {
    let other_session_id = retry::with_retry(conn, |tx| most_recent_session_for_doc(tx, doc_id))?;
    let Some(other_session_id) = other_session_id else {
        return Ok(None);
    };
    let alive = retry::with_retry(conn, |tx| {
        is_session_alive(tx, liveness_check, other_session_id)
    })?;
    if alive {
        return Ok(None);
    }
    retry::with_retry(conn, |tx| {
        let still_candidate = most_recent_session_for_doc(tx, doc_id)?;
        if still_candidate != Some(other_session_id) {
            return Ok(None);
        }
        if has_live_claimant(tx, liveness_check, doc_id, Some(session_id))? {
            return Ok(None);
        }
        let recovered = crate::snapshot::recover_document(tx, other_session_id, doc_id)?;
        let takeover = take_over_lineage(
            tx,
            other_session_id,
            session_id,
            doc_id,
            &recovered.content,
            now,
        )?;
        claim_document(tx, session_id, doc_id)?;
        let (history, history_losses) = match takeover {
            Takeover::Damaged(loss) => (None, vec![loss]),
            Takeover::Whole | Takeover::Trimmed => {
                let (lineage, loss) =
                    read_lineage(tx, session_id, doc_id, &recovered.content, now)?;
                let truncated =
                    matches!(takeover, Takeover::Trimmed).then_some(HistoryLoss::Truncated);
                (Some(lineage), truncated.into_iter().chain(loss).collect())
            }
        };
        let word_wrap = crate::word_wrap::get(tx, doc_id)?;
        Ok(Some(ScratchRecovery {
            recovered,
            history,
            history_losses,
            word_wrap,
        }))
    })
}

#[cfg(test)]
#[path = "scratch_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "scratch_gc_tests.rs"]
mod gc_tests;

#[cfg(test)]
#[path = "scratch_named_tests.rs"]
mod named_tests;

#[cfg(test)]
#[path = "scratch_forget_tests.rs"]
mod forget_tests;

#[cfg(test)]
#[path = "scratch_claim_tests.rs"]
mod claim_tests;
