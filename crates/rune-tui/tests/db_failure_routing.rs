#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::sync::Arc;

use rune_db::{DbEvent, DbFailure, FailureKind};
use rune_fuzz::Session;
use rune_tui::app::{self, App};
use rune_tui::document::DocumentId;
use rune_tui::messages;
use rune_tui::runtime::{Effects, Msg};
use rune_tui::workspace;

fn fail(app: &mut App, op_id: u64, kind: FailureKind, text: &str) {
    let mut effects = Effects::default();
    app::update(
        app,
        Msg::Db(DbEvent::Err {
            id: op_id,
            error: DbFailure::new(kind, text),
        }),
        &mut effects,
    );
}

fn degraded(app: &App) -> bool {
    app.db.as_ref().unwrap().degraded
}

fn typed_ops(session: &mut Session, id: DocumentId, keystrokes: usize) -> Vec<u64> {
    let before = session.app().db_ops.len();
    for _ in 0..keystrokes {
        assert!(session.type_("x").is_none());
    }
    let mut ops: Vec<u64> = session
        .app()
        .db_ops
        .iter()
        .filter(|(_, pending)| pending.doc == id)
        .map(|(op_id, _)| *op_id)
        .collect();
    ops.sort_unstable();
    assert_eq!(
        session.app().db_ops.len(),
        before + keystrokes,
        "each keystroke enqueues one journal write"
    );
    ops
}

fn bound_draft(session: &mut Session) -> DocumentId {
    let draft = workspace::new_untitled_document(session.app_mut());
    assert!(session.deliver_db().is_none());
    assert!(session.app().doc(draft).unwrap().is_store_bound());
    draft
}

#[test]
fn a_busy_write_keeps_recovery_on_and_names_the_document() {
    let mut session = Session::open("/doc.md", "seed");
    let id = session.app().active;
    let op = typed_ops(&mut session, id, 1)[0];

    fail(
        session.app_mut(),
        op,
        FailureKind::Busy,
        "database is locked",
    );

    assert!(!degraded(session.app()));
    let text = messages::newest_text(session.app()).unwrap();
    assert!(
        text.contains("doc.md") && text.contains("database is locked"),
        "{text}"
    );
}

#[test]
fn a_damaged_store_disables_recovery_for_every_document() {
    let mut session = Session::open("/doc.md", "seed");
    let id = session.app().active;
    let op = typed_ops(&mut session, id, 1)[0];

    fail(session.app_mut(), op, FailureKind::Damaged, "corrupt");

    assert!(degraded(session.app()));
}

#[test]
fn one_incident_is_reported_once_however_many_writes_it_fails() {
    let mut session = Session::open("/doc.md", "seed");
    let id = session.app().active;
    let ops = typed_ops(&mut session, id, 3);
    let mark = messages::posts(session.app());

    for op_id in ops {
        let text = format!("injected {op_id}");
        fail(session.app_mut(), op_id, FailureKind::Rejected, &text);
    }

    assert_eq!(messages::errors_since(session.app(), mark).len(), 1);
}

#[test]
fn a_vanished_row_detaches_the_document_with_a_message() {
    let mut session = Session::open("/doc.md", "seed");
    let id = session.app().active;
    let op = typed_ops(&mut session, id, 1)[0];

    fail(session.app_mut(), op, FailureKind::RowGone, "doc 7 is gone");

    assert!(!session.app().doc(id).unwrap().is_store_bound());
    assert!(!degraded(session.app()));
    assert!(
        messages::newest_text(session.app())
            .unwrap()
            .contains("crash recovery unavailable for doc.md")
    );
}

#[test]
fn an_error_for_an_op_whose_document_closed_does_not_disable_recovery() {
    let mut session = Session::open("/doc.md", "seed");
    let draft = bound_draft(&mut session);
    assert_eq!(session.app().active, draft);
    let ops = typed_ops(&mut session, draft, 2);
    let mut effects = Effects::default();
    let _ = workspace::close_now(session.app_mut(), draft, &mut effects);

    fail(
        session.app_mut(),
        ops[0],
        FailureKind::Busy,
        "database is locked",
    );
    fail(session.app_mut(), 9002, FailureKind::Rejected, "injected");

    assert!(!degraded(session.app()));
    assert!(
        messages::log_text(session.app()).contains("closed document"),
        "the failure must still reach the user"
    );
}

#[test]
fn closing_a_draft_while_recovery_is_disabled_says_the_draft_was_kept() {
    let mut session = Session::open("/doc.md", "seed");
    let draft = bound_draft(&mut session);
    let mut effects = Effects::default();
    app::update(
        session.app_mut(),
        Msg::Db(DbEvent::Fatal {
            error: "writer panicked".to_string(),
        }),
        &mut effects,
    );
    assert!(degraded(session.app()));

    let _ = workspace::close_now(session.app_mut(), draft, &mut effects);

    assert!(
        messages::newest_text(session.app())
            .unwrap()
            .contains("draft kept in recovery")
    );
}

#[test]
fn closing_a_draft_with_no_store_says_nothing() {
    let vfs: Arc<dyn rune_vfs::Vfs + Send + Sync> = Arc::new(rune_vfs::Mem::new());
    let mut app = App::new_untitled(vfs, None);
    let draft = workspace::new_untitled_document(&mut app);
    let mark = messages::posts(&app);
    let mut effects = Effects::default();

    let _ = workspace::close_now(&mut app, draft, &mut effects);

    assert_eq!(messages::posts(&app), mark);
}
