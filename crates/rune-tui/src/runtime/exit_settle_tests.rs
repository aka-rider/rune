#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use rune_core::buffer::Buffer;
use rune_vfs::{Mem, Vfs, VfsTestExt};

use crate::app::{self, App};
use crate::db::{Db, DbBridge};
use crate::document::{DocumentId, SavePhase};
use crate::keymap::{KeyCode, KeyInput, Mods};
use crate::runtime::effects::RedrawLatch;
use crate::runtime::pool::Pool;
use crate::runtime::{Cmd, CmdKind, Effects, Msg, PublishThreads, Sink, TransmitQueue, spawn_cmd};
use crate::save::{SaveMode, SaveOrigin, SaveStart};
use crate::term::DeadScreen;
use crate::workspace;

use super::settle_exit;

struct Session {
    app: App,
    bridge: Arc<DbBridge>,
    mem: Arc<Mem>,
    id: DocumentId,
}

fn session_on_hello() -> Session {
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
    let mut session = Session {
        app,
        bridge,
        mem,
        id,
    };
    session.settle_store();
    session
}

impl Session {
    fn settle_store(&mut self) {
        let mut effects = Effects::default();
        while !self.app.db_ops.is_empty() {
            let evt = self.bridge.wait_for_bootstrap_event(|_| true);
            app::update(&mut self.app, Msg::Db(evt), &mut effects);
        }
    }

    fn type_x(&mut self) {
        crate::commands::edit::insert_char(&mut self.app, self.id, 'X');
    }

    fn start_save(&mut self) {
        let mut effects = Effects::default();
        assert_eq!(
            crate::save::trigger_save(
                &mut self.app,
                self.id,
                SaveMode::Normal,
                SaveOrigin::Interactive,
                &mut effects
            ),
            SaveStart::InFlight
        );
    }

    fn prepare_ack_publish(&mut self) -> Cmd {
        let mut effects = Effects::default();
        while !self.app.db_ops.is_empty() {
            let evt = self.bridge.wait_for_bootstrap_event(|_| true);
            app::update(&mut self.app, Msg::Db(evt), &mut effects);
        }
        effects
            .cmds
            .into_iter()
            .find(|cmd| cmd.kind() == CmdKind::Save)
            .expect("the prepare ack spawns the publish Cmd")
    }

    fn quit(
        &mut self,
        channel: (Sender<Msg>, Receiver<Msg>),
        saves: &PublishThreads,
        render: &mut dyn FnMut(&mut App),
    ) -> Vec<String> {
        let (tx, rx) = channel;
        self.app.should_quit = true;
        let posts = crate::messages::posts(&self.app);
        settle_exit(&mut self.app, rx, &tx, saves, posts, render)
    }

    fn file(&self) -> Vec<u8> {
        self.mem.read(Path::new("/doc.md")).expect("read doc.md")
    }

    fn save_phase(&self) -> SavePhase {
        self.app.doc(self.id).expect("doc open").save_phase()
    }
}

fn bare_app() -> App {
    App::new(Buffer::new(""), None, Arc::new(Mem::new()), None)
}

fn quit_with_parked(app: &mut App, parked: Vec<Msg>) -> Vec<String> {
    let (tx, rx) = mpsc::channel();
    for msg in parked {
        tx.send(msg).expect("park the message in the channel");
    }
    let posts = crate::messages::posts(app);
    settle_exit(app, rx, &tx, &PublishThreads::default(), posts, &mut |_| {})
}

fn store_failure(error: &str) -> Msg {
    Msg::Db(rune_db::DbEvent::Err {
        id: u64::MAX,
        error: rune_db::DbFailure::new(rune_db::FailureKind::Io, error),
    })
}

