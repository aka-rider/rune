#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::sync::Arc;

use rune_core::buffer::Buffer;
use rune_vfs::{Mem, Vfs, VfsTestExt};

use crate::app::{self, App};
use crate::db::{Db, DbBridge};
use crate::document::DocumentId;
use crate::guard::GuardKind;
use crate::materialize_ack::SAVE_REFUSED_DISK_CHANGED;
use crate::messages;
use crate::runtime::{CmdKind, Effects, Msg};
use crate::save::{SaveMode, SaveOrigin, SaveStart, trigger_save};
use crate::workspace;

struct Session {
    app: App,
    mem: Arc<Mem>,
    id: DocumentId,
}

fn degraded_session_on_hello() -> Session {
    let mem = Arc::new(Mem::new());
    mem.save_atomic(Path::new("/doc.md"), b"hello")
        .expect("seed doc.md");
    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::clone(&mem) as Arc<dyn Vfs + Send + Sync>;
    let bridge = DbBridge::bootstrap();
    let clock: rune_db::ClockFn = Arc::new(std::time::SystemTime::now);
    let store = rune_db::Store::open_in_memory(clock, Arc::clone(&vfs), bridge.on_event())
        .expect("open store");
    let db = Db::new(store, Arc::clone(&bridge), false);
    let mut app = App::new(Buffer::new(""), None, vfs, Some(db));
    let id = workspace::open_path(&mut app, Path::new("/doc.md")).expect("open doc.md");
    let mut effects = Effects::default();
    while !app.db_ops.is_empty() {
        let evt = bridge.wait_for_bootstrap_event(|_| true);
        app::update(&mut app, Msg::Db(evt), &mut effects);
    }
    app.db.as_mut().expect("store").degraded = true;
    Session { app, mem, id }
}

impl Session {
    fn type_x(&mut self) {
        crate::commands::edit::insert_char(&mut self.app, self.id, 'X');
    }

    fn save(&mut self, mode: SaveMode, origin: SaveOrigin) -> (SaveStart, Effects) {
        let mut effects = Effects::default();
        let start = trigger_save(&mut self.app, self.id, mode, origin, &mut effects);
        (start, effects)
    }

    fn save_anyway_on_degraded_store(&mut self) {
        let (first, _) = self.save(SaveMode::Normal, SaveOrigin::Interactive);
        assert_eq!(first, SaveStart::Refused, "the degraded gate asks first");
        let (second, mut effects) = self.save(SaveMode::Normal, SaveOrigin::Interactive);
        assert_eq!(second, SaveStart::InFlight);
        self.finish(&mut effects);
    }

    fn finish(&mut self, effects: &mut Effects) {
        let cmd = effects
            .cmds
            .drain(..)
            .find(|cmd| cmd.kind() == CmdKind::Save)
            .expect("a started save pushes its publish Cmd");
        let reply = cmd.run().expect("the publish Cmd replies");
        app::update(&mut self.app, reply, effects);
    }

    fn file(&self) -> Vec<u8> {
        self.mem.read(Path::new("/doc.md")).expect("read doc.md")
    }

    fn is_dirty(&self) -> bool {
        self.app.doc(self.id).expect("doc open").is_dirty()
    }

    fn siblings(&self) -> Vec<String> {
        self.mem
            .read_dir(Path::new("/"))
            .expect("list the directory")
            .into_iter()
            .map(|entry| entry.name)
            .filter(|name| name != "doc.md")
            .collect()
    }
}

#[test]
fn a_degraded_store_save_over_an_unchanged_file_publishes_without_a_conflict_copy() {
    let mut session = degraded_session_on_hello();
    session.type_x();

    session.save_anyway_on_degraded_store();

    assert_eq!(session.file(), b"Xhello");
    assert!(!session.is_dirty());
    assert!(session.siblings().is_empty(), "{:?}", session.siblings());
}

