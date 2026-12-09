//! The quit guard's save fan-out quits only when every awaited document
//! still reads clean after its save lands: text typed while the save was in
//! flight is not on disk, so the quit is cancelled instead of dropping it.
//! Driven through `rune_fuzz::Session` with no recovery store, so the quit
//! guard covers the document.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::Path;
use std::sync::Arc;

use rune_fuzz::Session;
use rune_tui::guard::GuardKind;
use rune_tui::keymap::{KeyCode, KeyInput, Mods};
use rune_vfs::{Mem, VfsTestExt};

const QUIT: KeyInput = KeyInput {
    code: KeyCode::Char('c'),
    mods: Mods {
        ctrl: true,
        ..Mods::NONE
    },
};

const GUARD_SAVE: KeyInput = KeyInput {
    code: KeyCode::Char('s'),
    mods: Mods::NONE,
};

#[test]
fn text_typed_while_the_quit_save_is_in_flight_cancels_the_quit() {
    let mem = Arc::new(Mem::new());
    mem.save_atomic(Path::new("/doc.md"), b"hello").unwrap();
    let mut session = Session::open_without_store("/doc.md", mem);
    let id = session.app().active;

    assert!(session.type_("X").is_none());
    assert!(session.key(QUIT).is_none());
    assert!(matches!(
        session.app().guard,
        Some(ref p) if matches!(p.kind, GuardKind::DirtyQuit)
    ));
    assert!(session.key(GUARD_SAVE).is_none());
    assert!(session.app().doc(id).unwrap().save_in_flight());

    assert!(session.type_("Y").is_none());
    assert!(session.deliver().is_none());

    assert!(!session.app().should_quit);
    assert!(session.app().quit.fan_out().is_none());
    assert_eq!(
        session.app().vfs.read(Path::new("/doc.md")).unwrap(),
        b"Xhello"
    );
    let doc = session.app().doc(id).unwrap();
    assert!(doc.buffer().content().contains('Y'));
    assert!(doc.is_dirty());
    assert_eq!(
        rune_tui::messages::newest_text(session.app()),
        Some("quit cancelled \u{2014} a document changed while saving")
    );
}
