//! The exit report survives the terminal: after a hangup stderr is gone, so the
//! lines that say what was not saved or recovered ride in the recovery store
//! and the next launch shows them. Each exit appends to the unseen report and a
//! launch clears only the text it showed, so no report is lost unseen.

use crate::app::App;
use crate::messages;
use crate::runtime::{CmdError, Effects};

const SETTING_KEY: &str = "exit_report";

/// Queues `lines` in the store ahead of its shutdown. Returns the line to add to
/// the exit report when the lines cannot be kept for the next launch.
pub(crate) fn persist(app: &App, lines: &[String]) -> Option<String> {
    if lines.is_empty() {
        return None;
    }
    let cannot_keep = |why: &dyn std::fmt::Display| {
        Some(format!(
            "the exit report could not be kept for the next launch: {why}"
        ))
    };
    let db = app.db.as_ref()?;
    if db.degraded {
        return cannot_keep(&"the recovery store is degraded");
    }
    let mut report = lines.join("\n");
    report.push('\n');
    db.store
        .append_ui_setting(SETTING_KEY, &report)
        .err()
        .and_then(|e| cannot_keep(&e))
}

pub(crate) fn load_cmd(app: &App, effects: &mut Effects) {
    if let Some(db) = app.db.as_ref() {
        effects.cmds.push(crate::runtime::load_ui_setting_cmd(
            db.store.reader_query(),
            SETTING_KEY,
            crate::runtime::Msg::ExitReportLoaded,
        ));
    }
}

pub(crate) fn handle_loaded(app: &mut App, result: Result<Option<String>, CmdError>) {
    let stored = match result {
        Ok(Some(stored)) if !stored.is_empty() => stored,
        Ok(_) => return,
        Err(e) => {
            messages::error(app, format!("the last exit report could not be read: {e}"));
            return;
        }
    };
    for line in stored.lines() {
        messages::error(app, format!("last exit: {line}"));
    }
    let Some(db) = app.db.as_ref() else {
        return;
    };
    if let Err(e) = db.store.consume_ui_setting_prefix(SETTING_KEY, &stored) {
        messages::error(
            app,
            format!("the last exit report could not be cleared: {e}"),
        );
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::Arc;

    use rune_core::buffer::Buffer;
    use rune_db::DbEvent;
    use rune_vfs::Mem;

    use super::*;
    use crate::db::{Db, DbBridge};
    use crate::runtime::{CmdKind, Msg};

    fn launch_on(store: rune_db::Store, bridge: &Arc<DbBridge>) -> App {
        App::new(
            Buffer::new(""),
            None,
            Arc::new(Mem::new()),
            Some(Db::new(store, Arc::clone(bridge), false)),
        )
    }

    fn open_store() -> (rune_db::Store, Arc<DbBridge>) {
        let bridge = DbBridge::bootstrap();
        let store = rune_db::Store::open_in_memory(
            Arc::new(std::time::SystemTime::now),
            Arc::new(Mem::new()),
            bridge.on_event(),
        )
        .expect("open store");
        (store, bridge)
    }

    fn await_write(bridge: &DbBridge) {
        let evt = bridge.wait_for_bootstrap_event(|_| true);
        assert!(matches!(evt, DbEvent::Ok { .. }), "{evt:?}");
    }

    fn read_back(app: &mut App) {
        let mut effects = Effects::default();
        load_cmd(app, &mut effects);
        for cmd in effects.cmds {
            assert_eq!(cmd.kind(), CmdKind::SearchHistory);
            if let Some(Msg::ExitReportLoaded(result)) = cmd.run() {
                handle_loaded(app, result);
            }
        }
    }

    #[test]
    fn a_report_persisted_at_exit_is_posted_once_by_the_next_launch() {
        let (store, bridge) = open_store();
        let mut app = launch_on(store, &bridge);
        let lines = vec![
            "a.md: the save did not finish before quit".to_string(),
            "b.md: recovery could not record your last change".to_string(),
        ];

        assert_eq!(persist(&app, &lines), None);
        await_write(&bridge);
        read_back(&mut app);

        assert_eq!(
            messages::problems(&app),
            [
                "last exit: a.md: the save did not finish before quit",
                "last exit: b.md: recovery could not record your last change",
            ]
        );
        await_write(&bridge);
        let before = messages::posts(&app);
        read_back(&mut app);
        assert_eq!(messages::posts(&app), before, "the report is shown once");
    }

    #[test]
    fn a_clean_exit_leaves_nothing_for_the_next_launch() {
        let (store, bridge) = open_store();
        let mut app = launch_on(store, &bridge);

        assert_eq!(persist(&app, &[]), None);
        read_back(&mut app);

        assert!(messages::problems(&app).is_empty());
    }

    fn load_result(app: &App) -> Result<Option<String>, CmdError> {
        let mut effects = Effects::default();
        load_cmd(app, &mut effects);
        let cmd = effects.cmds.into_iter().next().expect("load cmd");
        match cmd.run() {
            Some(Msg::ExitReportLoaded(result)) => result,
            other => panic!("expected the loaded report, got {other:?}"),
        }
    }

    #[test]
    fn a_second_exit_adds_to_the_report_the_first_left_unseen() {
        let (store, bridge) = open_store();
        let mut app = launch_on(store, &bridge);

        assert_eq!(persist(&app, &["first".to_string()]), None);
        assert_eq!(persist(&app, &["second".to_string()]), None);
        await_write(&bridge);
        await_write(&bridge);
        read_back(&mut app);

        assert_eq!(
            messages::problems(&app),
            ["last exit: first", "last exit: second"]
        );
    }

    #[test]
    fn a_report_written_while_another_is_being_shown_survives_the_clear() {
        let (store, bridge) = open_store();
        let mut app = launch_on(store, &bridge);
        assert_eq!(persist(&app, &["old".to_string()]), None);
        await_write(&bridge);
        let loaded = load_result(&app);

        assert_eq!(persist(&app, &["newer".to_string()]), None);
        await_write(&bridge);
        handle_loaded(&mut app, loaded);
        await_write(&bridge);
        read_back(&mut app);

        assert_eq!(
            messages::problems(&app),
            ["last exit: old", "last exit: newer"]
        );
    }

    #[test]
    fn a_degraded_store_says_the_report_cannot_be_kept() {
        let (store, bridge) = open_store();
        let app = App::new(
            Buffer::new(""),
            None,
            Arc::new(Mem::new()),
            Some(Db::new(store, Arc::clone(&bridge), true)),
        );

        let said = persist(&app, &["lost".to_string()]).expect("a line for the exit report");

        assert!(said.contains("degraded"), "{said}");
    }
}
