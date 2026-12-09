#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use rune_fuzz::Session;
use rune_tui::keymap::{KeyCode, KeyInput, Mods};

const SUP: Mods = Mods {
    shift: false,
    alt: false,
    ctrl: false,
    sup: true,
};

const SAVE: KeyInput = KeyInput {
    code: KeyCode::Char('s'),
    mods: SUP,
};

const UNDO: KeyInput = KeyInput {
    code: KeyCode::Char('z'),
    mods: SUP,
};

#[test]
fn a_document_undone_to_its_old_text_is_dirty_once_the_save_of_the_edit_lands() {
    let mut session = Session::open("/doc.md", "hello");
    let id = session.app().active;

    assert!(session.type_("X").is_none());
    assert!(session.deliver_db_all().is_none());
    assert!(session.key(SAVE).is_none());
    assert!(session.key(UNDO).is_none());
    assert!(session.deliver_db_all().is_none());

    assert!(session.deliver().is_none());

    let doc = session.app().doc(id).unwrap();
    assert_eq!(doc.buffer().content(), "hello");
    assert!(
        doc.is_dirty(),
        "the file now holds \"Xhello\" while the buffer holds \"hello\""
    );
}
