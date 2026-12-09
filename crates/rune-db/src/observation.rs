//! Observations — every recorded disk sighting for a document, by any
//! origin, following the "Three facts, three derivations" model this
//! crate's `sync`/`probe`/`materialize`/`adopt` modules all build on: Ours
//! (journal reconstruction), Theirs (the newest observation, ANY session),
//! Ancestor (`ancestor_at`, THIS session's own agreement history), and
//! `saved_obs` (the CAS expectation, moved only by the four Adoption
//! Contract verbs — `materialize::commit_save`, `adopt::adopt_equal`,
//! `adopt::resolve_adopt`, `adopt::resolve_abandon`).
//!
//! `stat_identity`/`crate::bracket::observe_disk` are the ONE place
//! `vfs.stat` results turn into `Option`-shaped identity facts (D12/D13 —
//! NULL, never a literal 0, when the stat failed or exposed no usable
//! identity). A single successfully-returned read is evidence, never truth
//! (`bracket.rs`'s own module doc) — only a confirmed
//! observation may short-circuit a probe, serve as a merge Theirs, or
//! become a CAS baseline; an unconfirmed or unclassified
//! observation decides nothing, though its blob is kept exactly like any
//! other (blob retention is sacred).

use std::path::Path;

use rusqlite::{OptionalExtension, Row, Transaction, params};

use rune_vfs::Vfs;

use crate::Error;
use crate::confirmation::Confirmation;
use crate::ids::{BlobHash, DocId, ObsId, SessionId};
use crate::obs_origin::ObsOrigin;

/// One recorded sighting of a document's disk state. `inode`/`device`/
/// `nlink` are `Option` (D13): a stat failure or unusable identity is a
/// genuine absence, never a literal `0` sharing the column with a real
/// value.
#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub id: ObsId,
    pub doc_id: DocId,
    /// WHO recorded this sighting (v10) — required so `ancestor_at`'s
    /// eligibility filter can be scoped to "my own prior agreement";
    /// `newest_observation` ("theirs") deliberately stays unscoped.
    pub session_id: SessionId,
    pub blob_hash: BlobHash,
    /// The journal position this sighting correlates to; `None` means
    /// uncorrelated (never ancestor-eligible) — a bare sighting.
    pub seq: Option<i64>,
    pub size: Option<i64>,
    pub mtime: Option<String>,
    pub inode: Option<i64>,
    pub device: Option<i64>,
    pub nlink: Option<i64>,
    pub origin: ObsOrigin,
    /// The version DAG's first lineage edge, pointing at the prior row this
    /// one succeeds: for an adoption (`materialize::commit_save`,
    /// `adopt::adopt_equal`/`resolve_adopt`), the `saved_obs` baseline the
    /// adoption replaced; for a CONFIRMED fresh disk sighting
    /// (`observe_from_stat_tx`) whose hash
    /// differs from what was newest a moment before, that prior newest row.
    /// `None` for a legacy/root row, or a sighting that matched the hash
    /// already newest (nothing to chain to).
    pub parent_a: Option<ObsId>,
    /// The version DAG's second lineage edge — the disk-side observation a
    /// two-parent join reconciled against: `adopt::resolve_adopt`'s own
    /// `obs` argument (theirs, being resolved), or `materialize`'s swap-race
    /// capture when a save's publish raced a concurrent external write.
    /// `None` for every one-parent row.
    pub parent_b: Option<ObsId>,
    pub at: String,
    pub confirmed: Confirmation,
}

impl Observation {
    /// This observation's own stat facts, repackaged as [`StatFacts`] — for
    /// copy-forward callers (`adopt::adopt_equal`/`resolve_adopt`) that
    /// re-record a PRIOR observation's identity under a new adoption.
    pub fn stat(&self) -> StatFacts {
        StatFacts {
            size: self.size,
            mtime: self.mtime.clone(),
            inode: self.inode,
            device: self.device,
            nlink: self.nlink,
        }
    }
}

/// The lowercase hex SHA-256 of `data` — the same hash space
/// `blobs.hash`/`observations.blob_hash` both live in.
pub fn hash_bytes(data: &[u8]) -> String {
    crate::blob::hex_sha256(data)
}

macro_rules! obs_columns {
    () => {
        "id, doc_id, session_id, blob_hash, seq, size, mtime, inode, device, nlink, origin, parent_a, parent_b, at, confirmed"
    };
}

