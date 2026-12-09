use crate::app::App;
use crate::messages;
use crate::runtime::{CmdError, Effects};

pub fn keep(app: &App, lines: &[String]) -> Option<String> {
    if lines.is_empty() {
        return None;
    }
    let refused = store_refusal(app, lines)?;
    let also = match app
        .exit_fallback
        .as_ref()
        .map(|fallback| fallback.keep(lines))
    {
        Some(Ok(())) => return None,
        Some(Err(e)) => format!("; the state directory refused it too: {e}"),
        None => String::new(),
    };
    Some(format!(
        "the exit report could not be kept for the next launch: {refused}{also}"
    ))
}

fn store_refusal(app: &App, lines: &[String]) -> Option<String> {
    let Some(db) = app.db.as_ref() else {
        return Some("there is no recovery store".to_string());
    };
    if db.degraded {
        return Some("the recovery store is degraded".to_string());
    }
    db.bridge
        .call_blocking(|| db.store.append_exit_report(&lines.join("\n")))
        .err()
        .map(|failure| failure.to_string())
}

pub(crate) fn load_cmd(app: &App, effects: &mut Effects) {
    if let Some(db) = app.db.as_ref() {
        effects.cmds.push(crate::runtime::load_exit_reports_cmd(
            db.store.reader_query(),
            crate::runtime::Msg::ExitReportLoaded,
        ));
    }
}

pub(crate) fn handle_loaded(app: &mut App, result: Result<Vec<rune_db::ExitReport>, CmdError>) {
    let reports = match result {
        Ok(reports) if !reports.is_empty() => reports,
        Ok(_) => return,
        Err(e) => {
            messages::error(app, format!("the last exit report could not be read: {e}"));
            return;
        }
    };
    for line in reports.iter().flat_map(|report| report.text.lines()) {
        messages::error(app, format!("last exit: {line}"));
    }
    let Some(db) = app.db.as_ref() else {
        return;
    };
    let shown: Vec<rune_db::ExitReportId> = reports.iter().map(|report| report.id).collect();
    if let Err(e) = db.store.delete_exit_reports(&shown) {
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
    fn a_report_kept_at_exit_is_posted_once_by_the_next_launch() {
        let (store, bridge) = open_store();
        let mut app = launch_on(store, &bridge);
        let lines = vec![
            "a.md: the save did not finish before quit".to_string(),
            "b.md: recovery could not record your last change".to_string(),
        ];

        assert_eq!(keep(&app, &lines), None);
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

        assert_eq!(keep(&app, &[]), None);
        read_back(&mut app);

        assert!(messages::problems(&app).is_empty());
    }

    fn load_result(app: &App) -> Result<Vec<rune_db::ExitReport>, CmdError> {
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

        assert_eq!(keep(&app, &["first".to_string()]), None);
        assert_eq!(keep(&app, &["second".to_string()]), None);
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
        assert_eq!(keep(&app, &["old".to_string()]), None);
        let loaded = load_result(&app);

        assert_eq!(keep(&app, &["newer".to_string()]), None);
        handle_loaded(&mut app, loaded);
        await_write(&bridge);
        read_back(&mut app);

        assert_eq!(
            messages::problems(&app),
            ["last exit: old", "last exit: newer"]
        );
    }

    #[test]
    fn a_launch_clears_only_what_it_showed_when_another_exit_wrote_the_same_text() {
        let (store, bridge) = open_store();
        let mut app = launch_on(store, &bridge);
        let same = vec!["a.md: the save did not finish before quit".to_string()];
        assert_eq!(keep(&app, &same), None);
        let loaded = load_result(&app);

        assert_eq!(keep(&app, &same), None);
        handle_loaded(&mut app, loaded);
        await_write(&bridge);
        let before = messages::posts(&app);
        read_back(&mut app);

        assert_eq!(
            messages::posts(&app),
            before + 1,
            "the second exit's identical line is still unseen"
        );
    }

    #[test]
    fn no_store_says_the_report_cannot_be_kept() {
        let app = App::new(Buffer::new(""), None, Arc::new(Mem::new()), None);

        let said = keep(&app, &["lost".to_string()]).expect("a line for the exit report");

        assert!(said.contains("no recovery store"), "{said}");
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

        let said = keep(&app, &["lost".to_string()]).expect("a line for the exit report");

        assert!(said.contains("degraded"), "{said}");
    }
}
