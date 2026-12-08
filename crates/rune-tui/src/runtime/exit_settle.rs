use std::sync::mpsc::Receiver;
use std::thread::{self, JoinHandle};

use crate::app::App;

use super::{Effects, Msg};

pub fn join_save_handles(app: &mut App, rx: &Receiver<Msg>, handles: &mut Vec<JoinHandle<()>>) {
    while !handles.is_empty() {
        settle_pending_replies(app, rx);
        let (finished, still_running): (Vec<_>, Vec<_>) = std::mem::take(handles)
            .into_iter()
            .partition(JoinHandle::is_finished);
        *handles = still_running;
        for handle in finished {
            let _ = handle.join();
        }
        if !handles.is_empty() {
            thread::yield_now();
        }
    }
    settle_pending_replies(app, rx);
    settle_journals(app, rx);
}

// A journal write queued before the quit can still fail after the run loop
// stopped listening, and only its reply says which documents now lag. So:
// hear every in-flight journal reply, queue the whole-content bridge for each
// lagging document, hear those replies too, and name whatever is still behind
// together with why the last write failed.
fn settle_journals(app: &mut App, rx: &Receiver<Msg>) {
    await_journal_replies(app, rx);
    crate::db_enqueue::heal_journals_for_exit(app);
    let heal_failures = await_journal_replies(app, rx);
    for id in crate::db_enqueue::documents_with_lagging_journal(app) {
        let name = app
            .doc(id)
            .map_or_default(|doc| doc.file_name().to_string());
        crate::messages::error(
            app,
            format!(
                "{name}: recovery could not record your last change ({}); the next launch may restore older text",
                heal_failures.join("; ")
            ),
        );
    }
}

fn await_journal_replies(app: &mut App, rx: &Receiver<Msg>) -> Vec<String> {
    let mut effects = Effects::default();
    let mut failures = Vec::new();
    while app.db_ops.values().any(|op| op.write_token.is_some()) {
        let Ok(msg) = rx.recv() else {
            failures.push("the store stopped replying".to_string());
            break;
        };
        if let Msg::Db(rune_db::DbEvent::Err { error, .. }) = &msg {
            failures.push(error.message.clone());
        }
        apply_reply(app, msg, &mut effects);
    }
    failures
}

pub(crate) fn report_unseen_errors(app: &App, posts_on_screen: u64) {
    for text in crate::messages::errors_since(app, posts_on_screen) {
        eprintln!("rune: {text}");
    }
}

pub(crate) fn settle_pending_replies(app: &mut App, rx: &Receiver<Msg>) {
    let mut effects = Effects::default();
    while let Ok(msg) = rx.try_recv() {
        apply_reply(app, msg, &mut effects);
    }
}

