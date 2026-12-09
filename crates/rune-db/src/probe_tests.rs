#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::*;
use crate::test_support::open;
use rune_core::undo::Step;
use rune_vfs::Mem;
use std::path::Path;

fn publish(vfs: &Mem, path: &Path, bytes: &[u8]) {
    let temp = vfs.write_durable(path, bytes).expect("write_durable");
    vfs.rename_excl(&temp, path).expect("publish");
}

#[test]
fn probe_on_untitled_document_is_a_pure_sync() {
    let mut conn = open();
    let vfs = Mem::new();
    let session_id = crate::session::establish_session(&conn, SystemTime::now()).expect("session");
    conn.execute(
        "INSERT INTO documents(path, created_at, last_seen_at) VALUES ('', 'x', 'x')",
        [],
    )
    .expect("seed doc");
    let doc_id = DocId(conn.last_insert_rowid());

    let state = probe(&mut conn, &vfs, session_id, doc_id, SystemTime::now()).expect("probe");
    assert_eq!(state.kind, SyncKind::Clean);
}

#[test]
fn probe_on_a_deleted_target_surfaces_not_found() {
    let mut conn = open();
    let vfs = Mem::new();
    let session_id = crate::session::establish_session(&conn, SystemTime::now()).expect("session");
    conn.execute(
        "INSERT INTO documents(path, created_at, last_seen_at) VALUES ('/gone.md', 'x', 'x')",
        [],
    )
    .expect("seed doc");
    let doc_id = DocId(conn.last_insert_rowid());

    let err =
        probe(&mut conn, &vfs, session_id, doc_id, SystemTime::now()).expect_err("must error");
    assert!(matches!(err, Error::NotFound(_)));
}

/// Plan Gotchas `[R2]`/WP2.S4: a second probe against a file whose stat
/// identity/size/mtime haven't moved since the first probe's own
/// observation must classify against that stored fact directly — no
/// re-read, no second `observations` row.
#[test]
fn probe_stat_short_circuit_skips_reading_and_inserting_when_unchanged() {
    let mut conn = open();
    let vfs = Mem::new();
    let session_id = crate::session::establish_session(&conn, SystemTime::now()).expect("session");
    let path = Path::new("/doc.md");
    publish(&vfs, path, b"hello");

    conn.execute(
        "INSERT INTO documents(path, created_at, last_seen_at) VALUES ('/doc.md', 'x', 'x')",
        [],
    )
    .expect("seed doc");
    let doc_id = DocId(conn.last_insert_rowid());

    let count = |conn: &Connection| -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM observations WHERE doc_id=?1",
            params![doc_id],
            |r| r.get(0),
        )
        .expect("count observations")
    };

    let first = probe(&mut conn, &vfs, session_id, doc_id, SystemTime::now()).expect("probe");
    assert_eq!(
        first.kind,
        SyncKind::Diverged,
        "no ancestor and ours (empty) != theirs (hello): a real divergence"
    );
    assert_eq!(
        count(&conn),
        1,
        "the first probe records exactly one observation"
    );

    let second =
        probe(&mut conn, &vfs, session_id, doc_id, SystemTime::now()).expect("probe again");
    assert_eq!(
        second.kind, first.kind,
        "an unchanged file must classify identically the second time"
    );
    assert_eq!(
        count(&conn),
        1,
        "an unchanged stat must short-circuit: no second observation inserted"
    );
}

