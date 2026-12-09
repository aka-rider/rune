#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use rune_fuzz::driver::{self, Session};
use rune_tui::keymap::{KeyCode, KeyInput, Mods};

const PROJECT_FIND: KeyInput = KeyInput {
    code: KeyCode::Char('F'),
    mods: Mods {
        shift: false,
        alt: false,
        ctrl: true,
        sup: false,
    },
};

fn screen(session: &mut Session) -> String {
    session.grid(120, 34).join("\n")
}

#[test]
fn a_workspace_search_finds_the_sibling_files_the_session_seeds_beside_the_document() {
    let mut session = Session::open(driver::DOC_PATH, "nothing to see\n");
    assert_eq!(session.key(PROJECT_FIND), None);
    assert_eq!(session.type_("tea"), None);
    assert_eq!(session.deliver(), None, "the directory scan reply");
    assert_eq!(session.deliver(), None, "the file read batch reply");
    assert_eq!(session.deliver(), None, "the query reply");

    let screen = screen(&mut session);
    assert!(
        screen.contains("todo.md"),
        "the seeded sibling that mentions tea must be listed:\n{screen}"
    );
}

#[test]
fn a_session_never_finishes_with_a_search_effect_unanswered() {
    let mut session = Session::open(driver::DOC_PATH, "nothing to see\n");
    assert_eq!(session.key(PROJECT_FIND), None);
    assert_eq!(session.type_("tea"), None);

    let result = session.finish();
    assert_eq!(result.violation, None);
    assert!(
        result.steps >= 7,
        "finish must answer the scan, the read batch and the query: {} steps",
        result.steps
    );
}

const PROJECT_REPLACE: KeyInput = KeyInput {
    code: KeyCode::Char('R'),
    mods: Mods {
        shift: false,
        alt: false,
        ctrl: true,
        sup: false,
    },
};

const REPLACE_ALL: KeyInput = KeyInput {
    code: KeyCode::Enter,
    mods: Mods {
        shift: true,
        alt: false,
        ctrl: false,
        sup: false,
    },
};

#[test]
fn replacing_across_the_workspace_leaves_the_sibling_buffers_edited_but_unsaved() {
    let mut session = Session::open(driver::DOC_PATH, "nothing to see\n");
    assert_eq!(session.key(PROJECT_FIND), None);
    assert_eq!(session.type_("tea"), None);
    for _ in 0..3 {
        assert_eq!(session.deliver(), None);
    }
    assert_eq!(session.key(PROJECT_REPLACE), None);
    assert_eq!(session.type_("coffee"), None);
    assert_eq!(session.key(REPLACE_ALL), None);
    for _ in 0..4 {
        assert_eq!(session.deliver(), None);
        assert_eq!(session.deliver_db_all(), None);
    }

    let todo = session
        .app()
        .documents
        .values()
        .find(|doc| doc.path().is_some_and(|p| p.ends_with("todo.md")))
        .expect("the replace walk opens the sibling it edits");
    assert_eq!(
        todo.buffer().content(),
        "- [ ] coffee at one\n- [ ] the hat\n"
    );
    assert!(todo.is_dirty(), "the edit is unsaved until the user saves");
}
