//! Undo history outlives the process: a document reopened by a brand-new
//! session (the previous one dead) steps back through the dead session's
//! edits one at a time. Driven through `rune_fuzz::Session`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod db_wiring_common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rune_fuzz::Session;
use rune_tui::db::Db;
use rune_tui::keymap::{KeyCode, KeyInput, Mods};
use rune_vfs::{Mem, Vfs, VfsTestExt};

use db_wiring_common::{publish, restarted_store_at, store_at, temp_db_dir};

const DOC: &str = "/doc.md";

const fn chord(code: KeyCode, shift: bool) -> KeyInput {
    KeyInput {
        code,
        mods: Mods {
            shift,
            alt: false,
            ctrl: false,
            sup: true,
        },
    }
}

const END: KeyInput = KeyInput {
    code: KeyCode::End,
    mods: Mods::NONE,
};
const SAVE: KeyInput = chord(KeyCode::Char('s'), false);
const UNDO: KeyInput = chord(KeyCode::Char('z'), false);
const REDO: KeyInput = chord(KeyCode::Char('z'), true);

struct Run {
    mem: Arc<Mem>,
    vfs: Arc<dyn Vfs + Send + Sync>,
    db_path: PathBuf,
    session: Session,
}

impl Run {
    fn first_launch(label: &str, initial: &[u8]) -> Run {
        let db_path = temp_db_dir(label).join("rune-v1.db");
        let mem = Arc::new(Mem::new());
        publish(mem.as_ref(), Path::new(DOC), initial);
        let vfs: Arc<dyn Vfs + Send + Sync> = Arc::clone(&mem) as Arc<dyn Vfs + Send + Sync>;
        let (store, bridge) = store_at(&db_path, Arc::clone(&vfs));
        let session = Session::open_with_db(DOC, Arc::clone(&mem), Db::new(store, bridge, false));
        Run {
            mem,
            vfs,
            db_path,
            session,
        }
    }

    fn content(&mut self) -> String {
        self.session.snapshot().content
    }

    fn focus_draft(&mut self) {
        let app = self.session.app_mut();
        let draft = app
            .documents
            .iter()
            .find_map(|(&id, doc)| doc.path().is_none().then_some(id))
            .expect("the session holds a draft");
        rune_tui::workspace::switch_to(app, draft);
        app.active_doc_mut().focused = true;
    }

    fn probe_disk(&mut self) {
        let app = self.session.app_mut();
        let doc = app.active;
        let draft = app
            .documents
            .iter()
            .find_map(|(&id, doc)| doc.path().is_none().then_some(id))
            .expect("the session holds a draft");
        rune_tui::workspace::switch_to(app, draft);
        rune_tui::workspace::switch_to(app, doc);
        self.settle();
    }

    fn settle(&mut self) {
        assert!(self.session.deliver_db_all().is_none());
    }

    fn type_at_end(&mut self, text: &str) {
        assert!(self.session.key(END).is_none());
        assert!(self.session.type_(text).is_none());
        self.settle();
    }

    fn save(&mut self) {
        assert!(self.session.key(SAVE).is_none());
        self.settle();
        assert!(self.session.deliver().is_none());
        self.settle();
    }

    fn press(&mut self, key: KeyInput) {
        assert!(self.session.key(key).is_none());
        self.settle();
    }

    fn undo(&mut self) {
        self.press(UNDO);
    }

    fn redo(&mut self) {
        self.press(REDO);
    }

    fn assert_nothing_to_undo(&mut self) {
        self.undo();
        assert_eq!(
            rune_tui::messages::newest_text(self.session.app()),
            Some("nothing to undo")
        );
    }

    fn assert_nothing_to_redo(&mut self) {
        self.redo();
        assert_eq!(
            rune_tui::messages::newest_text(self.session.app()),
            Some("nothing to redo")
        );
    }

