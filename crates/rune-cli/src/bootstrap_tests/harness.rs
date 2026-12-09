use super::dead_session_recovery::{db_path_under, mark_every_session_dead};
use super::*;
use rune_tui::app::update;
use rune_tui::keymap::{KeyCode, KeyInput, Mods};
use rune_tui::runtime::{Cmd, CmdKind, Effects, Msg};

const CTRL: Mods = Mods {
    ctrl: true,
    ..Mods::NONE
};
const SUP: Mods = Mods {
    sup: true,
    ..Mods::NONE
};
const ALT: Mods = Mods {
    alt: true,
    ..Mods::NONE
};
const SHIFT: Mods = Mods {
    shift: true,
    ..Mods::NONE
};

const BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(20);

pub(super) struct Launch {
    home: PathBuf,
    vfs: Arc<dyn Vfs + Send + Sync>,
    args: Vec<OsString>,
    app: Option<AppGuard>,
    effects: Effects,
}

impl Launch {
    pub(super) fn bare(home: &Path) -> Launch {
        Launch::start(home, Arc::new(Mem::new()), Vec::new())
    }

    pub(super) fn bare_on(home: &Path, vfs: Arc<dyn Vfs + Send + Sync>) -> Launch {
        Launch::start(home, vfs, Vec::new())
    }

    pub(super) fn named(home: &Path, vfs: Arc<dyn Vfs + Send + Sync>, path: &str) -> Launch {
        Launch::start(home, vfs, vec![OsString::from(path)])
    }

    fn start(home: &Path, vfs: Arc<dyn Vfs + Send + Sync>, args: Vec<OsString>) -> Launch {
        let mut launch = Launch {
            home: home.to_path_buf(),
            vfs,
            args,
            app: None,
            effects: Effects::default(),
        };
        launch.boot();
        launch
    }

    fn boot(&mut self) {
        let app = bootstrap(
            &self.vfs,
            self.args.clone().into_iter(),
            Path::new("/"),
            Some(&self.home),
        )
        .expect("launch should succeed");
        self.app = Some(app);
        self.shorten_busy_timeout();
        self.settle();
    }

    fn shorten_busy_timeout(&mut self) {
        self.set_busy_timeout(BUSY_TIMEOUT);
    }

    pub(super) fn set_busy_timeout(&mut self, timeout: std::time::Duration) {
        let app = self.app();
        let db = app.db.as_ref().expect("the store is open");
        let op = db
            .store
            .set_busy_timeout_for_test(timeout)
            .expect("enqueue the busy timeout");
        db.bridge.wait_for_bootstrap_event(
            |event| matches!(event, rune_db::DbEvent::Ok { id, .. } if *id == op),
        );
    }

    pub(super) fn app(&mut self) -> &mut AppGuard {
        self.app.as_mut().expect("the launch is running")
    }

    pub(super) fn db_path(&self) -> PathBuf {
        db_path_under(&self.home)
    }

    pub(super) fn scratch_row_count(&self) -> i64 {
        let conn =
            rune_db::open_raw_connection_at_path_for_test(&self.db_path()).expect("open db file");
        conn.query_row(
            "SELECT COUNT(*) FROM documents WHERE kind = 'scratch'",
            [],
            |row| row.get(0),
        )
        .expect("count the draft rows")
    }

    pub(super) fn delete_rows_of_kind(&self, kind: &str) {
        let conn =
            rune_db::open_raw_connection_at_path_for_test(&self.db_path()).expect("open db file");
        conn.execute("DELETE FROM documents WHERE kind = ?1", [kind])
            .expect("delete the document rows");
    }

    pub(super) fn send(&mut self, msg: Msg) {
        let mut effects = std::mem::take(&mut self.effects);
        update(self.app(), msg, &mut effects);
        self.effects = effects;
        self.settle();
    }

    fn press(&mut self, code: KeyCode, mods: Mods) {
        self.send(Msg::Key(KeyInput { code, mods }));
    }

