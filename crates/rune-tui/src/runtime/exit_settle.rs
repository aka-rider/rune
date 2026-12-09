use std::io::{self, Write};

use crate::app::App;
use crate::document::DocumentId;

use super::{Effects, LoopRx, LoopTx, Msg, PublishThreads, QuitSignal};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Waiting {
    saves: usize,
    file_ops: usize,
    journal_writes: usize,
    bindings: usize,
    publish_threads: usize,
}

impl Waiting {
    fn of(app: &App, publishers: &PublishThreads) -> Waiting {
        let saving = app.documents.values().filter(|doc| doc.save_in_flight());
        let binding_with_steps = |op: &crate::db::PendingOp| {
            app.doc(op.doc)
                .is_some_and(|doc| doc.replica.is_binding_with_unjournaled_steps())
        };
        Waiting {
            saves: saving.count(),
            file_ops: usize::from(app.rename.pending_on_cmd().is_some())
                + usize::from(app.trash.in_flight()),
            journal_writes: app
                .db_ops
                .values()
                .filter(|op| op.write_token.is_some())
                .count(),
            bindings: app
                .db_ops
                .values()
                .filter(|op| op.write_token.is_none() && binding_with_steps(op))
                .count(),
            publish_threads: publishers.running(),
        }
    }

    fn is_empty(self) -> bool {
        self.saves + self.file_ops + self.journal_writes + self.bindings + self.publish_threads == 0
    }

    fn describe(self) -> String {
        [
            (self.saves, "save"),
            (self.file_ops, "file operation"),
            (self.journal_writes, "recovery write"),
            (self.bindings, "document still opening in recovery"),
            (self.publish_threads, "background task"),
        ]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, noun)| {
            let plural = if count == 1 { "" } else { "s" };
            format!("{count} {noun}{plural}")
        })
        .collect::<Vec<_>>()
        .join(", ")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Wake {
    Idle,
    Redraw,
    Input,
    ForcedBySignal,
}

pub fn settle_exit(
    app: &mut App,
    rx: LoopRx,
    tx: &LoopTx,
    publishers: &PublishThreads,
    posts_on_screen: u64,
    render: &mut dyn FnMut(&mut App),
) -> Vec<String> {
    let mut healed = false;
    let mut announced = None;
    let mut wake = Wake::Idle;
    'wait: loop {
        while let Ok(msg) = rx.try_recv() {
            wake = wake.max(react(app, msg, tx, publishers));
            if wake == Wake::ForcedBySignal {
                break 'wait;
            }
        }
        let waiting = Waiting::of(app, publishers);
        let can_progress = !app.db_ops.is_empty() || publishers.running() > 0;
        if waiting.is_empty() || !can_progress {
            if healed {
                break;
            }
            healed = true;
            crate::db_enqueue::heal_journals_for_exit(app);
            continue;
        }
        let changed = announced != Some(waiting);
        if changed || wake == Wake::Input {
            crate::messages::info(
                app,
                format!(
                    "quitting \u{2014} waiting for {}; input is ignored until then",
                    waiting.describe()
                ),
            );
        }
        if changed || wake != Wake::Idle {
            render(app);
        }
        announced = Some(waiting);
        let Ok(msg) = rx.recv() else {
            break;
        };
        wake = react(app, msg, tx, publishers);
        if wake == Wake::ForcedBySignal {
            break;
        }
    }
    if wake == Wake::ForcedBySignal {
        let unfinished = Waiting::of(app, publishers).describe();
        let text = if unfinished.is_empty() {
            "forced exit".to_string()
        } else {
            format!("forced exit: stopped waiting for {unfinished}")
        };
        crate::messages::warn(app, text);
    }
    for msg in rx.close() {
        react(app, msg, tx, publishers);
    }
    if wake == Wake::ForcedBySignal {
        crate::db_enqueue::heal_journals_for_exit(app);
    }
    report_unfinished(app);
    report_lagging_journals(app);
    let mut errors: Vec<String> = crate::messages::problems_since(app, posts_on_screen)
        .into_iter()
        .map(String::from)
        .collect();
    if app.db.is_some() {
        crate::messages::info(app, "quitting \u{2014} closing the recovery store\u{2026}");
        render(app);
    }
    let unkept = crate::exit_report::keep(app, &errors);
    let shutdown = shutdown_store(app);
    let shutdown_unkept = crate::exit_report::keep(app, &shutdown);
    errors.extend(unkept);
    errors.extend(shutdown);
    errors.extend(shutdown_unkept);
    errors
}

pub fn shutdown_store(app: &mut App) -> Vec<String> {
    app.db.take().map_or_default(|db| {
        db.shutdown()
            .into_iter()
            .map(|error| format!("recovery store: {error}"))
            .collect()
    })
}

pub fn stderr_report(text: &str) -> io::Result<()> {
    writeln!(io::stderr().lock(), "rune: {text}")
}

