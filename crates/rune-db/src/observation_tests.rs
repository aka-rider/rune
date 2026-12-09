#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::*;
use crate::test_support::open;
use std::time::SystemTime;

fn seed_doc(tx: &Transaction<'_>) -> DocId {
    tx.execute(
        "INSERT INTO documents(path, created_at, last_seen_at) VALUES ('', 'x', 'x')",
        [],
    )
    .expect("seed doc");
    DocId(tx.last_insert_rowid())
}

fn seed_blob(tx: &Transaction<'_>, content: &str) -> String {
    crate::blob::put_blob(tx, content.as_bytes()).expect("seed blob")
}

#[test]
fn observation_stat_repackages_this_observations_own_facts_not_a_default() {
    let observation = Observation {
        id: ObsId::new(1).expect("nonzero"),
        doc_id: DocId(1),
        session_id: SessionId(1),
        blob_hash: BlobHash("hash".to_string()),
        seq: None,
        size: Some(5),
        mtime: Some("t".to_string()),
        inode: Some(9),
        device: Some(3),
        nlink: Some(2),
        origin: ObsOrigin::Probe,
        parent_a: None,
        parent_b: None,
        at: "t".to_string(),
        confirmed: Confirmation::Confirmed,
    };

    assert_eq!(
        observation.stat(),
        StatFacts {
            size: Some(5),
            mtime: Some("t".to_string()),
            inode: Some(9),
            device: Some(3),
            nlink: Some(2),
        },
        "stat() must repackage THIS observation's own facts, never a default"
    );
}

#[test]
fn get_observation_missing_id_is_an_error_not_a_default() {
    let mut conn = open();
    let session_id = crate::session::establish_session(&conn, SystemTime::now()).expect("session");
    let tx = conn.transaction().expect("tx");
    let doc_id = seed_doc(&tx);
    let _ = session_id;
    let err =
        get_observation(&tx, ObsId::new(999).expect("nonzero")).expect_err("missing id must error");
    assert!(matches!(err, Error::NotFound(_)));
    let _ = doc_id;
}

#[test]
fn newest_observation_is_unscoped_across_sessions() {
    let mut conn = open();
    let session_a = crate::session::establish_session(&conn, SystemTime::now()).expect("session a");
    let session_b = crate::session::establish_session(&conn, SystemTime::now()).expect("session b");
    let tx = conn.transaction().expect("tx");
    let doc_id = seed_doc(&tx);
    let hash_a = seed_blob(&tx, "content a");
    let hash_b = seed_blob(&tx, "content b");

    let stat = StatFacts {
        size: Some(1),
        mtime: Some("t".to_string()),
        ..Default::default()
    };
    record_observation(
        &tx,
        doc_id,
        session_a,
        ObservationMeta {
            blob_hash: &hash_a,
            seq: None,
            origin: ObsOrigin::Probe,
            confirmed: Confirmation::Unclassified,
        },
        &stat,
        "t",
    )
    .expect("record a");
    let b_id = record_observation(
        &tx,
        doc_id,
        session_b,
        ObservationMeta {
            blob_hash: &hash_b,
            seq: None,
            origin: ObsOrigin::Probe,
            confirmed: Confirmation::Unclassified,
        },
        &stat,
        "t",
    )
    .expect("record b");

    let newest = newest_observation(&tx, doc_id)
        .expect("newest")
        .expect("some");
    assert_eq!(newest.id, b_id, "newest must be session-unscoped");
    tx.commit().expect("commit");
}

#[test]
fn ancestor_at_self_reference_guard_excludes_only_at_exact_seq() {
    let mut conn = open();
    let session_id = crate::session::establish_session(&conn, SystemTime::now()).expect("session");
    let tx = conn.transaction().expect("tx");
    let doc_id = seed_doc(&tx);
    let hash = seed_blob(&tx, "content");

    let obs_id = record_observation(
        &tx,
        doc_id,
        session_id,
        ObservationMeta {
            blob_hash: &hash,
            seq: Some(5),
            origin: ObsOrigin::Load,
            confirmed: Confirmation::Unclassified,
        },
        &StatFacts {
            size: Some(1),
            mtime: Some("t".to_string()),
            ..Default::default()
        },
        "t",
    )
    .expect("record");

    let at_same_pos = ancestor_at(&tx, doc_id, session_id, 5, Some(obs_id)).expect("query");
    assert!(at_same_pos.is_none(), "a fact cannot be its own ancestor");

    let at_later_pos = ancestor_at(&tx, doc_id, session_id, 6, Some(obs_id)).expect("query");
    assert!(
        at_later_pos.is_some(),
        "an older correlation for the same id is still a legitimate ancestor"
    );
    tx.commit().expect("commit");
}