    fn press_unsettled(&mut self, code: KeyCode, mods: Mods) {
        let mut effects = std::mem::take(&mut self.effects);
        update(self.app(), Msg::Key(KeyInput { code, mods }), &mut effects);
        self.effects = effects;
    }

    pub(super) fn settle(&mut self) {
        let bridge = {
            let app = self.app();
            if app.db_ops.is_empty() {
                return;
            }
            Arc::clone(&app.db.as_ref().expect("the store is open").bridge)
        };
        while !self.app().db_ops.is_empty() {
            let event = bridge.wait_for_bootstrap_event(|_| true);
            let mut effects = std::mem::take(&mut self.effects);
            update(self.app(), Msg::Db(event), &mut effects);
            self.effects = effects;
        }
    }

    pub(super) fn type_text(&mut self, text: &str) {
        self.send(Msg::Paste(text.to_string()));
    }

    pub(super) fn new_draft(&mut self) {
        self.press(KeyCode::Char('n'), CTRL);
        self.press(KeyCode::Enter, Mods::NONE);
    }

    pub(super) fn new_draft_unsettled(&mut self) {
        self.press_unsettled(KeyCode::Char('n'), CTRL);
        self.press_unsettled(KeyCode::Enter, Mods::NONE);
    }

    pub(super) fn undo_unsettled(&mut self) {
        self.press_unsettled(KeyCode::Char('z'), CTRL);
    }

    pub(super) fn caret_to_end(&mut self) {
        self.press(KeyCode::Down, SUP);
    }

    pub(super) fn backspace(&mut self, times: usize) {
        for _ in 0..times {
            self.press(KeyCode::Backspace, Mods::NONE);
        }
    }

    pub(super) fn message_log(&mut self) -> String {
        rune_tui::messages::log_text(self.app())
    }

    pub(super) fn select_one_char_left(&mut self) {
        self.press(KeyCode::Left, SHIFT);
    }

    pub(super) fn undo(&mut self) {
        self.press(KeyCode::Char('z'), CTRL);
    }

    pub(super) fn redo(&mut self) {
        self.press(KeyCode::Char('y'), CTRL);
    }

    pub(super) fn close_discard(&mut self) {
        self.press(KeyCode::Char('w'), CTRL);
        if self.app().guard.is_some() {
            self.press(KeyCode::Char('d'), Mods::NONE);
        }
    }

    pub(super) fn close_discard_unsettled(&mut self) {
        self.press_unsettled(KeyCode::Char('w'), CTRL);
        if self.app().guard.is_some() {
            self.press_unsettled(KeyCode::Char('d'), Mods::NONE);
        }
    }

    pub(super) fn type_text_unsettled(&mut self, text: &str) {
        let mut effects = std::mem::take(&mut self.effects);
        update(self.app(), Msg::Paste(text.to_string()), &mut effects);
        self.effects = effects;
    }

    pub(super) fn hangup(&mut self) {
        let errors = self.hangup_reporting_store_errors();
        assert!(errors.is_empty(), "the exit drain failed: {errors:?}");
    }

    pub(super) fn hangup_reporting_store_errors(&mut self) -> Vec<String> {
        self.hangup_showing_frames(&mut || {})
    }

    pub(super) fn hangup_showing_frames(&mut self, on_frame: &mut dyn FnMut()) -> Vec<String> {
        let posts_on_screen = rune_tui::messages::posts(self.app());
        let mut effects = std::mem::take(&mut self.effects);
        update(self.app(), Msg::Quit, &mut effects);
        self.effects = effects;
        assert!(
            self.app().should_quit && self.app().guard.is_none(),
            "a hangup must end the session without asking anything"
        );
        let app = self.app();
        let (tx, rx) = rune_tui::runtime::loop_channel(app.exit_fallback.clone());
        app.db
            .as_ref()
            .expect("the store is open")
            .bridge
            .attach(tx.clone());
        let errors = rune_tui::runtime::settle_exit(
            app,
            rx,
            &tx,
            &rune_tui::runtime::PublishThreads::default(),
            posts_on_screen,
            &mut |_| on_frame(),
        );
        self.app = None;
        errors
    }