/// The full completed-merge sequence: load, buffer edit, external disk
/// rewrite, a probe that sees the divergence, then `resolve_adopt`
/// against that disk observation at the current journal head (the
/// zero-conflict / Discard shape — no install edit follows). The next
/// probe finds the disk untouched, takes the stat short-circuit, and
/// reuses the resolve row as theirs: it must read the reconciliation
/// for what it is, never re-fabricate Diverged.
#[test]
fn probe_after_resolve_adopt_with_unchanged_disk_is_not_diverged() {
    let mut conn = open();
    let vfs = Mem::new();
    let session_id = crate::session::establish_session(&conn, SystemTime::now()).expect("session");
    let path = Path::new("/doc.md");
    publish(&vfs, path, b"one");

    let loaded = crate::load::load(
        &mut conn,
        &vfs,
        session_id,
        &|_, _| false,
        path,
        SystemTime::now(),
    )
    .expect("load");
    let doc_id = loaded.doc_id;

    {
        let tx = conn.transaction().expect("tx");
        crate::journal::append_edit(
            &tx,
            session_id,
            SystemTime::now(),
            doc_id,
            &Step {
                edits: vec![rune_core::buffer::AppliedEdit {
                    start: 0,
                    end: 3,
                    deleted: "one".to_string(),
                    insert: "merged".to_string(),
                }],
                ..Step::default()
            },
        )
        .expect("append_edit");
        tx.commit().expect("commit");
    }

    let temp = vfs.write_durable(path, b"two two").expect("write_durable");
    vfs.exchange(&temp, path).expect("exchange");
    let diverged = probe(&mut conn, &vfs, session_id, doc_id, SystemTime::now()).expect("probe");
    assert_eq!(diverged.kind, SyncKind::Diverged, "external rewrite lands");
    let disk_obs = diverged
        .theirs
        .as_ref()
        .and_then(|t| t.obs)
        .expect("disk observation");

    let head = retry::with_retry(&mut conn, |tx| {
        crate::journal::current_seq(tx, session_id, doc_id)
    })
    .expect("head seq");
    adopt::resolve_adopt(
        &mut conn,
        session_id,
        doc_id,
        disk_obs,
        Some(head.0),
        SystemTime::now(),
    )
    .expect("resolve_adopt");

    let after = probe(&mut conn, &vfs, session_id, doc_id, SystemTime::now()).expect("probe again");
    assert_eq!(
        after.kind,
        SyncKind::BufferAhead,
        "a reconciled buffer with untouched disk is an ordinary unsaved edit, never Diverged"
    );
}

/// Task WP-A(2i): a newest observation that is UNCONFIRMED (an empty
/// read caught mid-external-rewrite, say) must never satisfy the stat
/// short-circuit even when its stat facts happen to match the live
/// stat exactly — an unconfirmed fact decides nothing, including
/// "nothing changed". The probe must re-read for real.
#[test]
fn probe_stat_short_circuit_never_fires_on_an_unconfirmed_observation() {
    let mut conn = open();
    let vfs = Mem::new();
    let session_id = crate::session::establish_session(&conn, SystemTime::now()).expect("session");
    let path = Path::new("/doc.md");
    publish(&vfs, path, b"hello");

    conn.execute(
        "INSERT INTO documents(path, created_at, last_seen_at) VALUES ('/doc.md', 'x', 'x')",
        [],
    )
    .expect("seed doc");
    let doc_id = DocId(conn.last_insert_rowid());

    // Seed an UNCONFIRMED observation whose stat facts already match
    // the live file exactly — the only way the short-circuit could ever
    // fire on it.
    let stat = observation::stat_identity(&vfs, path);
    {
        let tx = conn.transaction().expect("tx");
        let hash = crate::blob::put_blob(&tx, b"hello").expect("seed blob");
        observation::record_observation(
            &tx,
            doc_id,
            session_id,
            observation::ObservationMeta {
                blob_hash: &hash,
                seq: None,
                origin: ObsOrigin::Probe,
                confirmed: Confirmation::Unconfirmed,
            },
            &stat,
            "t",
        )
        .expect("seed unconfirmed observation");
        tx.commit().expect("commit");
    }

    let count = |conn: &Connection| -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM observations WHERE doc_id=?1",
            params![doc_id],
            |r| r.get(0),
        )
        .expect("count observations")
    };
    assert_eq!(count(&conn), 1, "test setup: one unconfirmed observation");

    probe(&mut conn, &vfs, session_id, doc_id, SystemTime::now()).expect("probe");

    assert_eq!(
        count(&conn),
        2,
        "an unconfirmed newest observation must never short-circuit a real re-read"
    );
}