#[test]
fn a_degraded_store_save_refuses_a_file_that_changed_on_disk_and_leaves_it_untouched() {
    let mut session = degraded_session_on_hello();
    session.type_x();
    session
        .mem
        .save_atomic(Path::new("/doc.md"), b"changed elsewhere")
        .expect("external edit");

    session.save_anyway_on_degraded_store();

    assert_eq!(session.file(), b"changed elsewhere");
    assert!(session.is_dirty(), "the buffer keeps the unsaved words");
    assert_eq!(
        messages::newest_text(&session.app),
        Some(SAVE_REFUSED_DISK_CHANGED)
    );
    assert!(matches!(
        session.app.guard.as_ref().map(|prompt| &prompt.kind),
        Some(GuardKind::DiskConflict)
    ));
}

#[test]
fn save_anyway_after_a_refusal_overwrites_the_file_and_keeps_the_displaced_bytes() {
    let mut session = degraded_session_on_hello();
    session.type_x();
    session
        .mem
        .save_atomic(Path::new("/doc.md"), b"changed elsewhere")
        .expect("external edit");
    session.save_anyway_on_degraded_store();
    let mut effects = crate::find::test_support::press(
        &mut session.app,
        crate::find::test_support::char_key('s'),
    );
    session.finish(&mut effects);

    assert_eq!(session.file(), b"Xhello");
    assert!(!session.is_dirty());
    let kept: Vec<Vec<u8>> = session
        .siblings()
        .iter()
        .map(|name| {
            session
                .mem
                .read(&Path::new("/").join(name))
                .expect("read copy")
        })
        .collect();
    assert_eq!(kept, vec![b"changed elsewhere".to_vec()]);
}

#[test]
fn a_store_less_save_of_a_named_file_that_does_not_exist_yet_creates_it() {
    let mem = Arc::new(Mem::new());
    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::clone(&mem) as Arc<dyn Vfs + Send + Sync>;
    let path = crate::resolved::ResolvedPath::resolve(vfs.as_ref(), Path::new("/new.md"))
        .expect("the launch path resolves");
    let mut app = App::new(Buffer::new(""), Some(path), vfs, None);
    let id = app.active;
    crate::commands::edit::insert_char(&mut app, id, 'X');
    let mut effects = Effects::default();

    assert_eq!(
        trigger_save(
            &mut app,
            id,
            SaveMode::Normal,
            SaveOrigin::Interactive,
            &mut effects
        ),
        SaveStart::InFlight
    );
    let cmd = effects.cmds.drain(..).next().expect("the publish Cmd");
    let reply = cmd.run().expect("the publish Cmd replies");
    app::update(&mut app, reply, &mut effects);

    assert_eq!(mem.read(Path::new("/new.md")).unwrap(), b"X");
    assert!(!app.doc(id).unwrap().is_dirty());
}

impl Session {
    fn refused_by_a_disk_change(&mut self) {
        self.type_x();
        self.mem
            .save_atomic(Path::new("/doc.md"), b"changed elsewhere")
            .expect("external edit");
        self.save_anyway_on_degraded_store();
    }

    fn answer_prompt(&mut self, key: char) -> Effects {
        crate::find::test_support::press(&mut self.app, crate::find::test_support::char_key(key))
    }

    fn deliver_file_read(&mut self, effects: &mut Effects) {
        let cmd = effects
            .cmds
            .drain(..)
            .find(|cmd| cmd.kind() == CmdKind::ReadFile)
            .expect("discard reads the file off-thread");
        let reply = cmd.run().expect("the read Cmd replies");
        app::update(&mut self.app, reply, effects);
    }

    fn buffer(&self) -> String {
        self.app
            .doc(self.id)
            .expect("doc open")
            .buffer()
            .content()
            .to_string()
    }
}

#[test]
fn discard_on_a_degraded_store_replaces_the_buffer_with_the_disk_text_and_leaves_it_clean() {
    let mut session = degraded_session_on_hello();
    session.refused_by_a_disk_change();

    let mut effects = session.answer_prompt('d');
    session.deliver_file_read(&mut effects);

    assert_eq!(session.buffer(), "changed elsewhere");
    assert!(!session.is_dirty());
    assert!(session.app.guard.is_none());
    assert_eq!(session.file(), b"changed elsewhere");
    assert_eq!(
        messages::newest_text(&session.app),
        Some("disk changes adopted")
    );
}

#[test]
fn a_discard_on_a_degraded_store_is_one_undo_away_from_the_discarded_words() {
    let mut session = degraded_session_on_hello();
    session.refused_by_a_disk_change();
    let mut effects = session.answer_prompt('d');
    session.deliver_file_read(&mut effects);

    crate::commands::edit::undo(&mut session.app, session.id);

    assert_eq!(session.buffer(), "Xhello");
}