#[test]
fn a_save_in_flight_at_quit_is_completed_before_exit() {
    let mut session = session_on_hello();
    session.type_x();
    session.start_save();

    let (tx, rx) = mpsc::channel();
    session.bridge.attach(tx.clone());
    let errors = session.quit((tx, rx), &PublishThreads::default(), &mut |_| {});

    assert_eq!(
        session.file(),
        b"Xhello",
        "the save the user asked for must reach the file even when the quit arrives mid-save"
    );
    assert!(matches!(session.save_phase(), SavePhase::Idle));
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn a_save_thread_that_finishes_after_the_wait_began_still_lands_its_reply() {
    let mut session = session_on_hello();
    session.type_x();
    session.start_save();
    let publish = session.prepare_ack_publish();
    let (gate, gated) = mpsc::channel::<()>();
    let held = Cmd::save(move || {
        gated.recv().ok()?;
        publish.run()
    });
    let (tx, rx) = mpsc::channel();
    session.bridge.attach(tx.clone());
    let saves = PublishThreads::default();
    saves.spawn(held, tx.clone());
    assert_eq!(
        session.file(),
        b"hello",
        "the publish has not run: the gate is shut"
    );

    let mut frames = 0;
    let errors = session.quit((tx, rx), &saves, &mut |_| {
        frames += 1;
        if frames == 1 {
            gate.send(()).expect("open the gate");
        }
    });

    assert_eq!(session.file(), b"Xhello");
    assert!(matches!(session.save_phase(), SavePhase::Idle));
    assert_eq!(saves.running(), 0);
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn input_while_quitting_is_answered_with_what_is_pending() {
    let mut session = session_on_hello();
    session.type_x();
    let (tx, rx) = mpsc::channel();
    let bridge = Arc::clone(&session.bridge);
    let mut frames: Vec<(String, usize)> = Vec::new();

    let errors = session.quit((tx.clone(), rx), &PublishThreads::default(), &mut |app| {
        let newest = crate::messages::newest(app).expect("a status is showing");
        frames.push((newest.text.clone(), newest.count.get()));
        if frames.len() == 1 {
            tx.send(Msg::Key(KeyInput {
                code: KeyCode::Char('c'),
                mods: Mods::NONE,
            }))
            .expect("deliver the key");
            bridge.attach(tx.clone());
        }
    });

    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        frames.get(1),
        Some(&(
            "quitting \u{2014} waiting for 1 recovery write; input is ignored until then"
                .to_string(),
            2
        )),
        "a key pressed while quitting must be answered on screen, not dropped: {frames:?}"
    );
}

#[test]
fn a_save_that_can_never_finish_is_reported_not_waited_on_forever() {
    let mut app = bare_app();
    let id = app.active;
    let (version, content) = {
        let doc = app.doc(id).expect("doc open");
        (doc.buffer().version(), Arc::from(doc.buffer().content()))
    };
    app.doc_mut(id)
        .expect("doc open")
        .begin_save(version, content);

    let errors = quit_with_parked(&mut app, Vec::new());

    assert!(
        matches!(errors.as_slice(), [only] if only.ends_with("the save did not finish before quit")),
        "{errors:?}"
    );
}

#[test]
fn a_late_save_failure_is_reported_at_exit() {
    let mut app = bare_app();
    let id = app.active;
    let (version, content) = {
        let doc = app.doc(id).expect("doc open");
        (doc.buffer().version(), Arc::from(doc.buffer().content()))
    };
    let ticket = app
        .doc_mut(id)
        .expect("doc open")
        .begin_save(version, content);

    let errors = quit_with_parked(
        &mut app,
        vec![Msg::SaveDone {
            id,
            ticket,
            version,
            result: Err(crate::runtime::CmdError::Refused("disk full".to_string())),
            detail: crate::runtime::SaveOutcomeDetail {
                durable: true,
                stray_temp: None,
                race: None,
            },
        }],
    );

    assert_eq!(errors, ["save failed: disk full"]);
}

#[test]
fn a_store_failure_that_lands_during_shutdown_is_reported_not_discarded() {
    let mut app = bare_app();

    let errors = quit_with_parked(&mut app, vec![store_failure("disk full")]);

    assert_eq!(errors, ["recovery disabled: disk full"]);
}

#[test]
fn a_failure_repeating_an_already_seen_error_is_still_reported_at_exit() {
    let mut app = bare_app();
    crate::messages::error(&mut app, "recovery disabled: disk full");

    let errors = quit_with_parked(&mut app, vec![store_failure("disk full")]);

    assert_eq!(errors, ["recovery disabled: disk full"]);
}

#[test]
fn an_error_already_on_screen_before_the_quit_is_not_reported_again() {
    let mut app = bare_app();
    crate::messages::error(&mut app, "recovery disabled: disk full");

    assert!(quit_with_parked(&mut app, Vec::new()).is_empty());
}

struct InFlightFileOp {
    app: App,
    mem: Arc<Mem>,
    held: Option<Cmd>,
    gate: mpsc::Sender<()>,
}

type GatedRun = Box<dyn FnOnce() -> Option<Msg> + Send>;

fn gate_cmd(app: App, mem: Arc<Mem>, op: Cmd, wrap: fn(GatedRun) -> Cmd) -> InFlightFileOp {
    let (gate, gated) = mpsc::channel::<()>();
    let held = wrap(Box::new(move || {
        gated.recv().ok()?;
        op.run()
    }));
    InFlightFileOp {
        app,
        mem,
        held: Some(held),
        gate,
    }
}

fn app_on(mem: &Arc<Mem>, path: &str) -> App {
    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::clone(mem) as Arc<dyn Vfs + Send + Sync>;
    let launch = crate::resolved::ResolvedPath::resolve(vfs.as_ref(), Path::new(path))
        .expect("the launch path resolves");
    App::new(Buffer::new("hello"), Some(launch), vfs, None)
}

fn storeless_rename_in_flight() -> InFlightFileOp {
    let mem = Arc::new(Mem::new());
    mem.save_atomic(Path::new("/old.md"), b"hello")
        .expect("seed old.md");
    let mut app = app_on(&mem, "/old.md");
    app.title.set_text("new.md");
    let mut effects = Effects::default();
    assert_eq!(
        crate::rename::begin(&mut app, &mut effects),
        crate::rename::Commit::Accepted
    );
    let rename = effects
        .cmds
        .into_iter()
        .find(|cmd| cmd.kind() == CmdKind::Rename)
        .expect("a store-less rename runs as a Cmd");
    gate_cmd(app, mem, rename, Cmd::rename)
}

fn trash_in_flight() -> InFlightFileOp {
    let mem = Arc::new(Mem::new());
    mem.save_atomic(Path::new("/doc.md"), b"hello")
        .expect("seed doc.md");
    let mut app = app_on(&mem, "/doc.md");
    let mut effects = Effects::default();
    crate::trash::confirm(&mut app, "/doc.md".into(), &mut effects);
    let trash = effects
        .cmds
        .into_iter()
        .find(|cmd| cmd.kind() == CmdKind::Trash)
        .expect("a trash runs as a Cmd");
    gate_cmd(app, mem, trash, Cmd::trash)
}

impl InFlightFileOp {
    fn quit(&mut self, on_first_frame: impl FnOnce(&Mem)) -> Vec<String> {
        let (tx, rx) = mpsc::channel();
        let saves = PublishThreads::default();
        let pool = Pool::new(1, tx.clone());
        let held = self.held.take().expect("quit once");
        spawn_cmd(held, tx.clone(), &saves, &pool);
        self.app.should_quit = true;
        let posts = crate::messages::posts(&self.app);
        let mut on_first_frame = Some(on_first_frame);
        let mem = Arc::clone(&self.mem);
        let gate = self.gate.clone();
        settle_exit(&mut self.app, rx, &tx, &saves, posts, &mut |_| {
            if let Some(act) = on_first_frame.take() {
                act(&mem);
                gate.send(()).expect("open the gate");
            }
        })
    }
}

#[test]
fn a_store_less_rename_in_flight_at_quit_is_completed_before_exit() {
    let mut session = storeless_rename_in_flight();

    let errors = session.quit(|_| {});

    assert_eq!(
        session.mem.read(Path::new("/new.md")).expect("read new.md"),
        b"hello",
        "the rename the user asked for must land even when the quit arrives mid-rename"
    );
    assert!(!session.app.rename.in_flight());
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn a_store_less_rename_that_fails_during_quit_is_reported() {
    let mut session = storeless_rename_in_flight();

    let errors = session.quit(|mem| mem.remove(Path::new("/old.md")).expect("remove old.md"));

    assert!(
        matches!(errors.as_slice(), [only] if only.starts_with("could not rename old.md")),
        "{errors:?}"
    );
}

#[test]
fn a_trash_in_flight_at_quit_is_completed_before_exit() {
    let mut session = trash_in_flight();

    let errors = session.quit(|_| {});

    assert!(
        session.mem.read(Path::new("/doc.md")).is_err(),
        "the trash the user confirmed must land even when the quit arrives mid-trash"
    );
    assert!(!session.app.trash.in_flight());
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn a_trash_that_fails_during_quit_is_reported() {
    let mut session = trash_in_flight();

    let errors = session.quit(|mem| mem.remove(Path::new("/doc.md")).expect("remove doc.md"));

    assert!(
        matches!(errors.as_slice(), [only] if only.starts_with("trash failed")),
        "{errors:?}"
    );
}

#[test]
fn a_dead_terminal_does_not_stop_the_batch_it_cut_short_from_settling_quit() {
    let mut session = session_on_hello();
    session.type_x();
    session.start_save();
    let publish = session.prepare_ack_publish();
    let (tx, rx) = mpsc::channel();
    session.bridge.attach(tx.clone());
    let saves = PublishThreads::default();
    saves.spawn(publish, tx.clone());
    let copy = Msg::Key(KeyInput {
        code: KeyCode::Char('c'),
        mods: Mods {
            sup: true,
            ..Mods::NONE
        },
    });
    let mut batch = vec![copy];
    loop {
        let msg = rx.recv().expect("the publish thread replies and exits");
        let exited = matches!(msg, Msg::PublishThreadExited { .. });
        batch.push(msg);
        if exited {
            break;
        }
    }
    let mut sink = Sink {
        guard: DeadScreen,
        transmits: TransmitQueue::default(),
        redraw: RedrawLatch::default(),
        pool: Pool::new(1, tx.clone()),
    };

    let turned = crate::runtime::run_loop::turn(&mut session.app, batch, &mut sink, &tx, &saves);

    assert!(turned.is_err(), "the copy's write to a dead terminal fails");
    assert_eq!(
        saves.running(),
        0,
        "the exit message sat behind the failed write in the same batch and must still be applied"
    );
    let errors = session.quit((tx, rx), &saves, &mut |_| {});
    assert_eq!(session.file(), b"Xhello");
    assert!(matches!(session.save_phase(), SavePhase::Idle));
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn an_external_open_in_flight_at_quit_is_waited_for_and_named() {
    let mut app = bare_app();
    let (tx, rx) = mpsc::channel();
    let (gate, gated) = mpsc::channel::<()>();
    let opens = PublishThreads::default();
    opens.spawn(
        Cmd::open_external(move || {
            gated.recv().ok()?;
            Some(Msg::Posted {
                severity: crate::messages::Severity::Warn,
                text: "could not open the link".to_string(),
            })
        }),
        tx.clone(),
    );
    app.should_quit = true;
    let posts = crate::messages::posts(&app);
    let mut frames = Vec::new();

    let errors = settle_exit(&mut app, rx, &tx, &opens, posts, &mut |app| {
        frames.push(crate::messages::newest_text(app).map(str::to_string));
        if frames.len() == 1 {
            gate.send(()).expect("open the gate");
        }
    });

    assert_eq!(
        frames.first().cloned().flatten().as_deref(),
        Some("quitting \u{2014} waiting for 1 external open; input is ignored until then")
    );
    assert_eq!(
        errors,
        ["could not open the link"],
        "the late warning must reach the exit report"
    );
}
