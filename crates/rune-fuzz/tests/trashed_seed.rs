#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use rune_fuzz::action::Action;
use rune_fuzz::driver::{DOC_PATH, Session};
use rune_tui::keymap::{KeyCode, KeyInput, Mods};

const SUP: Mods = Mods {
    sup: true,
    ..Mods::NONE
};

const CTRL: Mods = Mods {
    ctrl: true,
    ..Mods::NONE
};

fn key(code: KeyCode, mods: Mods) -> Action {
    Action::Key(KeyInput { code, mods })
}

fn act(session: &mut Session, action: Action) {
    let violation = session.act(action.clone()).cloned();
    assert_eq!(violation, None, "after {action:?}");
}

#[test]
fn undoing_back_to_the_saved_text_after_the_file_went_to_the_trash_is_no_violation() {
    let mut session = Session::open(DOC_PATH, "hello\n");
    act(&mut session, Action::Type("h ".to_string()));
    act(&mut session, key(KeyCode::Char('s'), SUP));
    act(&mut session, Action::DeliverDbAll);
    act(&mut session, Action::Deliver);
    act(&mut session, Action::DeliverDbAll);
    assert_eq!(session.saves_delivered_ok(), 1, "the save landed");

    act(&mut session, key(KeyCode::Char('b'), CTRL));
    for _ in 0..8 {
        act(&mut session, Action::Deliver);
    }
    let explorer = &session.app().explorer;
    let seed_row = explorer
        .entries
        .iter()
        .position(|entry| entry.path.as_os_str() == DOC_PATH)
        .expect("the explorer lists the seed file");
    let cursor = explorer.nav.cursor;
    let (step, count) = if seed_row >= cursor {
        (KeyCode::Down, seed_row - cursor)
    } else {
        (KeyCode::Up, cursor - seed_row)
    };
    for _ in 0..count {
        act(&mut session, key(step, Mods::NONE));
    }
    act(&mut session, key(KeyCode::Backspace, SUP));
    act(&mut session, key(KeyCode::Char('y'), Mods::NONE));

    act(&mut session, key(KeyCode::Char('b'), CTRL));
    act(&mut session, Action::Type("x".to_string()));
    act(&mut session, Action::Deliver);
    assert!(
        session.app().active_doc().is_dirty(),
        "the trash keeps the edited tab open"
    );
    act(&mut session, key(KeyCode::Char('z'), SUP));

    assert!(!session.app().active_doc().is_dirty());
    assert_eq!(session.finish().violation, None);
}