#[test]
fn merge_on_a_degraded_store_says_it_needs_the_store_and_keeps_the_prompt_open() {
    let mut session = degraded_session_on_hello();
    session.refused_by_a_disk_change();

    let effects = session.answer_prompt('m');

    assert!(effects.cmds.is_empty());
    assert_eq!(
        messages::newest_text(&session.app),
        Some(crate::merge::NEEDS_STORE_REASON)
    );
    assert!(matches!(
        session.app.guard.as_ref().map(|prompt| &prompt.kind),
        Some(GuardKind::DiskConflict)
    ));
    assert_eq!(session.buffer(), "Xhello");
}

#[test]
fn the_disk_conflict_prompt_on_a_degraded_store_does_not_offer_merge() {
    let mut session = degraded_session_on_hello();
    session.refused_by_a_disk_change();

    let prompt = session.app.guard.as_ref().expect("the prompt is open");
    let line: String = crate::footer_modes::guard_spans(&session.app, prompt)
        .iter()
        .map(|span| span.content.as_ref())
        .collect();

    assert!(line.contains("discard"), "{line}");
    assert!(!line.contains("merge"), "{line}");
}

impl Session {
    fn discard_refused_with(&mut self, effects: &mut Effects, expected: &str) {
        self.deliver_file_read(effects);
        assert_eq!(self.buffer(), "Xhello");
        assert!(self.is_dirty());
        assert_eq!(messages::newest_text(&self.app), Some(expected));
    }
}

#[test]
fn a_discard_read_that_arrives_after_an_edit_is_refused_and_keeps_the_buffer() {
    let mut session = degraded_session_on_hello();
    session.refused_by_a_disk_change();
    let mut effects = session.answer_prompt('d');
    session.type_x();

    let cmd = effects
        .cmds
        .drain(..)
        .find(|cmd| cmd.kind() == CmdKind::ReadFile)
        .expect("discard reads the file off-thread");
    let reply = cmd.run().expect("the read Cmd replies");
    app::update(&mut session.app, reply, &mut effects);

    assert_eq!(session.buffer(), "XXhello");
    assert_eq!(
        messages::newest_text(&session.app),
        Some(
            "discard cancelled — the document changed while the file was read; your words are kept"
        )
    );
}

#[test]
fn a_discard_read_that_arrives_while_a_save_is_in_flight_is_refused_and_keeps_the_buffer() {
    let mut session = degraded_session_on_hello();
    session.refused_by_a_disk_change();
    let mut effects = session.answer_prompt('d');
    let (start, _save_effects) = session.save(SaveMode::Force, SaveOrigin::Interactive);
    assert_eq!(start, SaveStart::InFlight);

    session.discard_refused_with(
        &mut effects,
        "discard cancelled — a save started while the file was read; your words are kept",
    );
}

#[test]
fn a_discard_read_that_fails_keeps_the_buffer_and_says_why() {
    let mut session = degraded_session_on_hello();
    session.refused_by_a_disk_change();
    let mut effects = session.answer_prompt('d');
    effects.cmds.clear();
    let version = session.app.doc(session.id).unwrap().buffer().version();

    app::update(
        &mut session.app,
        Msg::DiskTextRead {
            doc: session.id,
            version,
            result: Err(crate::runtime::CmdError::Refused("disk unreadable".into())),
        },
        &mut effects,
    );

    assert_eq!(session.buffer(), "Xhello");
    assert!(session.is_dirty());
    assert_eq!(
        messages::newest_text(&session.app),
        Some("discard failed: disk unreadable; your words are kept")
    );
}

#[test]
fn a_discard_read_of_an_emptied_file_is_refused_and_keeps_the_buffer() {
    let mut session = degraded_session_on_hello();
    session.refused_by_a_disk_change();
    session
        .mem
        .save_atomic(Path::new("/doc.md"), b"")
        .expect("external truncation");
    let mut effects = session.answer_prompt('d');

    session.discard_refused_with(
        &mut effects,
        "discard cancelled — the file on disk is much shorter than your document; your words are kept",
    );
}
