#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::*;
use crate::test_support::open;
use rune_vfs::{Mem, VfsTestExt};

fn publish(vfs: &Mem, path: &Path, bytes: &[u8]) {
    let temp = vfs.write_durable(path, bytes).expect("write_durable");
    vfs.rename_excl(&temp, path).expect("publish");
}

fn always_alive(_pid: i64, _started_at: &str) -> bool {
    true
}

/// TOCTOU pin: `load_from_read` adopts whatever bytes the caller's own
/// taken read carries, never a second, independent read of the same path —
/// the CAS baseline and the returned content both trace to the SAME
/// sighting even when disk has moved on since that sighting was taken.
#[test]
fn load_from_read_adopts_the_taken_bytes_never_a_fresh_disk_read() {
    let mut conn = open();
    let vfs = Mem::new();
    let path = Path::new("/doc.md");
    publish(&vfs, path, b"taken bytes");

    let session_id = crate::session::establish_session(&conn, SystemTime::now()).expect("session");
    let read = bracket::bracketed_read(&vfs, path).expect("bracketed_read");

    // Disk moves on AFTER the read was taken but BEFORE `load_from_read`
    // ever runs — a real TOCTOU window.
    vfs.save_atomic(path, b"current disk content, never adopted")
        .expect("external rewrite after the read was taken");

    let result = load_from_read(
        &mut conn,
        &vfs,
        session_id,
        &always_alive,
        path,
        read,
        SystemTime::now(),
    )
    .expect("load_from_read");

    assert_eq!(
        result.disk_content, "taken bytes",
        "the buffer must be exactly the taken read's bytes, never a fresh disk read"
    );
    let saved_obs = retry::with_retry(&mut conn, |tx| {
        observation::saved_obs_for(tx, session_id, result.doc_id)
    })
    .expect("saved_obs_for")
    .expect("first load must adopt a baseline");
    assert_eq!(
        saved_obs.blob_hash.as_str(),
        observation::hash_bytes(b"taken bytes"),
        "the CAS baseline must be the taken read's own hash, never the current disk hash"
    );
}

/// `load_from_read` with an unconfirmed taken read records the resulting
/// observation as unconfirmed — mirroring `bracket.rs`'s own churn tests
/// (`an_unstable_bracket_reports_unconfirmed`), now exercised through the
/// full [`load_from_read`] entry point rather than the bracket alone.
#[test]
fn load_from_read_with_an_unconfirmed_read_records_an_unconfirmed_observation() {
    let mut conn = open();
    let vfs = Mem::new();
    let path = Path::new("/doc.md");
    publish(&vfs, path, b"churning content");
    vfs.set_churning(path, true);

    let read = bracket::bracketed_read(&vfs, path).expect("bracketed_read");
    assert!(
        !read.confirmed,
        "the churning vfs must yield an unstable bracket"
    );

    let session_id = crate::session::establish_session(&conn, SystemTime::now()).expect("session");
    let result = load_from_read(
        &mut conn,
        &vfs,
        session_id,
        &always_alive,
        path,
        read,
        SystemTime::now(),
    )
    .expect("load_from_read");

    let recorded_confirmed: Option<bool> = conn
        .query_row(
            "SELECT confirmed FROM observations WHERE doc_id=?1 ORDER BY id DESC LIMIT 1",
            params![result.doc_id],
            |r| r.get(0),
        )
        .expect("read back the recorded observation");
    assert_eq!(
        recorded_confirmed,
        Some(false),
        "an unconfirmed taken read must record an unconfirmed observation"
    );
}
