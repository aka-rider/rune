//! Close while a save is in flight: a document reads clean only when its
//! buffer equals both the file and the text the save is publishing, so `^w`
//! never drops text the file is about to lose. A clean close waits for the
//! ack, so the write is recorded and no `db_ops` entry is orphaned. Driven
//! through `rune_fuzz::Session` against a real in-memory `Store`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::Path;

use rune_fuzz::Session;
use rune_tui::guard::GuardKind;
use rune_tui::keymap::{KeyCode, KeyInput, Mods};

const SUP: Mods = Mods {
    shift: false,
    alt: false,
    ctrl: false,
    sup: true,
};

const CTRL: Mods = Mods {
    shift: false,
    alt: false,
    ctrl: true,
    sup: false,
};

const SAVE: KeyInput = KeyInput {
    code: KeyCode::Char('s'),
    mods: SUP,
};

const UNDO: KeyInput = KeyInput {
    code: KeyCode::Char('z'),
    mods: SUP,
};

const CLOSE: KeyInput = KeyInput {
    code: KeyCode::Char('w'),
    mods: CTRL,
};

fn session_with_published_save() -> Session {
    let mut session = Session::open("/doc.md", "hello");
    let id = session.app().active;
    assert!(session.type_("X").is_none());
    assert!(session.deliver_db_all().is_none());
    assert!(session.key(SAVE).is_none());
    assert!(session.deliver_db_all().is_none());
    assert!(session.deliver().is_none());
    let doc = session.app().doc(id).unwrap();
    assert!(
        doc.save_in_flight(),
        "the write landed but its record ack is deliberately undelivered"
    );
    assert!(!doc.is_dirty());
    session
}

#[test]
fn closing_a_doc_undone_to_the_file_text_while_its_save_is_in_flight_asks_first() {
    let mut session = Session::open("/doc.md", "hello");
    let id = session.app().active;

    assert!(session.type_("X").is_none());
    assert!(session.deliver_db_all().is_none());
    assert!(session.key(SAVE).is_none());
    assert!(session.key(UNDO).is_none());
    assert_eq!(session.app().doc(id).unwrap().buffer().content(), "hello");
    assert!(
        session.app().doc(id).unwrap().is_dirty(),
        "the save in flight is about to replace \"hello\" on disk with \"Xhello\""
    );

    assert!(session.key(CLOSE).is_none());
    assert!(session.app().doc(id).is_some());
    assert!(matches!(
        session.app().guard,
        Some(ref p) if p.doc == id && matches!(p.kind, GuardKind::DirtyClose)
    ));
    assert!(session.app().pending_close_on_save.is_none());

    assert!(session.deliver_db_all().is_none());
    assert!(session.deliver().is_none());
    assert!(session.deliver_db_all().is_none());

    assert_eq!(
        session.app().vfs.read(Path::new("/doc.md")).unwrap(),
        b"Xhello",
        "the in-flight save the user confirmed with \u{2318}S still lands"
    );
    let doc = session.app().doc(id).unwrap();
    assert_eq!(doc.buffer().content(), "hello");
    assert!(doc.is_dirty());
    assert!(
        session.app().db_ops.is_empty(),
        "no orphaned db_ops entry survives the settled save"
    );
}

#[test]
fn closing_a_clean_doc_with_a_save_in_flight_settles_the_ack_then_closes() {
    let mut session = session_with_published_save();
    let id = session.app().active;

    assert!(session.key(CLOSE).is_none());
    assert!(
        session.app().doc(id).is_some(),
        "a clean doc with a save in flight must not close under the ack"
    );
    assert_eq!(session.app().pending_close_on_save, Some(id));
    assert_eq!(
        rune_tui::messages::newest_text(session.app()),
        Some("save in progress \u{2014} closing once it completes")
    );

    assert!(session.deliver_db_all().is_none());

    assert!(
        session.app().doc(id).is_none(),
        "the resolved save completes the deferred close"
    );
    assert!(session.app().pending_close_on_save.is_none());
    assert!(
        session.app().db_ops.is_empty(),
        "no orphaned db_ops entry survives the settled close"
    );
    assert_eq!(
        session.app().vfs.read(Path::new("/doc.md")).unwrap(),
        b"Xhello"
    );
}

#[test]
fn a_deferred_close_keeps_a_doc_edited_before_the_save_settles() {
    let mut session = session_with_published_save();
    let id = session.app().active;

    assert!(session.key(CLOSE).is_none());
    assert_eq!(session.app().pending_close_on_save, Some(id));
    assert!(session.type_("Y").is_none());

    assert!(session.deliver_db_all().is_none());

    let doc = session
        .app()
        .doc(id)
        .expect("the text typed after the close request is not on disk");
    assert!(doc.buffer().content().contains('Y'));
    assert!(doc.is_dirty());
    assert!(session.app().pending_close_on_save.is_none());
    assert_eq!(
        rune_tui::messages::newest_text(session.app()),
        Some("close cancelled \u{2014} the document changed while saving")
    );
}

#[test]
fn a_close_prompt_raised_again_while_the_confirmed_save_lands_is_dismissed_with_the_document() {
    let mut session = Session::open("/doc.md", "hello");
    let id = session.app().active;
    assert!(session.type_("X").is_none());
    assert!(session.deliver_db_all().is_none());
    assert!(session.key(CLOSE).is_none());
    assert!(
        session
            .key(KeyInput {
                code: KeyCode::Char('s'),
                mods: Mods::NONE,
            })
            .is_none()
    );
    assert_eq!(session.app().pending_close_on_save, Some(id));
    assert!(session.key(CLOSE).is_none());
    assert!(matches!(
        session.app().guard,
        Some(ref p) if p.doc == id && matches!(p.kind, GuardKind::DirtyClose)
    ));

    assert!(session.deliver_db_all().is_none());
    assert!(session.deliver().is_none());
    assert!(session.deliver_db_all().is_none());

    assert!(session.app().doc(id).is_none(), "the confirmed close ran");
    assert!(
        session.app().guard.is_none(),
        "a prompt naming a closed document must not outlive it"
    );
}