fn report_unfinished(app: &mut App) {
    let unfinished_saves: Vec<String> = app
        .documents
        .values()
        .filter(|doc| doc.save_in_flight())
        .map(|doc| doc.file_name().to_string())
        .collect();
    for name in unfinished_saves {
        crate::messages::error(app, format!("{name}: the save did not finish before quit"));
    }
    let unfinished_file_op = app
        .rename
        .pending_on_cmd()
        .map(|to| crate::rename::display_name(to.as_path()));
    if let Some(name) = unfinished_file_op {
        crate::messages::error(
            app,
            format!("{name}: the rename or create did not finish before quit"),
        );
    }
    if app.trash.in_flight() {
        crate::messages::error(app, "the trash did not finish before quit");
    }
}

fn report_lagging_journals(app: &mut App) {
    for id in crate::db_enqueue::documents_with_lagging_journal(app) {
        let (name, reason) = lag_of(app, id);
        crate::messages::error(
            app,
            format!(
                "{name}: recovery could not record your last change{reason}; the next launch may restore older text"
            ),
        );
    }
}

fn lag_of(app: &App, id: DocumentId) -> (String, String) {
    let Some(doc) = app.doc(id) else {
        return (String::new(), String::new());
    };
    let reason = doc
        .doc_db()
        .and_then(|doc_db| doc_db.lag_reason.as_deref())
        .map_or_default(|reason| format!(" ({reason})"));
    (doc.file_name().to_string(), reason)
}

fn react(app: &mut App, msg: Msg, tx: &LoopTx, publishers: &PublishThreads) -> Wake {
    publishers.observe(&msg);
    let mut effects = Effects::default();
    let wake = match msg {
        Msg::Signal(signal) => {
            let repeated_terminate = signal == QuitSignal::Terminate && app.terminate_requested;
            crate::app::update(app, Msg::Signal(signal), &mut effects);
            if repeated_terminate {
                Wake::ForcedBySignal
            } else {
                Wake::Input
            }
        }
        Msg::Key(_) | Msg::UnsupportedKey | Msg::Paste(_) | Msg::Mouse(_) | Msg::Quit => {
            Wake::Input
        }
        Msg::Resize(width, height) => {
            crate::app::update(app, Msg::Resize(width, height), &mut effects);
            Wake::Redraw
        }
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
            Wake::Redraw
        }
        Msg::SaveDone {
            id,
            ticket,
            version,
            result,
            detail,
        } => {
            crate::materialize_ack::handle_save_done(
                app,
                id,
                ticket,
                version,
                result,
                detail,
                &mut effects,
            );
            Wake::Redraw
        }
        Msg::RenameDone { generation, result } => {
            crate::rename::handle_rename_done(app, generation, result, &mut effects);
            Wake::Redraw
        }
        Msg::TrashDone {
            generation,
            path,
            result,
        } => {
            crate::trash::handle_trash_done(app, generation, &path, result, &mut effects);
            Wake::Redraw
        }
        Msg::Db(evt) => {
            crate::db_dispatch::handle_db_event(app, evt, &mut effects);
            Wake::Redraw
        }
        Msg::Posted { severity, text } => {
            crate::messages::post(app, severity, text);
            Wake::Redraw
        }
        Msg::OpenerFailed { text, report } => {
            crate::messages::warn(app, text);
            if let Some(unshown) =
                report.and_then(|report| crate::opener::forget_report(app.vfs.as_ref(), &report))
            {
                crate::messages::warn(app, unshown);
            }
            Wake::Redraw
        }
        Msg::PublishThreadExited { .. }
        | Msg::PumpGraphics
        | Msg::KeyboardFlagsReport(_)
        | Msg::ClipboardRead { .. }
        | Msg::Timer { .. }
        | Msg::SnapshotDue { .. }
        | Msg::DirLoaded { .. }
        | Msg::FileOpened { .. }
        | Msg::DiskTextRead { .. }
        | Msg::Highlighted { .. }
        | Msg::BootstrapViewReady { .. }
        | Msg::ImageDecoded { .. }
        | Msg::EmbedDecoded { .. }
        | Msg::ImageEncoded { .. }
        | Msg::EmbedEncoded { .. }
        | Msg::RecentsLoaded { .. }
        | Msg::HistoryScopeLoaded(_)
        | Msg::ExitReportLoaded(_)
        | Msg::FileSearchScanned { .. }
        | Msg::ProjectIndexScanned { .. }
        | Msg::ProjectIndexBatch { .. }
        | Msg::ProjectSearchQueried { .. } => Wake::Idle,
    };
    for cmd in effects.cmds {
        if cmd.kind().must_finish_before_exit() {
            publishers.spawn(cmd, tx.clone());
        }
    }
    wake
}

#[cfg(test)]
#[path = "exit_settle_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "exit_settle_file_op_tests.rs"]
mod file_op_tests;