    /// The process ends: the store drains its writer, the session is gone,
    /// and a brand-new session opens the same document on the same
    /// database with every earlier session reported dead.
    fn restart(self) -> Run {
        let Run {
            mem,
            vfs,
            db_path,
            mut session,
        } = self;
        session
            .app_mut()
            .db
            .take()
            .expect("session has a store")
            .shutdown();
        drop(session);
        let (store, bridge) = restarted_store_at(&db_path, Arc::clone(&vfs));
        let mut session =
            Session::open_with_db(DOC, Arc::clone(&mem), Db::new(store, bridge, false));
        assert!(session.deliver_db_all().is_none());
        Run {
            mem,
            vfs,
            db_path,
            session,
        }
    }
}

#[test]
fn saved_edits_undo_step_by_step_after_a_restart_and_redo_back() {
    let mut run = Run::first_launch("restart-undo-saved", b"base");
    for part in ["1", "2", "3"] {
        run.type_at_end(part);
        run.save();
    }
    assert_eq!(run.content(), "base123");

    let mut run = run.restart();
    assert_eq!(run.content(), "base123");

    for expected in ["base12", "base1", "base"] {
        run.undo();
        assert_eq!(run.content(), expected);
    }
    run.assert_nothing_to_undo();

    for expected in ["base1", "base12", "base123"] {
        run.redo();
        assert_eq!(run.content(), expected);
    }
    run.assert_nothing_to_redo();
}

#[test]
fn unsaved_edits_survive_a_crash_and_undo_step_back_to_the_disk_text() {
    let mut run = Run::first_launch("restart-undo-crash", b"base");
    for part in ["1", "2", "3"] {
        run.type_at_end(part);
    }
    assert_eq!(
        run.mem.read(Path::new(DOC)).expect("file"),
        b"base",
        "the crashed session never saved"
    );

    let mut run = run.restart();
    assert_eq!(run.content(), "base123");
    assert!(run.session.app().active_doc().is_dirty());

    for expected in ["base12", "base1", "base"] {
        run.undo();
        assert_eq!(run.content(), expected);
    }
    run.assert_nothing_to_undo();
}

#[test]
fn an_outside_change_between_runs_shows_the_disk_text_and_undoes_to_the_last_saved_text() {
    let mut run = Run::first_launch("restart-undo-outside", b"base");
    for part in ["1", "2"] {
        run.type_at_end(part);
        run.save();
    }

    run.mem
        .save_atomic(Path::new(DOC), b"changed outside")
        .expect("outside change");
    let mut run = run.restart();
    assert_eq!(run.content(), "changed outside");
    assert!(!run.session.app().active_doc().is_dirty());

    run.undo();
    assert_eq!(run.content(), "base12");
    run.undo();
    assert_eq!(run.content(), "base1");
    run.undo();
    assert_eq!(run.content(), "base");
    run.assert_nothing_to_undo();
}

#[test]
fn groups_are_identical_after_a_restart() {
    let mut run = Run::first_launch("restart-undo-groups", b"base");
    run.type_at_end("foo bar");
    assert_eq!(run.content(), "basefoo bar");

    let mut run = run.restart();
    assert_eq!(run.content(), "basefoo bar");

    run.undo();
    assert_eq!(run.content(), "basefoo");
    run.undo();
    assert_eq!(run.content(), "base");
    run.assert_nothing_to_undo();
}

#[test]
fn a_recovered_drafts_undo_position_is_durable_so_it_resumes_after_another_restart() {
    let mut run = Run::first_launch("restart-undo-draft", b"base");
    run.focus_draft();
    for part in ["a", "b", "c"] {
        run.type_at_end(part);
    }
    run.undo();
    assert_eq!(run.content(), "ab");

    let mut run = run.restart();
    run.focus_draft();
    assert_eq!(run.content(), "ab");
    run.undo();
    assert_eq!(run.content(), "a");

    let mut run = run.restart();
    run.focus_draft();
    assert_eq!(run.content(), "a");

    for expected in ["ab", "abc"] {
        run.redo();
        assert_eq!(run.content(), expected);
    }
    run.assert_nothing_to_redo();

    for expected in ["ab", "a", ""] {
        run.undo();
        assert_eq!(run.content(), expected);
    }
    run.assert_nothing_to_undo();
}

