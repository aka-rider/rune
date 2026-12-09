#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use crate::db::LoadPurpose;
use rune_core::buffer::Buffer;
use rune_db::BlobHash;

fn load_with_one_step(db_id: i64, disk: &str, recovered: &str) -> rune_db::LoadResult {
    let step = rune_core::undo::Step {
        edits: vec![AppliedEdit {
            start: disk.len(),
            end: disk.len(),
            deleted: String::new(),
            insert: recovered[disk.len()..].to_string(),
        }],
        ..rune_core::undo::Step::default()
    };
    rune_db::LoadResult {
        doc_id: rune_db::DocId(db_id),
        renamed_from: None,
        disk_content: disk.to_string(),
        recovered: rune_db::Recovered {
            content: recovered.to_string(),
            cursors: Vec::new(),
        },
        has_history: true,
        sync: rune_db::SyncState {
            kind: rune_db::SyncKind::BufferAhead,
            ancestor: None,
            ours: rune_db::Version {
                hash: BlobHash(String::new()),
                obs: None,
            },
            theirs: None,
        },
        nlink: 1,
        saved_obs: rune_db::ObsId::new(1),
        history: rune_db::Lineage {
            base_seq: rune_db::Seq(0),
            done: vec![rune_db::LineageStep {
                seq: rune_db::Seq(1),
                step,
            }],
            undone: Vec::new(),
        },
        history_losses: Vec::new(),
        resumable_merge: None,
        disk_moved_under_clean_buffer: false,
        word_wrap: rune_db::StoredWrap::Unset,
    }
}

fn load_ack(app: &mut App, id: DocumentId, load_result: rune_db::LoadResult) {
    let issue = super::tests::load_issue(app, id, LoadPurpose::Recover);
    handle_load_ack(
        app,
        id,
        load_result,
        issue,
        &mut crate::runtime::Effects::default(),
    );
}

fn app_on(content: &str) -> App {
    super::tests::file_backed_app(content, content)
}

#[test]
fn a_stored_lineage_seeds_the_tab_undo_stack() {
    let mut app = app_on("hello");
    let id = app.active;

    load_ack(&mut app, id, load_with_one_step(5, "hello", "hello!"));

    assert_eq!(app.doc(id).expect("doc").journal.len(), 1);
    assert_eq!(
        messages::newest_text(&app),
        Some("recovered unsaved changes")
    );
}

#[test]
fn a_recovered_draft_far_shorter_than_the_file_is_adopted_with_its_lineage_and_warned_about() {
    let disk = "this is the genuine content sitting on disk, plenty long";
    let mut app = app_on(disk);
    let id = app.active;
    let mut load = load_with_one_step(5, disk, &format!("{disk}!"));
    load.recovered.content = "x".to_string();

    load_ack(&mut app, id, load);

    let doc = app.doc(id).expect("doc");
    assert_eq!(doc.buffer().content(), "x");
    assert_eq!(doc.journal.len(), 1);
    assert!(doc.is_store_bound());
    let log = messages::log_text(&app);
    assert!(log.contains("much shorter than the file on disk"), "{log}");
    assert!(!log.contains("crash recovery:"), "{log}");
}

#[test]
fn a_clean_tab_reloaded_over_a_changed_file_says_the_file_changed_and_offers_undo() {
    let mut app = app_on("hello");
    let id = app.active;
    let mut load = load_with_one_step(5, "hello", "hello");
    load.disk_moved_under_clean_buffer = true;

    load_ack(&mut app, id, load);

    let log = messages::log_text(&app);
    assert!(
        log.contains("changed on disk \u{2014} showing the new version (undo to see the previous)"),
        "{log}"
    );
    assert!(!log.contains("since last session"), "{log}");
}

#[test]
fn a_changed_file_notice_does_not_promise_undo_when_the_lineage_was_declined() {
    let mut app = app_on("hello, edited by someone else");
    let id = app.active;
    let mut load = load_with_one_step(5, "hello", "hello");
    load.disk_moved_under_clean_buffer = true;

    load_ack(&mut app, id, load);

    let log = messages::log_text(&app);
    assert!(
        log.contains("changed on disk \u{2014} showing the new version"),
        "{log}"
    );
    assert!(!log.contains("undo to see the previous"), "{log}");
    assert!(!log.contains("since last session"), "{log}");
}

