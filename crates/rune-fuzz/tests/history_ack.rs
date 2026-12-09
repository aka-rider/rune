#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::sync::Arc;

use rune_fuzz::action::Action;
use rune_fuzz::driver::{self, Session};
use rune_tui::keymap::{KeyCode, KeyInput, Mods};

const FIND: KeyInput = KeyInput {
    code: KeyCode::Char('f'),
    mods: Mods {
        shift: false,
        alt: false,
        ctrl: true,
        sup: false,
    },
};

const ENTER: KeyInput = KeyInput {
    code: KeyCode::Enter,
    mods: Mods::NONE,
};

fn session_with_a_committed_search() -> Session {
    let mut session = Session::open(driver::DOC_PATH, "tea for two, tea for one\n");
    assert_eq!(session.key(FIND), None);
    assert_eq!(session.type_("tea"), None);
    assert_eq!(session.key(ENTER), None);
    assert!(
        !session.app().history_writes_in_flight().is_empty(),
        "test setup: committing a search writes its history"
    );
    session
}

#[test]
fn deliver_acknowledges_every_history_write() {
    let mut session = session_with_a_committed_search();

    for _ in 0..16 {
        assert_eq!(session.deliver(), None);
    }

    assert_eq!(session.app().history_writes_in_flight(), Vec::<u64>::new());
}

#[test]
fn a_failed_history_write_is_reported_and_written_again_on_the_next_search() {
    let mut session = session_with_a_committed_search();
    let before_failure = session.app().history_writes_in_flight();

    assert_eq!(session.act(Action::DeliverHistoryFailure), None);

    let message = session.snapshot().newest_message.unwrap_or_default();
    assert!(
        message.contains("history not saved"),
        "the failure must be reported: {message:?}"
    );
    let after_failure = session.app().history_writes_in_flight();
    assert!(after_failure.len() < before_failure.len());

    assert_eq!(session.key(ENTER), None);

    let retried = session.app().history_writes_in_flight();
    assert!(
        retried.iter().any(|op| !before_failure.contains(op)),
        "the same query must be written again after its write failed: \
         before {before_failure:?}, after {retried:?}"
    );
}

#[test]
fn a_history_failure_with_nothing_in_flight_does_nothing() {
    let mut session = Session::open(driver::DOC_PATH, "tea\n");
    let steps_before = session.snapshot();

    assert_eq!(session.act(Action::DeliverHistoryFailure), None);

    assert_eq!(session.snapshot().message_posts, steps_before.message_posts);
}

#[test]
fn a_dead_writer_settles_the_oldest_history_write_with_a_reported_failure() {
    let mut session = session_with_a_committed_search();
    let oldest = session.app().history_writes_in_flight()[0];
    let bridge = Arc::clone(&session.app().db.as_ref().unwrap().bridge);
    driver::wait_for_db_op(&bridge, oldest);
    bridge.on_event()(rune_db::DbEvent::Fatal {
        error: "writer gone".to_string(),
    });
    let posts_before = session.snapshot().message_posts;

    assert_eq!(session.act(Action::DeliverHistoryFailure), None);

    assert_eq!(session.app().history_writes_in_flight(), Vec::<u64>::new());
    assert!(session.snapshot().message_posts > posts_before);
}