    pub(super) fn relaunch_after_hangup(&mut self) {
        mark_every_session_dead(&self.db_path());
        self.boot();
    }

    pub(super) fn texts(&mut self) -> Vec<String> {
        let app = self.app();
        let order = app.documents.order().to_vec();
        order
            .into_iter()
            .map(|id| {
                app.doc(id)
                    .expect("ordered doc exists")
                    .buffer()
                    .content()
                    .to_string()
            })
            .collect()
    }

    pub(super) fn active_text(&mut self) -> String {
        self.app().active_doc().buffer().content().to_string()
    }

    pub(super) fn toggle_wrap(&mut self) {
        self.press(KeyCode::Char('z'), ALT);
    }

    pub(super) fn active_wrap(&mut self) -> rune_syntax::wrap::WrapMode {
        self.app().active_doc().viewport.wrap_mode
    }

    pub(super) fn active_is_dirty(&mut self) -> bool {
        self.app().active_doc().is_dirty()
    }

    pub(super) fn active_sync(&mut self) -> Option<rune_db::SyncKind> {
        self.app().active_doc().last_sync
    }

    pub(super) fn save(&mut self) {
        self.press(KeyCode::Char('s'), CTRL);
    }

    pub(super) fn save_and_settle(&mut self) {
        self.save();
        self.run_cmds();
    }

    pub(super) fn name_draft(&mut self, name: &str) {
        self.name_draft_holding(name, None);
    }

    pub(super) fn name_draft_holding(&mut self, name: &str, held: Option<CmdKind>) -> Vec<Cmd> {
        self.press(KeyCode::F2, Mods::NONE);
        self.type_text(name);
        self.press(KeyCode::Enter, Mods::NONE);
        self.run_cmds_holding(held)
    }

    pub(super) fn kill_store(&mut self) {
        let doc_id = rune_db::DocId(
            self.app()
                .active_doc()
                .doc_db()
                .expect("the draft is store-bound")
                .db_id,
        );
        self.kill_writer(doc_id);
    }

    pub(super) fn open_draft_while_the_store_dies(&mut self) {
        self.new_draft_unsettled();
        self.kill_writer(rune_db::DocId(0));
        let mut effects = std::mem::take(&mut self.effects);
        update(
            self.app(),
            Msg::Db(rune_db::DbEvent::Fatal {
                error: "the writer died".to_string(),
            }),
            &mut effects,
        );
        self.effects = effects;
    }

    fn kill_writer(&mut self, probe_doc: rune_db::DocId) {
        let db = self.app().db.as_ref().expect("the store is open");
        db.store
            .kill_writer_for_test()
            .expect("enqueue the kill op");
        let max_attempts = 4 * rune_db::QUEUE_DEPTH;
        for attempt in 0..=max_attempts {
            match db.store.probe_blocking_for_test(probe_doc) {
                Ok(_) => assert!(attempt < max_attempts, "writer never confirmed dead"),
                Err(rune_db::Error::WriterGone) => return,
                Err(e) => panic!("unexpected error while awaiting writer death: {e}"),
            }
        }
    }

    fn run_cmds(&mut self) {
        self.run_cmds_holding(None);
    }

    pub(super) fn run_cmds_holding(&mut self, held: Option<CmdKind>) -> Vec<Cmd> {
        let mut kept = Vec::new();
        loop {
            let cmds = std::mem::take(&mut self.effects.cmds);
            if cmds.is_empty() {
                return kept;
            }
            for cmd in cmds {
                if Some(cmd.kind()) == held {
                    kept.push(cmd);
                } else if let Some(msg) = cmd.run() {
                    self.send(msg);
                }
            }
        }
    }

    pub(super) fn switch_to_tab(&mut self, index: u8) {
        self.press(KeyCode::Char(char::from(b'1' + index)), CTRL);
    }