#[test]
fn probe_auto_adopts_when_disk_hash_equals_journal_head() {
    let mut conn = open();
    let vfs = Mem::new();
    let session_id = crate::session::establish_session(&conn, SystemTime::now()).expect("session");
    let path = Path::new("/doc.md");
    publish(&vfs, path, b"hello");

    conn.execute(
        "INSERT INTO documents(path, created_at, last_seen_at) VALUES ('/doc.md', 'x', 'x')",
        [],
    )
    .expect("seed doc");
    let doc_id = DocId(conn.last_insert_rowid());

    // Journal reconstruction at head must equal disk content ("hello")
    // for auto-adopt to trigger — journal an edit that produces it.
    {
        let tx = conn.transaction().expect("tx");
        crate::journal::append_edit(
            &tx,
            session_id,
            SystemTime::now(),
            doc_id,
            &Step {
                edits: vec![rune_core::buffer::AppliedEdit {
                    start: 0,
                    end: 0,
                    deleted: String::new(),
                    insert: "hello".to_string(),
                }],
                ..Step::default()
            },
        )
        .expect("append_edit");
        tx.commit().expect("commit");
    }

    let state = probe(&mut conn, &vfs, session_id, doc_id, SystemTime::now()).expect("probe");
    assert_eq!(state.kind, SyncKind::Clean);

    let saved_obs: Option<i64> = conn
        .query_row(
            "SELECT saved_obs FROM session_documents WHERE session_id=?1 AND doc_id=?2",
            params![session_id, doc_id],
            |r| r.get(0),
        )
        .expect("read saved_obs");
    assert!(
        saved_obs.is_some(),
        "clean probe with no prior baseline must auto-adopt"
    );

    let origin: String = conn
        .query_row(
            "SELECT origin FROM observations WHERE id=?1",
            params![saved_obs.unwrap()],
            |r| r.get(0),
        )
        .expect("read origin");
    assert_eq!(
        origin, "resolve",
        "auto-adopt must be a real, ancestor-eligible adoption"
    );
}

/// Task WP-C(4): assessed and confirmed intentional — `DiskAhead`
/// (clean buffer, disk moved) must NEVER auto-adopt the fresh sighting
/// as `saved_obs`, unlike `Clean`. Auto-adopting here would leave the
/// journal reconstruction at the OLD content while `saved_obs` (the
/// save CAS baseline) points at disk's NEW content — a plain save
/// straight after would then CAS-succeed and overwrite that newer
/// content with the buffer's stale bytes.
/// A `Clean` probe whose existing `saved_obs` baseline ALREADY matches
/// theirs (an unchanged document, re-probed) must never redundantly
/// re-adopt: `should_adopt` guards on the baseline's hash actually
/// DIFFERING from theirs, not matching it.
#[test]
fn probe_never_redundantly_readopts_an_already_matching_clean_baseline() {
    let mut conn = open();
    let vfs = Mem::new();
    let session_id = crate::session::establish_session(&conn, SystemTime::now()).expect("session");
    let path = Path::new("/doc.md");
    publish(&vfs, path, b"hello");

    let loaded = crate::load::load(
        &mut conn,
        &vfs,
        session_id,
        &|_, _| false,
        path,
        SystemTime::now(),
    )
    .expect("load");
    let doc_id = loaded.doc_id;

    let saved_obs_before: Option<i64> = conn
        .query_row(
            "SELECT saved_obs FROM session_documents WHERE session_id=?1 AND doc_id=?2",
            params![session_id, doc_id],
            |r| r.get(0),
        )
        .expect("read saved_obs before");
    assert!(
        saved_obs_before.is_some(),
        "test setup: load must adopt a baseline"
    );

    let count = |conn: &Connection| -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM observations WHERE doc_id=?1",
            params![doc_id],
            |r| r.get(0),
        )
        .expect("count observations")
    };
    let obs_before = count(&conn);

    let state = probe(&mut conn, &vfs, session_id, doc_id, SystemTime::now()).expect("probe");
    assert_eq!(state.kind, SyncKind::Clean);

    assert_eq!(
        count(&conn),
        obs_before,
        "an unchanged clean baseline must never mint a redundant re-adoption"
    );
    let saved_obs_after: Option<i64> = conn
        .query_row(
            "SELECT saved_obs FROM session_documents WHERE session_id=?1 AND doc_id=?2",
            params![session_id, doc_id],
            |r| r.get(0),
        )
        .expect("read saved_obs after");
    assert_eq!(
        saved_obs_after, saved_obs_before,
        "the CAS baseline must stay put when it already matches theirs"
    );
}