const SELECT_ANCESTOR_AT: &str = concat!(
    "SELECT ",
    obs_columns!(),
    " FROM observations \
     WHERE doc_id=?1 AND session_id=?2 AND origin IN (?5, ?6, ?7) \
       AND seq IS NOT NULL AND seq <= ?3 AND (?4 IS NULL OR id != ?4 OR seq < ?3 OR origin = ?8) \
     ORDER BY seq DESC, id DESC LIMIT 1"
);

const SELECT_LOAD_KEPT_BUFFER_OVER: &str = "SELECT EXISTS(SELECT 1 FROM observations \
     WHERE doc_id=?1 AND session_id=?2 AND origin=?5 AND seq IS NULL \
       AND blob_hash=?3 AND id > ?4)";

const SELECT_OBSERVATION_BY_ID: &str =
    concat!("SELECT ", obs_columns!(), " FROM observations WHERE id=?1");

const SELECT_NEWEST_OBSERVATION: &str = concat!(
    "SELECT ",
    obs_columns!(),
    " FROM observations WHERE doc_id=?1 ORDER BY id DESC LIMIT 1"
);

fn scan_observation(row: &Row<'_>) -> rusqlite::Result<Observation> {
    Ok(Observation {
        id: row.get(0)?,
        doc_id: row.get(1)?,
        session_id: row.get(2)?,
        blob_hash: row.get(3)?,
        seq: row.get(4)?,
        size: row.get(5)?,
        mtime: row.get(6)?,
        inode: row.get(7)?,
        device: row.get(8)?,
        nlink: row.get(9)?,
        origin: row.get(10)?,
        parent_a: row.get(11)?,
        parent_b: row.get(12)?,
        at: row.get(13)?,
        confirmed: row.get(14)?,
    })
}

/// The stat facts a single `vfs.stat` call exposes about a path — bundled
/// (rather than threaded as five separate parameters) so every function
/// downstream of a stat call stays under clippy's argument-count lint
/// without resorting to `#[allow(clippy::too_many_arguments)]` (repo rule:
/// no such allow outside test code). `None` identity fields mean the stat
/// failed or exposed no usable identity, never a literal `0` (D12/D13).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatFacts {
    pub size: Option<i64>,
    pub mtime: Option<String>,
    pub inode: Option<i64>,
    pub device: Option<i64>,
    pub nlink: Option<i64>,
}

/// Stats `path` through `vfs` and returns the resulting [`StatFacts`]. Pure —
/// no DB access, so callers control exactly when this (disk I/O) runs
/// relative to any open transaction.
pub(crate) fn stat_identity(vfs: &dyn Vfs, path: &Path) -> StatFacts {
    crate::bracket::stat_facts_from(vfs.stat(path).ok())
}

/// The non-stat facts describing what an observation records — bundled with
/// [`StatFacts`] for the same argument-count reason.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ObservationMeta<'a> {
    pub blob_hash: &'a str,
    /// The journal position this sighting correlates to; `None` means
    /// uncorrelated (never ancestor-eligible).
    pub seq: Option<i64>,
    pub origin: ObsOrigin,
    pub confirmed: Confirmation,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ParentEdges {
    pub a: Option<ObsId>,
    pub b: Option<ObsId>,
}

/// Inserts a new `observations` row with no lineage edge. Pure SQLite — the
/// caller has already done any disk I/O and blob storage this observation
/// reports on. Every caller that DOES know a predecessor to record instead
/// goes through [`insert_observation_row`] directly.
pub fn record_observation(
    tx: &Transaction<'_>,
    doc_id: DocId,
    session_id: SessionId,
    meta: ObservationMeta<'_>,
    stat: &StatFacts,
    at: &str,
) -> Result<ObsId, Error> {
    insert_observation_row(
        tx,
        doc_id,
        session_id,
        meta,
        stat,
        at,
        ParentEdges::default(),
    )
}