#[test]
fn a_tab_whose_file_changed_since_the_store_read_it_is_not_seeded_with_the_stored_lineage() {
    let mut app = app_on("hello, edited by someone else");
    let id = app.active;

    load_ack(&mut app, id, load_with_one_step(5, "hello", "hello!"));

    assert!(
        messages::log_text(&app)
            .contains("earlier undo history unavailable \u{2014} the file changed while loading")
    );
}

#[test]
fn a_load_naming_a_row_another_tab_holds_never_binds_a_second_tab_to_it() {
    let mut app = app_on("hello");
    let first = app.active;
    app.doc_mut(first).expect("doc").replica = Replica::Bound(DocDb::new(
        5,
        PublishMode::OverwriteExisting,
        rune_db::Seq(0),
    ));
    let path = app
        .doc(first)
        .and_then(|doc| doc.resolved_path())
        .cloned()
        .expect("the first tab is file-backed");
    let second = app.open_document_bound(Buffer::new("hello"), path);

    load_ack(&mut app, second, load_with_one_step(5, "hello", "hello!"));

    assert_eq!(app.doc_db_id(first), Some(5), "the holder keeps its row");
    assert_eq!(
        app.doc_db_id(second),
        None,
        "the second tab is refused the row"
    );
    assert_eq!(
        app.doc(second).expect("doc").buffer().content(),
        "hello",
        "a refused load leaves the tab's text untouched"
    );
    assert!(
        messages::log_text(&app).contains("its recovery row is already held by another tab"),
        "got {}",
        messages::log_text(&app)
    );
}

#[test]
fn every_kind_of_history_loss_is_reported_to_the_user_at_its_severity() {
    use crate::messages::Severity::{Info, Warn};
    use rune_db::HistoryLoss::{
        BaselineMissing, MergeNotResumed, PositionRepaired, RedoTailDropped, Truncated, Unreadable,
        Unreplayable,
    };
    use rune_db::{ReplayFault, Seq};
    for (loss, expected, severity) in [
        (
            Unreplayable(ReplayFault::Step {
                seq: Seq(7),
                error: rune_core::buffer::BufferError::DeletedTextMismatch { start: 3 },
            }),
            "could not be replayed (step 7: recorded deleted text differs from the buffer at 3)",
            Warn,
        ),
        (Unreadable, "could not be read", Warn),
        (
            BaselineMissing,
            "saved copy that earlier undo history grew from is missing",
            Warn,
        ),
        (
            PositionRepaired,
            "stored undo position was out of range",
            Warn,
        ),
        (RedoTailDropped, "earlier redo steps no longer apply", Info),
        (
            MergeNotResumed,
            "interrupted merge could not be resumed",
            Warn,
        ),
        (
            Truncated,
            "only the latest steps around your position",
            Warn,
        ),
    ] {
        let mut app = app_on("hello");
        let id = app.active;
        let mut load_result = load_with_one_step(5, "hello", "hello");
        load_result.history = rune_db::Lineage::default();
        load_result.history_losses = vec![loss.clone()];

        load_ack(&mut app, id, load_result);

        let reported = messages::log(&app)
            .iter()
            .find(|m| m.text.contains(expected));
        assert_eq!(
            reported.map(|m| m.severity),
            Some(severity),
            "{loss:?} in {}",
            messages::log_text(&app)
        );
    }
}

#[test]
fn an_unreadable_stored_word_wrap_is_reported_as_a_warning() {
    let mut app = app_on("hello");
    let id = app.active;
    let mut load_result = load_with_one_step(5, "hello", "hello");
    load_result.word_wrap = rune_db::StoredWrap::Unreadable;

    load_ack(&mut app, id, load_result);

    let reported = messages::log(&app)
        .iter()
        .find(|m| m.text.contains("word wrap choice could not be read"));
    assert_eq!(
        reported.map(|m| m.severity),
        Some(messages::Severity::Warn),
        "{}",
        messages::log_text(&app)
    );
}
