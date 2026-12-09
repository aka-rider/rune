#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc;

use rune_core::buffer::Buffer;
use rune_vfs::{Mem, Vfs, VfsTestExt};

use crate::app::{self, App};
use crate::db::{Db, DbBridge};
use crate::document::{DocumentId, SavePhase};
use crate::keymap::{KeyCode, KeyInput, Mods};
use crate::runtime::effects::RedrawLatch;
use crate::runtime::pool::Pool;
use crate::runtime::{
    Cmd, CmdKind, Delivery, Effects, LoopRx, LoopTx, Msg, PublishThreads, QuitSignal, Sink,
    TransmitQueue,
};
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
        channel: (LoopTx, LoopRx),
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
    let (tx, rx) = crate::runtime::loop_channel(None);
    for msg in parked {
        assert_eq!(
            tx.send(msg),
            Delivery::Queued,
            "park the message in the channel"
        );
    }
    let posts = crate::messages::posts(app);
    settle_exit(app, rx, &tx, &PublishThreads::default(), posts, &mut |_| {})
}

fn assert_reported_but_not_kept(errors: &[String], line: &str) {
    assert!(
        matches!(errors, [first, kept] if first == line
            && kept.contains("could not be kept for the next launch")),
        "a store-less exit must report the line and say it is not kept: {errors:?}"
    );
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

    let (tx, rx) = crate::runtime::loop_channel(None);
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
    let (tx, rx) = crate::runtime::loop_channel(None);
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
fn quit_waits_for_a_publish_thread_that_has_nothing_left_to_publish() {
    let mut app = bare_app();
    let (tx, rx) = crate::runtime::loop_channel(None);
    let (gate, gated) = mpsc::channel::<()>();
    let saves = PublishThreads::default();
    saves.spawn(
        Cmd::save(move || {
            gated.recv().ok()?;
            None
        }),
        tx.clone(),
    );
    app.should_quit = true;
    let posts = crate::messages::posts(&app);
    let mut statuses = Vec::new();

    let errors = settle_exit(&mut app, rx, &tx, &saves, posts, &mut |app| {
        statuses.push(crate::messages::newest_text(app).map(str::to_string));
        if statuses.len() == 1 {
            gate.send(()).expect("open the gate");
        }
    });

    assert_eq!(saves.running(), 0);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        statuses.first(),
        Some(&Some(
            "quitting \u{2014} waiting for 1 background task; input is ignored until then"
                .to_string()
        ))
    );
}