/// The one INSERT every observation row goes through, `parent_a`/`parent_b`
/// included — shared by [`record_observation`] (no edge),
/// [`observe_from_stat_tx`] (the confirmed-sighting edge), and
/// `adopt::record_adoption_tx` (the adoption edges), so the row shape can
/// never drift between the three.
pub(crate) fn insert_observation_row(
    tx: &Transaction<'_>,
    doc_id: DocId,
    session_id: SessionId,
    meta: ObservationMeta<'_>,
    stat: &StatFacts,
    at: &str,
    parents: ParentEdges,
) -> Result<ObsId, Error> {
    tx.execute(
        "INSERT INTO observations(doc_id, session_id, blob_hash, seq, size, mtime, inode, device, nlink, origin, parent_a, parent_b, at, confirmed) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
        params![
            doc_id,
            session_id,
            meta.blob_hash,
            meta.seq,
            stat.size,
            stat.mtime,
            stat.inode,
            stat.device,
            stat.nlink,
            meta.origin,
            parents.a,
            parents.b,
            at,
            meta.confirmed
        ],
    )?;
    crate::ids::obs_id_from_rowid(tx.last_insert_rowid())
}

/// The lineage edge a CONFIRMED fresh sighting records: the doc's own prior
/// newest observation, but only when `new_hash` actually differs from it —
/// a re-confirmation of the same content chains to nothing new. Unconfirmed
/// sightings never chain at all: a read that
/// isn't trusted as a stable fact earns no lineage claim either.
fn confirmed_sighting_parent(
    tx: &Transaction<'_>,
    doc_id: DocId,
    confirmed: Confirmation,
    new_hash: &str,
) -> Result<Option<ObsId>, Error> {
    if confirmed != Confirmation::Confirmed {
        return Ok(None);
    }
    Ok(newest_observation(tx, doc_id)?
        .filter(|prior| prior.blob_hash.as_str() != new_hash)
        .map(|prior| prior.id))
}

/// Bundles the disk-sourced payload with the correlation/origin facts that
/// travel together at every "hash it, then record it" call site
/// (`materialize::record_fresh`, `crate::bracket::observe_disk`) —
/// [`observe_from_stat_tx`] puts the blob AND inserts the referencing
/// observation row inside the SAME transaction, so a cross-process blob GC
/// sweep can never land in the gap between the two and starve the insert
/// ([rune-db 2]).
#[derive(Clone, Copy, Debug)]
pub struct ObserveInput<'a> {
    /// Disk-sourced bytes to store as a blob, never gated on UTF-8 validity.
    pub data: &'a [u8],
    /// The journal position this sighting correlates to; `None` means
    /// uncorrelated (never ancestor-eligible).
    pub seq: Option<i64>,
    pub origin: ObsOrigin,
    pub confirmed: Confirmation,
}

/// The tx-scoped body of [`observe_from_stat`]: puts `input.data` as a blob
/// and records the referencing observation, both against the CALLER's
/// already-open transaction. Exposed `pub(crate)` so a caller that needs
/// MORE than just this observation to commit atomically — `rename::
/// rename_replace`'s swap-capture-and-rebind, which must never let the
/// displaced-bytes observation commit without the document rebind that
/// follows it also committing ([rune-db 4]) — can fold this in alongside
/// its own statements instead of opening a second transaction.
pub(crate) fn observe_from_stat_tx(
    tx: &Transaction<'_>,
    session_id: SessionId,
    doc_id: DocId,
    stat: &StatFacts,
    at: &str,
    input: ObserveInput<'_>,
) -> Result<Observation, Error> {
    let hash = crate::blob::put_blob(tx, input.data)?;
    let parent_a = confirmed_sighting_parent(tx, doc_id, input.confirmed, &hash)?;
    let id = insert_observation_row(
        tx,
        doc_id,
        session_id,
        ObservationMeta {
            blob_hash: &hash,
            seq: input.seq,
            origin: input.origin,
            confirmed: input.confirmed,
        },
        stat,
        at,
        ParentEdges {
            a: parent_a,
            b: None,
        },
    )?;
    Ok(Observation {
        id,
        doc_id,
        session_id,
        blob_hash: BlobHash(hash),
        seq: input.seq,
        size: stat.size,
        mtime: stat.mtime.clone(),
        inode: stat.inode,
        device: stat.device,
        nlink: stat.nlink,
        origin: input.origin,
        parent_a,
        parent_b: None,
        at: at.to_string(),
        confirmed: input.confirmed,
    })
}

