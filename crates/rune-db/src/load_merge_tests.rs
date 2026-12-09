#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::Path;
use std::time::SystemTime;

use rusqlite::{Connection, params};

use rune_core::buffer::AppliedEdit;
use rune_core::undo::Step;
use rune_vfs::{Mem, VfsTestExt};

use crate::confirmation::Confirmation;
use crate::history::HistoryLoss;
use crate::ids::{DocId, ObsId};
use crate::load::{LoadResult, load};
use crate::merge_state::{MergeOpenArgs, merge_open};
use crate::obs_origin::ObsOrigin;
use crate::observation;
use crate::retry;
use crate::test_support::{always_alive, always_dead, open};

const PATH: &str = "/doc.md";
const THEIRS: &str = "theirs text";

struct Interrupted {
    conn: Connection,
    vfs: Mem,
    doc_id: DocId,
    theirs_obs: ObsId,
}

fn interrupted_merge() -> Interrupted {
    let mut conn = open();
    let vfs = Mem::new();
    let path = Path::new(PATH);
    vfs.save_atomic(path, b"base").expect("seed disk");

    let session_a = crate::session::establish_session(&conn, SystemTime::now()).expect("session a");
    let doc_id = load(
        &mut conn,
        &vfs,
        session_a,
        &always_alive,
        path,
        SystemTime::now(),
    )
    .expect("session a load")
    .doc_id;
    let tx = conn.transaction().expect("tx");
    crate::journal::append_edit(
        &tx,
        session_a,
        SystemTime::now(),
        doc_id,
        &Step {
            edits: vec![AppliedEdit {
                start: 0,
                end: 0,
                deleted: String::new(),
                insert: "mine ".to_string(),
            }],
            ..Step::default()
        },
    )
    .expect("append_edit");
    tx.commit().expect("commit");

    let theirs_obs = retry::with_retry(&mut conn, |tx| {
        let hash = crate::blob::put_blob(tx, THEIRS.as_bytes())?;
        observation::record_observation(
            tx,
            doc_id,
            session_a,
            observation::ObservationMeta {
                blob_hash: &hash,
                seq: None,
                origin: ObsOrigin::Probe,
                confirmed: Confirmation::Confirmed,
            },
            &observation::StatFacts::default(),
            "t",
        )
    })
    .expect("theirs observation");
    merge_open(
        &mut conn,
        &always_alive,
        MergeOpenArgs {
            doc_id,
            session_id: session_a,
            base_obs: None,
            theirs_obs,
            marker_content: "mine base",
            blocks_json: "[3]",
        },
        SystemTime::now(),
    )
    .expect("merge_open");
    Interrupted {
        conn,
        vfs,
        doc_id,
        theirs_obs,
    }
}

impl Interrupted {
    fn restart(&mut self) -> LoadResult {
        let session_b =
            crate::session::establish_session(&self.conn, SystemTime::now()).expect("session b");
        load(
            &mut self.conn,
            &self.vfs,
            session_b,
            &always_dead,
            Path::new(PATH),
            SystemTime::now(),
        )
        .expect("a damaged merge blob must never fail the load")
    }

    fn theirs_hash(&self) -> String {
        self.conn
            .query_row(
                "SELECT blob_hash FROM observations WHERE id=?1",
                params![self.theirs_obs],
                |r| r.get(0),
            )
            .expect("theirs hash")
    }

    fn merge_states(&self) -> Vec<String> {
        let mut stmt = self
            .conn
            .prepare("SELECT state FROM merges WHERE doc_id=?1")
            .expect("prepare");
        stmt.query_map(params![self.doc_id], |r| r.get(0))
            .expect("query")
            .collect::<Result<Vec<String>, _>>()
            .expect("rows")
    }
}

#[test]
fn an_intact_merge_resumes_on_restart() {
    let mut world = interrupted_merge();

    let result = world.restart();

    assert_eq!(result.recovered.content, "mine base");
    let resumed = result.resumable_merge.expect("resumable");
    assert_eq!(resumed.theirs_text, THEIRS);
    assert_eq!(result.history_losses, Vec::new());
}

#[test]
fn a_damaged_theirs_blob_abandons_the_merge_but_recovers_the_buffer() {
    let garbled: &dyn Fn(&Connection, &str) = &|conn, hash| {
        conn.execute(
            "UPDATE blobs SET content=?2 WHERE hash=?1",
            params![hash, b"not zstd at all".to_vec()],
        )
        .expect("garble");
    };
    let swapped: &dyn Fn(&Connection, &str) = &|conn, hash| {
        let other = zstd::encode_all(&b"other"[..], 0).expect("encode");
        conn.execute(
            "UPDATE blobs SET content=?2 WHERE hash=?1",
            params![hash, other],
        )
        .expect("swap");
    };
    let missing: &dyn Fn(&Connection, &str) = &|conn, hash| {
        conn.execute("PRAGMA foreign_keys=OFF", []).expect("fk off");
        conn.execute("DELETE FROM blobs WHERE hash=?1", params![hash])
            .expect("repoint");
    };
    for (name, damage) in [
        ("not zstd", garbled),
        ("wrong content", swapped),
        ("missing row", missing),
    ] {
        let mut world = interrupted_merge();
        let hash = world.theirs_hash();
        damage(&world.conn, &hash);

        let result = world.restart();

        assert_eq!(result.recovered.content, "mine base", "{name}");
        assert!(result.resumable_merge.is_none(), "{name}");
        assert_eq!(
            result.history_losses,
            vec![HistoryLoss::MergeNotResumed],
            "{name}"
        );
        assert_eq!(
            world.merge_states(),
            vec!["abandoned".to_string()],
            "{name}"
        );
    }
}

#[test]
fn a_damaged_or_missing_theirs_observation_abandons_the_merge_but_recovers_the_buffer() {
    let garbled: &dyn Fn(&Connection, ObsId) = &|conn, obs| {
        conn.execute(
            "UPDATE observations SET confirmed=7 WHERE id=?1",
            params![obs],
        )
        .expect("garble");
    };
    let missing: &dyn Fn(&Connection, ObsId) = &|conn, obs| {
        conn.execute("PRAGMA foreign_keys=OFF", []).expect("fk off");
        conn.execute(
            "UPDATE merges SET theirs_obs=999999 WHERE theirs_obs=?1",
            params![obs],
        )
        .expect("repoint");
    };
    for (name, damage) in [("unreadable column", garbled), ("missing row", missing)] {
        let mut world = interrupted_merge();
        damage(&world.conn, world.theirs_obs);

        let result = world.restart();

        assert_eq!(result.recovered.content, "mine base", "{name}");
        assert!(result.resumable_merge.is_none(), "{name}");
        assert_eq!(
            result.history_losses,
            vec![HistoryLoss::MergeNotResumed],
            "{name}"
        );
        assert_eq!(
            world.merge_states(),
            vec!["abandoned".to_string()],
            "{name}"
        );
    }
}