#[test]
fn input_while_quitting_is_answered_with_what_is_pending() {
    let mut session = session_on_hello();
    session.type_x();
    let (tx, rx) = crate::runtime::loop_channel(None);
    let bridge = Arc::clone(&session.bridge);
    let mut frames: Vec<(String, usize)> = Vec::new();

    let errors = session.quit((tx.clone(), rx), &PublishThreads::default(), &mut |app| {
        let newest = crate::messages::newest(app).expect("a status is showing");
        frames.push((newest.text.clone(), newest.count.get()));
        match frames.len() {
            1 => assert_eq!(
                tx.send(Msg::Key(KeyInput {
                    code: KeyCode::Char('c'),
                    mods: Mods::NONE,
                })),
                Delivery::Queued
            ),
            2 => bridge.attach(tx.clone()),
            _ => {}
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
        matches!(errors.as_slice(), [only, _kept] if only.ends_with("the save did not finish before quit")),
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

    assert_reported_but_not_kept(&errors, "save failed: disk full");
}

#[test]
fn a_store_failure_that_lands_during_shutdown_is_reported_not_discarded() {
    let mut app = bare_app();

    let errors = quit_with_parked(&mut app, vec![store_failure("disk full")]);

    assert_reported_but_not_kept(&errors, "recovery disabled: disk full");
}

#[test]
fn a_failure_repeating_an_already_seen_error_is_still_reported_at_exit() {
    let mut app = bare_app();
    crate::messages::error(&mut app, "recovery disabled: disk full");

    let errors = quit_with_parked(&mut app, vec![store_failure("disk full")]);

    assert_reported_but_not_kept(&errors, "recovery disabled: disk full");
}

#[test]
fn an_error_already_on_screen_before_the_quit_is_not_reported_again() {
    let mut app = bare_app();
    crate::messages::error(&mut app, "recovery disabled: disk full");

    assert!(quit_with_parked(&mut app, Vec::new()).is_empty());
}

#[test]
fn a_dead_terminal_does_not_stop_the_batch_it_cut_short_from_settling_quit() {
    let mut session = session_on_hello();
    session.type_x();
    session.start_save();
    let publish = session.prepare_ack_publish();
    let (tx, rx) = crate::runtime::loop_channel(None);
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
fn quit_does_not_wait_for_an_external_open_that_never_finishes() {
    let mut app = bare_app();
    let (tx, rx) = crate::runtime::loop_channel(None);
    let (gate, gated) = mpsc::channel::<()>();
    let opens = PublishThreads::default();
    let pool = Pool::new(1, tx.clone());
    crate::runtime::spawn_cmd(
        Cmd::open_external(move || {
            gated.recv().ok()?;
            None
        }),
        tx.clone(),
        &opens,
        &pool,
    );
    app.should_quit = true;
    let posts = crate::messages::posts(&app);

    let errors = settle_exit(&mut app, rx, &tx, &opens, posts, &mut |_| {});

    assert!(errors.is_empty(), "{errors:?}");
    drop(gate);
}

fn quit_while_a_save_hangs(
    session: &mut Session,
    before_quit: &[QuitSignal],
    while_waiting: &[QuitSignal],
) -> (usize, Vec<String>) {
    session.type_x();
    session.start_save();
    let publish = session.prepare_ack_publish();
    let (gate, gated) = mpsc::channel::<()>();
    let (tx, rx) = crate::runtime::loop_channel(None);
    session.bridge.attach(tx.clone());
    let saves = PublishThreads::default();
    saves.spawn(
        Cmd::save(move || {
            gated.recv().ok()?;
            publish.run()
        }),
        tx.clone(),
    );
    for signal in before_quit {
        app::update(
            &mut session.app,
            Msg::Signal(*signal),
            &mut Effects::default(),
        );
    }
    let mut waits = 0;
    let mut pending = while_waiting.iter();
    let mut gate = Some(gate);
    let errors = session.quit((tx.clone(), rx), &saves, &mut |app| {
        if crate::messages::newest_text(app)
            .is_some_and(|text| text.starts_with("quitting \u{2014} waiting"))
        {
            waits += 1;
            match pending.next() {
                Some(signal) => assert_eq!(tx.send(Msg::Signal(*signal)), Delivery::Queued),
                None => {
                    if let Some(gate) = gate.take() {
                        gate.send(()).expect("release the save");
                    }
                }
            }
        }
    });
    (waits, errors)
}

fn assert_forced_exit_names_the_save(errors: &[String]) {
    assert!(
        errors
            .iter()
            .any(|line| line.ends_with("doc.md: the save did not finish before quit")),
        "{errors:?}"
    );
    assert!(
        errors.iter().any(|line| line.starts_with("forced exit")),
        "{errors:?}"
    );
}

#[test]
fn a_second_terminate_while_waiting_forces_the_exit_and_names_the_unfinished_save() {
    let mut session = session_on_hello();

    let (waits, errors) = quit_while_a_save_hangs(
        &mut session,
        &[],
        &[QuitSignal::Terminate, QuitSignal::Terminate],
    );

    assert_eq!(
        waits, 2,
        "the first terminate keeps waiting, the second one ends the wait"
    );
    assert_forced_exit_names_the_save(&errors);
    assert_eq!(session.file(), b"hello");
}

#[test]
fn a_terminate_that_began_the_quit_makes_the_next_terminate_a_forced_exit() {
    let mut session = session_on_hello();

    let (waits, errors) = quit_while_a_save_hangs(
        &mut session,
        &[QuitSignal::Terminate],
        &[QuitSignal::Terminate],
    );

    assert_eq!(waits, 1);
    assert_forced_exit_names_the_save(&errors);
}

#[test]
fn a_hangup_followed_by_a_terminate_keeps_waiting_for_the_save() {
    let mut session = session_on_hello();

    let (waits, errors) = quit_while_a_save_hangs(
        &mut session,
        &[],
        &[QuitSignal::Hangup, QuitSignal::Terminate],
    );

    assert!(waits >= 3, "the wait outlived both signals: {waits}");
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(session.file(), b"Xhello");
}

#[test]
fn hangups_after_a_key_quit_never_force_the_exit() {
    let mut session = session_on_hello();

    let (waits, errors) =
        quit_while_a_save_hangs(&mut session, &[], &[QuitSignal::Hangup, QuitSignal::Hangup]);

    assert!(waits >= 3, "the wait outlived both signals: {waits}");
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(session.file(), b"Xhello");
}

#[test]
fn a_journal_write_that_fails_behind_the_forcing_terminate_is_still_healed() {
    let mut session = session_on_hello();
    session.type_x();
    let write = session
        .app
        .db_ops
        .iter()
        .find(|(_, op)| op.write_token.is_some())
        .map(|(id, _)| *id)
        .expect("typing enqueues a journal write");
    app::update(
        &mut session.app,
        Msg::Signal(QuitSignal::Terminate),
        &mut Effects::default(),
    );
    let (tx, rx) = crate::runtime::loop_channel(None);
    assert_eq!(
        tx.send(Msg::Signal(QuitSignal::Terminate)),
        Delivery::Queued
    );
    assert_eq!(
        tx.send(Msg::Db(rune_db::DbEvent::Err {
            id: write,
            error: rune_db::DbFailure::new(rune_db::FailureKind::Busy, "database is busy"),
        })),
        Delivery::Queued
    );

    let errors = session.quit((tx, rx), &PublishThreads::default(), &mut |_| {});

    assert!(
        errors.iter().any(|line| line.starts_with("forced exit")),
        "{errors:?}"
    );
    assert!(crate::db_enqueue::documents_with_lagging_journal(&session.app).is_empty());
}
