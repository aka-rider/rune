//! The fixture the succession tests share: a store and an in-memory disk holding one document.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::time::SystemTime;

use rusqlite::{Connection, params};

use rune_core::buffer::AppliedEdit;
use rune_core::undo::EditKind;
use rune_vfs::{Mem, VfsTestExt};

use crate::ids::{DocId, Seq, SessionId};
use crate::journal::{append_edit, current_seq, move_undo_pos};
use crate::journal_append::EditBatch;
use crate::load::{LoadResult, load};
use crate::obs_origin::ObsOrigin;
use crate::test_support::open;
use crate::{adopt, confirmation::Confirmation, observation, retry};

const PATH: &str = "/doc.md";

pub(super) struct World {
    pub(super) conn: Connection,
    pub(super) vfs: Mem,
}

pub(super) fn alive(_pid: i64, _started_at: &str) -> bool {
    true
}

impl World {
    pub(super) fn new(disk: &str) -> World {
        let world = World {
            conn: open(),
            vfs: Mem::new(),
        };
        world
            .vfs
            .save_atomic(Path::new(PATH), disk.as_bytes())
            .expect("seed disk");
        world
    }

    pub(super) fn session(&self) -> SessionId {
        crate::session::establish_session(&self.conn, SystemTime::now()).expect("session")
    }

    pub(super) fn load(
        &mut self,
        session: SessionId,
        liveness: &dyn Fn(i64, &str) -> bool,
    ) -> LoadResult {
        load(
            &mut self.conn,
            &self.vfs,
            session,
            liveness,
            Path::new(PATH),
            SystemTime::now(),
        )
        .expect("load")
    }

    pub(super) fn type_at_start(&mut self, session: SessionId, doc: DocId, text: &str) -> Seq {
        let tx = self.conn.transaction().expect("tx");
        let seq = append_edit(
            &tx,
            session,
            SystemTime::now(),
            doc,
            EditBatch {
                edits: &[AppliedEdit {
                    start: 0,
                    end: 0,
                    deleted: String::new(),
                    insert: text.to_string(),
                }],
                cursors_before: &[],
                cursors_after: &[],
                kind: EditKind::Insert,
            },
        )
        .expect("append_edit");
        tx.commit().expect("commit");
        seq
    }

    pub(super) fn undo_to(&mut self, session: SessionId, doc: DocId, position: Seq) {
        let tx = self.conn.transaction().expect("tx");
        move_undo_pos(&tx, session, doc, position).expect("move_undo_pos");
        tx.commit().expect("commit");
    }

    pub(super) fn save(&mut self, session: SessionId, doc: DocId, content: &str) {
        self.vfs
            .save_atomic(Path::new(PATH), content.as_bytes())
            .expect("save");
        let seq = self.position(session, doc);
        let hash = retry::with_retry(&mut self.conn, |tx| {
            crate::blob::put_blob(tx, content.as_bytes())
        })
        .expect("put_blob");
        adopt::record_adoption(
            &mut self.conn,
            doc,
            session,
            observation::ObservationMeta {
                blob_hash: &hash,
                seq: Some(seq.0),
                origin: ObsOrigin::Save,
                confirmed: Confirmation::Confirmed,
            },
            &observation::StatFacts::default(),
            SystemTime::now(),
            None,
        )
        .expect("record_adoption");
    }

    pub(super) fn external_rewrite(&self, content: &str) {
        self.vfs
            .save_atomic(Path::new(PATH), content.as_bytes())
            .expect("rewrite");
    }

    pub(super) fn position(&mut self, session: SessionId, doc: DocId) -> Seq {
        retry::with_retry(&mut self.conn, |tx| current_seq(tx, session, doc)).expect("current_seq")
    }

    pub(super) fn events_of(&self, session: SessionId) -> i64 {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM events WHERE session_id=?1",
                params![session],
                |r| r.get(0),
            )
            .expect("count")
    }

    pub(super) fn snapshot(&mut self, session: SessionId, doc: DocId, content: &str, seq: Seq) {
        retry::with_retry(&mut self.conn, |tx| {
            crate::snapshot::create_snapshot(tx, session, SystemTime::now(), doc, content, seq)
                .map(drop)
        })
        .expect("create_snapshot");
    }
}

pub(super) fn done_seqs(result: &LoadResult) -> Vec<Seq> {
    result.history.done.iter().map(|s| s.seq).collect()
}