#[test]
fn typing_after_an_undo_stays_its_own_group_after_a_restart() {
    let mut run = Run::first_launch("restart-undo-seal", b"base");
    run.type_at_end("foo bar");
    run.undo();
    assert_eq!(run.content(), "basefoo");
    assert!(run.session.type_("x").is_none());
    run.settle();
    assert_eq!(run.content(), "basefoox");

    let mut run = run.restart();
    assert_eq!(run.content(), "basefoox");

    run.undo();
    assert_eq!(run.content(), "basefoo");
    run.undo();
    assert_eq!(run.content(), "base");
    run.assert_nothing_to_undo();
}

#[test]
fn a_recovered_files_undo_position_is_durable_so_it_resumes_after_another_restart() {
    let mut run = Run::first_launch("restart-undo-file-twice", b"base");
    for part in ["1", "2", "3"] {
        run.type_at_end(part);
    }
    run.undo();
    assert_eq!(run.content(), "base12");

    let mut run = run.restart();
    assert_eq!(run.content(), "base12");
    run.undo();
    assert_eq!(run.content(), "base1");

    let mut run = run.restart();
    assert_eq!(run.content(), "base1");

    for expected in ["base12", "base123"] {
        run.redo();
        assert_eq!(run.content(), expected);
    }
    run.assert_nothing_to_redo();

    for expected in ["base12", "base1", "base"] {
        run.undo();
        assert_eq!(run.content(), expected);
    }
    run.assert_nothing_to_undo();
}

#[test]
fn undoing_back_to_the_saved_text_after_a_restart_over_a_changed_file_survives_another_restart() {
    let mut run = Run::first_launch("restart-undo-over-changed", b"base");
    run.type_at_end("1");

    run.mem
        .save_atomic(Path::new(DOC), b"changed outside")
        .expect("outside change");
    let mut run = run.restart();
    assert_eq!(run.content(), "base1");
    run.undo();
    assert_eq!(run.content(), "base");

    let mut run = run.restart();
    assert_eq!(run.content(), "base");
    run.redo();
    assert_eq!(run.content(), "base1");
}

#[test]
fn a_launch_that_keeps_the_buffer_over_a_changed_file_says_so_and_claims_no_unsaved_changes() {
    let mut run = Run::first_launch("restart-undo-third-launch", b"base");
    run.type_at_end("1");
    run.mem
        .save_atomic(Path::new(DOC), b"changed outside")
        .expect("outside change");
    let mut run = run.restart();
    run.undo();

    let mut run = run.restart();

    assert_eq!(run.content(), "base");
    assert_eq!(
        run.session.app().active_doc().last_sync,
        Some(rune_db::SyncKind::DiskAhead)
    );
    let log = rune_tui::messages::log_text(run.session.app());
    assert!(
        log.contains("the file changed on disk \u{2014} your version is kept"),
        "{log}"
    );
    assert!(!log.contains("recovered unsaved changes"), "{log}");
    assert!(!log.contains("much shorter"), "{log}");
}

#[test]
fn a_change_seen_by_a_probe_and_undone_past_is_shown_by_the_next_launch_with_the_dropped_redo_disclosed()
 {
    let mut run = Run::first_launch("restart-undo-probe-seen", b"base");
    run.type_at_end("1");
    let mut run = run.restart();
    assert_eq!(run.content(), "base1");
    run.mem
        .save_atomic(Path::new(DOC), b"changed outside")
        .expect("outside change");
    run.probe_disk();
    run.undo();
    assert_eq!(run.content(), "base");

    let mut run = run.restart();

    assert_eq!(run.content(), "changed outside");
    let log = rune_tui::messages::log_text(run.session.app());
    assert!(
        log.contains("changed on disk \u{2014} showing the new version"),
        "{log}"
    );
    assert!(log.contains("earlier redo steps no longer apply"), "{log}");
}
