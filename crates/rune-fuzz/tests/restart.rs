#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use rune_fuzz::action::Action;
use rune_fuzz::driver::{self, DOC_PATH, StoreOpen};
use rune_tui::keymap::{KeyCode, KeyInput, Mods};

const CTRL: Mods = Mods {
    shift: false,
    alt: false,
    ctrl: true,
    sup: false,
};

fn key(c: char, mods: Mods) -> Action {
    Action::Key(KeyInput {
        code: KeyCode::Char(c),
        mods,
    })
}

fn new_draft_with(text: &str) -> Vec<Action> {
    vec![
        key('n', CTRL),
        Action::Key(KeyInput {
            code: KeyCode::Enter,
            mods: Mods::NONE,
        }),
        Action::Type(text.to_string()),
    ]
}

fn discard_active() -> Vec<Action> {
    vec![key('w', CTRL), key('d', Mods::NONE)]
}

fn passes(actions: &[Action]) {
    let result = driver::run_catching_panic(DOC_PATH, "seed\n", actions);
    assert_eq!(result.violation, None, "{:?}", result.violation);
}

#[test]
fn a_typed_draft_survives_a_restart_whether_or_not_its_row_was_acknowledged() {
    let mut undelivered = new_draft_with("draft words");
    undelivered.push(Action::Restart);
    passes(&undelivered);

    let mut delivered = new_draft_with("draft words");
    delivered.extend([Action::DeliverDbAll, Action::Restart]);
    passes(&delivered);
}

#[test]
fn a_draft_a_degraded_reopen_cannot_bring_back_is_excused_by_the_banner_the_user_saw() {
    let mut session =
        rune_fuzz::Session::open_restartable(DOC_PATH, "seed\n", StoreOpen::Healthy).unwrap();
    for action in new_draft_with("draft words") {
        assert_eq!(session.act(action), None);
    }
    assert_eq!(session.act(Action::DeliverDbAll), None);
    assert_eq!(session.act(Action::RestartDegraded), None);

    let app = session.app();
    assert!(
        app.db_banner.is_some(),
        "the relaunch must show the degraded banner"
    );
    assert!(
        app.documents
            .values()
            .all(|doc| doc.buffer().content() != "draft words"),
        "the degraded store has no drafts to bring back"
    );
}

#[test]
fn a_draft_is_not_excused_when_the_reopen_was_healthy_and_no_banner_was_shown() {
    let mut session =
        rune_fuzz::Session::open_restartable(DOC_PATH, "seed\n", StoreOpen::Healthy).unwrap();
    for action in new_draft_with("draft words") {
        assert_eq!(session.act(action), None);
    }
    assert_eq!(session.act(Action::DeliverDbAll), None);

    assert_eq!(session.act(Action::Restart), None);

    assert_eq!(session.app().db_banner, None);
    assert!(
        session
            .app()
            .documents
            .values()
            .any(|doc| doc.buffer().content() == "draft words"),
        "a healthy reopen brings the draft back"
    );
}

#[test]
fn a_banner_from_a_mid_session_store_failure_does_not_excuse_a_draft_a_healthy_reopen_loses() {
    let mut session =
        rune_fuzz::Session::open_restartable(DOC_PATH, "seed\n", StoreOpen::Healthy).unwrap();
    for action in new_draft_with("draft words") {
        assert_eq!(session.act(action), None);
    }
    assert_eq!(session.act(Action::DeliverDbAll), None);
    let row = session
        .app()
        .documents
        .values()
        .find(|doc| doc.buffer().content() == "draft words")
        .and_then(|doc| doc.doc_db())
        .map(|doc_db| doc_db.db_id)
        .expect("the typed draft has a recovery row");
    session
        .app()
        .db
        .as_ref()
        .expect("the session has a store")
        .store
        .forget_scratch(rune_db::DocId(row))
        .unwrap();
    session.app_mut().db_banner = Some("recovery disabled: disk full".to_string());

    let violation = session
        .act(Action::Restart)
        .expect("a healthy reopen that loses a draft is a violation")
        .clone();

    assert_eq!(violation.id, "RESTART-DRAFTS");
}

#[test]
fn a_discarded_draft_stays_gone_across_a_restart() {
    let mut actions = new_draft_with("doomed words");
    actions.push(Action::DeliverDbAll);
    actions.extend(discard_active());
    actions.push(Action::Restart);
    passes(&actions);
}