fn record_at(
    tx: &Transaction<'_>,
    doc_id: DocId,
    session_id: SessionId,
    hash: &str,
    seq: Option<i64>,
    origin: ObsOrigin,
) -> ObsId {
    record_observation(
        tx,
        doc_id,
        session_id,
        ObservationMeta {
            blob_hash: hash,
            seq,
            origin,
            confirmed: Confirmation::Unclassified,
        },
        &StatFacts::default(),
        "t",
    )
    .expect("record")
}

#[test]
fn ancestor_at_considers_only_load_save_and_resolve_origins() {
    let mut conn = open();
    let session_id = crate::session::establish_session(&conn, SystemTime::now()).expect("session");
    let tx = conn.transaction().expect("tx");
    let doc_id = seed_doc(&tx);
    let hash = seed_blob(&tx, "content");
    let saved = record_at(&tx, doc_id, session_id, &hash, Some(1), ObsOrigin::Save);
    for noise in [ObsOrigin::Watch, ObsOrigin::Probe, ObsOrigin::Swap] {
        record_at(&tx, doc_id, session_id, &hash, Some(2), noise);
    }

    let ancestor = ancestor_at(&tx, doc_id, session_id, 2, None).expect("query");

    assert_eq!(ancestor.map(|o| o.id), Some(saved));
    let resolved = record_at(&tx, doc_id, session_id, &hash, Some(3), ObsOrigin::Resolve);
    let ancestor = ancestor_at(&tx, doc_id, session_id, 3, Some(resolved)).expect("query");
    assert_eq!(
        ancestor.map(|o| o.id),
        Some(resolved),
        "a resolve row stays its own ancestor at the exact position"
    );
}

fn is_ancestor_eligible(origin: ObsOrigin) -> bool {
    match origin {
        ObsOrigin::Load | ObsOrigin::Save | ObsOrigin::Resolve => true,
        ObsOrigin::Watch | ObsOrigin::Probe | ObsOrigin::Swap => false,
    }
}

#[test]
fn ancestor_at_finds_an_observation_of_exactly_the_eligible_origins() {
    for origin in ObsOrigin::ALL {
        let mut conn = open();
        let session_id =
            crate::session::establish_session(&conn, SystemTime::now()).expect("session");
        let tx = conn.transaction().expect("tx");
        let doc_id = seed_doc(&tx);
        let hash = seed_blob(&tx, "content");
        let recorded = record_at(&tx, doc_id, session_id, &hash, Some(1), origin);

        let ancestor = ancestor_at(&tx, doc_id, session_id, 1, None).expect("query");

        let expected = is_ancestor_eligible(origin).then_some(recorded);
        assert_eq!(ancestor.map(|o| o.id), expected, "{origin:?}");
    }
}
#[test]
fn a_load_that_kept_the_buffer_is_found_only_for_a_bare_load_sighting_of_the_same_hash() {
    let mut conn = open();
    let session_id = crate::session::establish_session(&conn, SystemTime::now()).expect("session");
    let tx = conn.transaction().expect("tx");
    let doc_id = seed_doc(&tx);
    let hash = seed_blob(&tx, "content");
    let other = seed_blob(&tx, "other");
    let baseline = record_at(&tx, doc_id, session_id, &hash, Some(1), ObsOrigin::Save);
    let kept =
        |hash: &str| load_kept_buffer_over(&tx, session_id, doc_id, hash, baseline).expect("query");
    assert!(!kept(&hash), "nothing newer than the baseline yet");

    record_at(&tx, doc_id, session_id, &hash, None, ObsOrigin::Probe);
    record_at(&tx, doc_id, session_id, &hash, Some(2), ObsOrigin::Load);
    record_at(&tx, doc_id, session_id, &other, None, ObsOrigin::Load);
    assert!(!kept(&hash), "a probe, a journaled load or another hash");

    record_at(&tx, doc_id, session_id, &hash, None, ObsOrigin::Load);
    assert!(kept(&hash));
}