    pub(super) fn stall_store(&mut self) -> rune_db::WriterStall {
        let db = self.app().db.as_ref().expect("the store is open");
        db.store.stall_writer_for_test().expect("stall the writer")
    }

    pub(super) fn unstall_store(&mut self, stall: rune_db::WriterStall) {
        let bridge = Arc::clone(&self.app().db.as_ref().expect("the store is open").bridge);
        for _ in 0..stall.release() {
            bridge.wait_for_bootstrap_event(|_| true);
        }
    }

    pub(super) fn recovery_enabled(&mut self) -> bool {
        let db = self.app().db.as_ref().expect("the store is open");
        !db.degraded
    }

    pub(super) fn save_in_flight(&mut self) -> bool {
        self.app().active_doc().save_in_flight()
    }

    pub(super) fn newest_message(&mut self) -> String {
        rune_tui::messages::newest_text(self.app())
            .expect("a message is showing")
            .to_string()
    }

    pub(super) fn error_messages(&mut self) -> Vec<String> {
        rune_tui::messages::errors_since(self.app(), 0)
            .into_iter()
            .map(str::to_string)
            .collect()
    }

    pub(super) fn quit(&mut self) {
        self.press(KeyCode::Char('c'), CTRL);
        if self.app().guard.is_some() {
            self.press(KeyCode::Char('d'), Mods::NONE);
        } else {
            self.press(KeyCode::Char('c'), CTRL);
        }
        assert!(
            self.app().should_quit,
            "the quit chord must end the session"
        );
        self.app = None;
    }

    pub(super) fn relaunch(&mut self) {
        self.quit();
        mark_every_session_dead(&self.db_path());
        self.boot();
    }

    pub(super) fn relaunch_named(&mut self, path: &str) {
        self.args = vec![OsString::from(path)];
        self.relaunch();
    }

    pub(super) fn open_unsettled(&mut self, path: &str) {
        rune_tui::workspace::open_path(self.app(), Path::new(path)).expect("the file opens");
    }

    pub(super) fn toggle_wrap_unsettled(&mut self) {
        self.press_unsettled(KeyCode::Char('z'), ALT);
    }

    pub(super) fn relaunch_bare(&mut self) {
        self.args.clear();
        self.relaunch();
    }
}

pub(super) struct Fault {
    db_path: PathBuf,
}

impl Fault {
    pub(super) fn inject(db_path: &Path, table: &str, op: &str) -> Fault {
        Fault::inject_when(db_path, table, op, "1")
    }

    pub(super) fn inject_when(db_path: &Path, table: &str, op: &str, condition: &str) -> Fault {
        let conn = rune_db::open_raw_connection_at_path_for_test(db_path).expect("open db file");
        conn.execute_batch(&format!(
            "CREATE TRIGGER rune_test_fault BEFORE {op} ON {table} WHEN {condition} \
             BEGIN SELECT RAISE(ABORT, 'injected'); END"
        ))
        .expect("create the fault trigger");
        Fault {
            db_path: db_path.to_path_buf(),
        }
    }
}

impl Drop for Fault {
    fn drop(&mut self) {
        let conn =
            rune_db::open_raw_connection_at_path_for_test(&self.db_path).expect("open db file");
        conn.execute_batch("DROP TRIGGER IF EXISTS rune_test_fault")
            .expect("drop the fault trigger");
    }
}

pub(super) struct WriteLock {
    conn: rusqlite::Connection,
}

impl WriteLock {
    pub(super) fn hold(db_path: &Path) -> WriteLock {
        let conn = rune_db::open_raw_connection_at_path_for_test(db_path).expect("open db file");
        conn.execute_batch("BEGIN IMMEDIATE")
            .expect("take the write lock");
        WriteLock { conn }
    }
}

impl Drop for WriteLock {
    fn drop(&mut self) {
        self.conn
            .execute_batch("ROLLBACK")
            .expect("release the write lock");
    }
}