#[test]
fn unsaved_edits_to_the_file_survive_a_restart_and_can_be_undone_and_redone() {
    passes(&[
        Action::Type("one".to_string()),
        Action::Restart,
        Action::Type(" two".to_string()),
        Action::Restart,
    ]);
}

#[test]
fn a_restart_script_round_trips_through_the_codec() {
    let actions = [Action::Type("x".to_string()), Action::Restart];
    let text = rune_fuzz::script::encode(DOC_PATH, "seed\n", &actions);
    let (_, _, decoded) = rune_fuzz::script::decode(&text).unwrap();
    assert_eq!(decoded, actions);
}

#[test]
fn restart_without_a_restartable_session_is_refused_loudly() {
    let mut session = rune_fuzz::Session::open(DOC_PATH, "seed\n");
    let violation = session
        .act(Action::Restart)
        .expect("an in-memory session cannot restart")
        .clone();
    assert_eq!(violation.id, "NO-PANIC");
}

#[test]
fn two_drafts_with_the_same_text_each_keep_their_own_history_across_a_restart() {
    let mut actions = new_draft_with("same");
    actions.extend(new_draft_with("sa"));
    actions.extend([
        Action::Type("m".to_string()),
        Action::Type("e".to_string()),
        Action::DeliverDbAll,
        Action::Restart,
    ]);
    passes(&actions);
}

fn shows(session: &rune_fuzz::Session, text: &str) -> bool {
    session
        .app()
        .documents
        .values()
        .any(|doc| doc.buffer().content() == text)
}

#[test]
fn a_draft_stranded_by_a_degraded_relaunch_comes_back_at_the_next_healthy_one() {
    let mut session =
        rune_fuzz::Session::open_restartable(DOC_PATH, "seed\n", StoreOpen::Healthy).unwrap();
    for action in new_draft_with("draft words") {
        assert_eq!(session.act(action), None);
    }
    assert_eq!(session.act(Action::DeliverDbAll), None);

    assert_eq!(session.act(Action::RestartDegraded), None);
    assert!(!shows(&session, "draft words"));
    assert_eq!(session.act(Action::RestartDegraded), None);
    assert_eq!(session.act(Action::Restart), None);

    assert!(shows(&session, "draft words"));
    assert_eq!(session.finish().violation, None);
}

#[test]
fn a_session_whose_first_store_open_is_degraded_starts_and_says_so() {
    let mut session =
        rune_fuzz::Session::open_restartable(DOC_PATH, "seed\n", StoreOpen::Blocked).unwrap();
    let banner = session.app().db_banner.clone().unwrap_or_default();
    assert!(banner.contains(rune_db::DEGRADED_WARNING), "{banner:?}");

    for action in new_draft_with("draft words") {
        assert_eq!(session.act(action), None);
    }
    assert_eq!(session.act(Action::Type(" more".to_string())), None);
    assert_eq!(session.act(Action::Restart), None);

    assert!(!shows(&session, "draft words more"));
    assert_eq!(session.finish().violation, None);
}

#[test]
fn unsaved_file_text_stranded_by_a_degraded_relaunch_comes_back_at_the_next_healthy_one() {
    let mut session =
        rune_fuzz::Session::open_restartable(DOC_PATH, "seed\n", StoreOpen::Healthy).unwrap();
    assert_eq!(session.act(Action::Type("kept ".to_string())), None);
    assert_eq!(session.act(Action::DeliverDbAll), None);

    assert_eq!(session.act(Action::RestartDegraded), None);
    assert!(shows(&session, "seed\n"));
    assert_eq!(session.act(Action::Restart), None);

    assert!(shows(&session, "kept seed\n"));
    assert_eq!(session.finish().violation, None);
}

#[test]
fn a_store_file_that_vanished_mid_session_fails_the_restart_instead_of_being_skipped() {
    let mut session =
        rune_fuzz::Session::open_restartable(DOC_PATH, "seed\n", StoreOpen::Healthy).unwrap();
    std::fs::remove_file(session.store_file().unwrap()).unwrap();

    let violation = session.act(Action::Restart).cloned().unwrap();

    assert!(
        violation.message.contains("restart harness"),
        "{violation:?}"
    );
}