/// Reads one `observations` row by id. Errors (rather than `Ok(None)`) when
/// missing, since every caller expects `id` to be a real, already-recorded
/// row (a dangling `expect`/`obs` reference IS a bug worth surfacing). A
/// decision-input read — must run inside the deciding `BEGIN IMMEDIATE` tx
/// (plan decision 8), never on the read-only reader connection.
pub fn get_observation(tx: &Transaction<'_>, id: ObsId) -> Result<Observation, Error> {
    tx.query_row(SELECT_OBSERVATION_BY_ID, params![id], scan_observation)
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("observation {id}")))
}

/// `doc_id`'s newest recorded observation, by id, ANY origin, ANY session —
/// the "Theirs" derivation (module doc comment). Deliberately session-
/// UNSCOPED (B1): the ONE query in this module that stays that way.
/// Decision-input (plan decision 8).
pub fn newest_observation(
    tx: &Transaction<'_>,
    doc_id: DocId,
) -> Result<Option<Observation>, Error> {
    tx.query_row(SELECT_NEWEST_OBSERVATION, params![doc_id], scan_observation)
        .optional()
        .map_err(Error::from)
}

/// Derives the 3-way-merge ancestor for `doc_id` AT journal position `pos`,
/// AS SEEN BY `session_id`: the newest observation `session_id` itself
/// recorded, with `origin IN ('load','save','resolve')` and a correlated
/// `seq <= pos`. `exclude_obs`, when `Some`, names the caller's "theirs"
/// and is excluded from the candidates IFF it is a `load`/`save` row whose
/// correlated seq equals `pos` exactly — the self-reference guard that
/// stops a bare sighting from tautologically counting as its own
/// agreement. The guard deliberately does NOT reach `resolve` rows: a
/// resolve observation at exactly the current journal position is the
/// record of a completed reconciliation (a zero-conflict merge, a Discard,
/// or an all-both resolution journals nothing past it), which is precisely
/// the agreement point a 3-way comparison needs — legitimate as ancestor
/// even while it is also theirs. Narrower still, an OLDER correlation for
/// the same excluded id remains a legitimate ancestor at any origin.
/// Decision-input (plan decision 8).
pub fn ancestor_at(
    tx: &Transaction<'_>,
    doc_id: DocId,
    session_id: SessionId,
    pos: i64,
    exclude_obs: Option<ObsId>,
) -> Result<Option<Observation>, Error> {
    let [first, second, third] = ObsOrigin::ANCESTOR_ELIGIBLE;
    tx.query_row(
        SELECT_ANCESTOR_AT,
        params![
            doc_id,
            session_id,
            pos,
            exclude_obs,
            first,
            second,
            third,
            ObsOrigin::Resolve
        ],
        scan_observation,
    )
    .optional()
    .map_err(Error::from)
}

/// `doc_id`'s current CAS expectation AS SEEN BY `session_id`
/// (`session_documents.saved_obs`) — the observation `session_id` believes
/// reflects what is physically on disk right now. `None` means `session_id`
/// has never adopted anything for `doc_id` yet (even if a DIFFERENT session
/// has). Decision-input — the ONE consumer is `Materialize`'s CAS expect
/// (plan decision 8).
pub fn saved_obs_for(
    tx: &Transaction<'_>,
    session_id: SessionId,
    doc_id: DocId,
) -> Result<Option<Observation>, Error> {
    let obs_id: Option<ObsId> = tx
        .query_row(
            "SELECT saved_obs FROM session_documents WHERE session_id=?1 AND doc_id=?2",
            params![session_id, doc_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let Some(obs_id) = obs_id else {
        return Ok(None);
    };
    get_observation(tx, obs_id).map(Some)
}

/// Whether `session_id` already put `hash`'s disk text in front of the user
/// through a load that kept the buffer instead of adopting it: a bare
/// `load` sighting, newer than the saved baseline `after`.
pub(crate) fn load_kept_buffer_over(
    tx: &Transaction<'_>,
    session_id: SessionId,
    doc_id: DocId,
    hash: &str,
    after: ObsId,
) -> Result<bool, Error> {
    tx.query_row(
        SELECT_LOAD_KEPT_BUFFER_OVER,
        params![doc_id, session_id, hash, after, ObsOrigin::Load],
        |r| r.get(0),
    )
    .map_err(Error::from)
}

#[cfg(test)]
#[path = "observation_tests.rs"]
mod tests;