fn apply_reply(app: &mut App, msg: Msg, effects: &mut Effects) {
    match msg {
        Msg::MaterializeVfsDone {
            id,
            ticket,
            db_id,
            seq,
            content,
            outcome,
        } => {
            crate::materialize_ack::handle_materialize_vfs_done(
                app, id, ticket, db_id, seq, &content, outcome,
            );
        }
        Msg::SaveDone {
            id,
            ticket,
            version,
            result,
            detail,
        } => {
            crate::materialize_ack::handle_save_done(app, id, ticket, version, result, detail);
        }
        Msg::RenameDone { generation, result } => {
            crate::rename::handle_rename_done(app, generation, result, effects);
        }
        Msg::TrashDone {
            generation,
            path,
            result,
        } => {
            crate::trash::handle_trash_done(app, generation, &path, result, effects);
        }
        Msg::Db(evt) => crate::db_dispatch::handle_db_event(app, evt, effects),
        Msg::Posted { severity, text } => crate::messages::post(app, severity, text),
        _ => {}
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::mpsc;

    use rune_core::buffer::Buffer;
    use rune_vfs::{Mem, Vfs, VfsTestExt};

    use crate::app::{self, App};
    use crate::db::{Db, DbBridge};
    use crate::document::SavePhase;
    use crate::runtime::{CmdKind, Effects, Msg};
    use crate::save::{SaveMode, SaveOrigin, SaveStart};
    use crate::workspace;

    use super::{join_save_handles, settle_pending_replies};

    fn drain_db_ops(app: &mut App, bridge: &DbBridge, effects: &mut Effects) {
        while !app.db_ops.is_empty() {
            let evt = bridge.wait_for_bootstrap_event(|_| true);
            app::update(app, Msg::Db(evt), effects);
        }
    }

    #[test]
    fn a_discard_quit_settles_an_undelivered_materialize_reply_before_exit() {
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
        drain_db_ops(&mut app, &bridge, &mut effects);
        crate::commands::edit::insert_char(&mut app, id, 'X');
        assert_eq!(
            crate::save::trigger_save(
                &mut app,
                id,
                SaveMode::Normal,
                SaveOrigin::Interactive,
                &mut effects
            ),
            SaveStart::InFlight
        );
        drain_db_ops(&mut app, &bridge, &mut effects);
        let vfs_cmd = effects
            .cmds
            .drain(..)
            .find(|cmd| cmd.kind() == CmdKind::Save)
            .expect("the prepare ack spawns the publish Cmd");
        let reply = vfs_cmd.run().expect("the publish Cmd replies");
        assert!(matches!(reply, Msg::MaterializeVfsDone { .. }));

        app.should_quit = true;
        let (tx, rx) = mpsc::channel();
        tx.send(reply).expect("park the reply in the channel");

        assert!(
            matches!(
                app.doc(id).expect("doc open").save_phase(),
                SavePhase::Publishing
            ),
            "the reply is still unprocessed when the loop breaks"
        );
        assert!(app.db_ops.is_empty());

        settle_pending_replies(&mut app, &rx);

        assert!(
            matches!(
                app.doc(id).expect("doc open").save_phase(),
                SavePhase::Recording { published: true }
            ),
            "the ack's bookkeeping must run before exit"
        );
        assert!(
            app.db_ops.values().any(|pending| pending.doc == id),
            "the MaterializeRecord op must be enqueued for the store's shutdown drain"
        );
        assert_eq!(
            mem.read(Path::new("/doc.md")).expect("read doc.md"),
            b"Xhello",
            "the publish itself already committed"
        );
    }

    #[test]
    fn a_save_thread_finishing_after_the_join_starts_still_lands_its_reply() {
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
        drain_db_ops(&mut app, &bridge, &mut effects);
        crate::commands::edit::insert_char(&mut app, id, 'X');
        assert_eq!(
            crate::save::trigger_save(
                &mut app,
                id,
                SaveMode::Normal,
                SaveOrigin::Interactive,
                &mut effects
            ),
            SaveStart::InFlight
        );
        drain_db_ops(&mut app, &bridge, &mut effects);
        let vfs_cmd = effects
            .cmds
            .drain(..)
            .find(|cmd| cmd.kind() == CmdKind::Save)
            .expect("the prepare ack spawns the publish Cmd");
        let reply = vfs_cmd.run().expect("the publish Cmd replies");
        assert!(matches!(reply, Msg::MaterializeVfsDone { .. }));

        let (tx, rx) = mpsc::channel();
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let save_thread = std::thread::spawn(move || {
            gate_rx.recv().expect("the test opens the gate");
            tx.send(reply).expect("the shutdown loop is still draining");
        });
        let mut handles = vec![save_thread];

        let (result_tx, result_rx) = mpsc::channel();
        let shutdown = std::thread::spawn(move || {
            join_save_handles(&mut app, &rx, &mut handles);
            result_tx
                .send(app)
                .expect("the test thread is still waiting for the result");
        });

        assert!(
            !shutdown.is_finished(),
            "the shutdown join must still be waiting: the save thread is \
             gated shut and has not sent its reply yet"
        );

        gate_tx.send(()).expect("release the gated save thread");
        shutdown.join().expect("the shutdown thread must not panic");

        let app = result_rx
            .recv()
            .expect("join_save_handles must return once the late save thread lands");
        assert!(
            matches!(
                app.doc(id).expect("doc open").save_phase(),
                SavePhase::Recording { published: true }
            ),
            "a save thread that finishes only after the join loop starts \
             must still have its reply applied before shutdown proceeds"
        );
    }

    #[test]
    fn a_late_save_done_failure_at_shutdown_is_surfaced_not_swallowed() {
        let mem = Arc::new(Mem::new());
        mem.save_atomic(Path::new("/doc.md"), b"hello")
            .expect("seed doc.md");
        let vfs: Arc<dyn Vfs + Send + Sync> = mem;
        let mut app = App::new(
            Buffer::new("hello"),
            Some(
                crate::resolved::ResolvedPath::resolve(
                    vfs.as_ref(),
                    std::path::Path::new(&std::path::PathBuf::from("/doc.md")),
                )
                .expect("the launch path resolves"),
            ),
            vfs,
            None,
        );
        let id = app.active;
        let (version, content) = {
            let doc = app.doc(id).expect("doc open");
            (doc.buffer().version(), Arc::from(doc.buffer().content()))
        };
        let ticket = app
            .doc_mut(id)
            .expect("doc open")
            .begin_save(version, content);

        let (tx, rx) = mpsc::channel();
        tx.send(Msg::SaveDone {
            id,
            ticket,
            version,
            result: Err(crate::runtime::CmdError::Refused("disk full".to_string())),
            detail: crate::runtime::SaveOutcomeDetail {
                durable: true,
                stray_temp: None,
                race: None,
            },
        })
        .expect("park the reply in the channel");

        settle_pending_replies(&mut app, &rx);

        assert_eq!(
            crate::messages::newest_text(&app),
            Some("save failed: disk full"),
            "a SaveDone(Err) drained at shutdown must still be reported, not discarded"
        );
    }

    #[test]
    fn a_write_failure_that_lands_during_shutdown_is_healed_before_the_store_drains() {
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
        drain_db_ops(&mut app, &bridge, &mut effects);
        let token = app
            .doc(id)
            .and_then(crate::document::Document::doc_db)
            .expect("doc is bound")
            .token;
        let failed_op = u64::MAX - 1;
        app.db_ops
            .insert(failed_op, crate::db::PendingOp::append(id, token));
        let (tx, rx) = mpsc::channel();
        bridge.attach(tx.clone());
        tx.send(Msg::Db(rune_db::DbEvent::Err {
            id: failed_op,
            error: rune_db::DbFailure::new(rune_db::FailureKind::Busy, "database is locked"),
        }))
        .expect("park the event in the channel");

        join_save_handles(&mut app, &rx, &mut Vec::new());

        assert!(
            app.db_ops.is_empty(),
            "every journal reply, the resync's included, is heard before the store drains"
        );
        assert!(
            app.doc(id)
                .and_then(crate::document::Document::doc_db)
                .is_some_and(|doc_db| doc_db.journal == crate::db::JournalSync::InSync),
            "the resync landed, so the journal no longer lags the buffer"
        );
    }

    fn store_failure(error: &str) -> Msg {
        Msg::Db(rune_db::DbEvent::Err {
            id: u64::MAX,
            error: rune_db::DbFailure::new(rune_db::FailureKind::Io, error),
        })
    }

    #[test]
    fn a_store_failure_that_lands_during_shutdown_is_reported_not_discarded() {
        let mut app = App::new(Buffer::new(""), None, Arc::new(Mem::new()), None);
        let seen = crate::messages::posts(&app);
        let (tx, rx) = mpsc::channel();
        tx.send(store_failure("disk full"))
            .expect("park the event in the channel");

        settle_pending_replies(&mut app, &rx);

        assert_eq!(
            crate::messages::errors_since(&app, seen),
            ["recovery disabled: disk full"]
        );
    }

    #[test]
    fn a_failure_repeating_an_already_seen_error_is_still_reported_at_exit() {
        let mut app = App::new(Buffer::new(""), None, Arc::new(Mem::new()), None);
        crate::messages::error(&mut app, "recovery disabled: disk full");
        let seen = crate::messages::posts(&app);
        let (tx, rx) = mpsc::channel();
        tx.send(store_failure("disk full"))
            .expect("park the event in the channel");

        settle_pending_replies(&mut app, &rx);

        assert_eq!(
            crate::messages::errors_since(&app, seen),
            ["recovery disabled: disk full"]
        );
    }

    #[test]
    fn a_store_failure_shown_before_the_last_frame_is_not_reported_again() {
        let mut app = App::new(Buffer::new(""), None, Arc::new(Mem::new()), None);
        crate::messages::error(&mut app, "recovery disabled: disk full");

        assert!(crate::messages::errors_since(&app, crate::messages::posts(&app)).is_empty());
    }
}