#[test]
fn probe_never_auto_adopts_disk_ahead() {
    let mut conn = open();
    let vfs = Mem::new();
    let session_id = crate::session::establish_session(&conn, SystemTime::now()).expect("session");
    let path = Path::new("/doc.md");
    publish(&vfs, path, b"v1");

    let loaded = crate::load::load(
        &mut conn,
        &vfs,
        session_id,
        &|_, _| false,
        path,
        SystemTime::now(),
    )
    .expect("load");
    let doc_id = loaded.doc_id;

    let saved_obs_before: Option<i64> = conn
        .query_row(
            "SELECT saved_obs FROM session_documents WHERE session_id=?1 AND doc_id=?2",
            params![session_id, doc_id],
            |r| r.get(0),
        )
        .expect("read saved_obs before");
    assert!(saved_obs_before.is_some(), "load itself seeds a baseline");

    // The buffer stays untouched — disk alone moves.
    let temp = vfs.write_durable(path, b"v2").expect("write_durable");
    vfs.exchange(&temp, path).expect("exchange");

    let state = probe(&mut conn, &vfs, session_id, doc_id, SystemTime::now()).expect("probe");
    assert_eq!(state.kind, SyncKind::DiskAhead);

    let saved_obs_after: Option<i64> = conn
        .query_row(
            "SELECT saved_obs FROM session_documents WHERE session_id=?1 AND doc_id=?2",
            params![session_id, doc_id],
            |r| r.get(0),
        )
        .expect("read saved_obs after");
    assert_eq!(
        saved_obs_after, saved_obs_before,
        "a DiskAhead probe must never move saved_obs — only the caller-driven, buffer-updating fast-forward may"
    );
}

#[test]
fn a_probe_reports_the_identity_of_the_file_it_stat_ed_and_none_for_an_untitled_document() {
    let mut conn = open();
    let vfs = Mem::new();
    let session_id = crate::session::establish_session(&conn, SystemTime::now()).expect("session");
    let path = Path::new("/doc.md");
    publish(&vfs, path, b"hello");
    let seed = |conn: &Connection, path: &str| {
        conn.execute(
            "INSERT INTO documents(path, created_at, last_seen_at) VALUES (?1, 'x', 'x')",
            params![path],
        )
        .expect("seed doc");
        DocId(conn.last_insert_rowid())
    };
    let named = seed(&conn, "/doc.md");
    let untitled = seed(&conn, "");

    let probed = probe_identified(&mut conn, &vfs, session_id, named, SystemTime::now())
        .expect("probe named");
    let draft = probe_identified(&mut conn, &vfs, session_id, untitled, SystemTime::now())
        .expect("probe untitled");

    assert_eq!(
        probed.file_id,
        vfs.stat(path).expect("stat").identity.known()
    );
    assert!(probed.file_id.is_some(), "Mem exposes a real identity");
    assert_eq!(draft.file_id, None);
}
