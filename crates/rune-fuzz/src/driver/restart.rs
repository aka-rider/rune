use std::path::{Path, PathBuf};
use std::sync::Arc;

use rune_core::buffer::Buffer;
use rune_db::Store;
use rune_tui::app::{self, App, FrameSize};
use rune_tui::db::{Db, DbBridge};
use rune_tui::document::DocumentId;
use rune_tui::runtime::{Effects, Msg};
use rune_tui::workspace;
use rune_vfs::Vfs;

use crate::guard;
use crate::invariant::{self, Disclosed, DocFacts, DocKey, PreviousText, RoundTrip, Violation};
use crate::snapshot::Snapshot;

use super::boot_app::boot_app;
use super::checks::{REDO_KEY, UNDO_KEY, press_until_journal_pos};
use super::in_flight::discharge_in_flight;
use super::session::{Outcome, State};
use super::store_home::StoreOpen;
use super::store_ops::drain_all_pending_setup;

struct OpenDoc {
    id: DocumentId,
    facts: DocFacts,
}

struct Relaunched {
    exit_errors: Vec<String>,
    opened_degraded: bool,
}

pub(super) fn restart(
    state: &mut State,
    prev: &mut Snapshot,
    outcome: &mut Outcome,
    reopen: StoreOpen,
) {
    let Some(home) = state.store_home.as_ref() else {
        fail(
            prev,
            outcome,
            Violation::panicked(
                "a restart needs a file-backed store: open the session with \
                 Session::open_restartable"
                    .to_string(),
                None,
            ),
        );
        return;
    };
    let db_path = home.db_path();
    let db_file_expected = home.has_opened_db_file();
    let reopen_path = match home.open_path(reopen) {
        Ok(path) => path,
        Err(e) => {
            fail(
                prev,
                outcome,
                Violation::panicked(format!("restart harness: store path: {e}"), None),
            );
            return;
        }
    };

    discharge_in_flight(state, prev, outcome);
    if outcome.violation.is_some() || state.app.should_quit {
        return;
    }

    let session_degraded = state.store_opened_degraded;
    let before: Vec<DocFacts> = open_docs(state, !session_degraded)
        .into_iter()
        .map(|doc| doc.facts)
        .collect();
    let files = reopenable_files(&before);

    let relaunched = match guard::catching_panic(|| {
        relaunch(state, &db_path, db_file_expected, &reopen_path, &files)
    }) {
        Ok(Ok(relaunched)) => {
            if let Some(home) = state.store_home.as_mut() {
                home.record_open(reopen);
            }
            relaunched
        }
        Ok(Err(why)) => {
            fail(
                prev,
                outcome,
                Violation::panicked(format!("restart harness: {why}"), None),
            );
            return;
        }
        Err(violation) => {
            fail(prev, outcome, violation);
            return;
        }
    };

    *prev = Snapshot::capture(&mut state.app, false);
    let recovered = open_docs(state, !relaunched.opened_degraded);
    let after: Vec<DocFacts> = recovered.iter().map(|doc| doc.facts.clone()).collect();
    let disclosed = Disclosed {
        exit_failed: !relaunched.exit_errors.is_empty(),
        session_degraded,
        recovery_degraded: relaunched.opened_degraded,
    };
    let stranded = std::mem::take(&mut state.stranded);
    state.store_opened_degraded = relaunched.opened_degraded;
    state.stranded = match (session_degraded, relaunched.opened_degraded) {
        (false, true) => before.clone(),
        (true, true) => stranded.clone(),
        (_, false) => Vec::new(),
    };

    let violation = invariant::restart_drafts(&before, &stranded, &after, disclosed)
        .or_else(|| invariant::restart_undo(&before, &stranded, &after, disclosed));
    if let Some(violation) = violation {
        fail(prev, outcome, violation);
        return;
    }
    let seed_key = DocKey::File(state.path.clone());
    state.seed_history_lost |= after
        .iter()
        .any(|facts| facts.key == seed_key && facts.history_excused(disclosed));

    for doc in &recovered {
        let expected_previous = invariant::expects_previous_text(&before, &doc.facts, disclosed);
        if round_trip_fails(state, prev, outcome, doc, expected_previous) {
            return;
        }
    }
    if let Some(seed) = state
        .app
        .documents
        .contains_key(&state.seed_doc)
        .then_some(state.seed_doc)
    {
        workspace::switch_to(&mut state.app, seed);
    }
    *prev = Snapshot::capture(&mut state.app, false);
}

fn fail(prev: &Snapshot, outcome: &mut Outcome, violation: Violation) {
    outcome.violation = Some(violation);
    outcome.final_snapshot = Some(prev.clone());
    outcome.final_ctx = None;
}

fn open_docs(state: &State, store_durable: bool) -> Vec<OpenDoc> {
    let app = &state.app;
    app.documents
        .iter()
        .filter(|&(&id, doc)| doc.image().is_none() && app.help_doc != Some(id))
        .filter_map(|(&id, doc)| {
            let (key, disk) = match doc.path() {
                None => (
                    DocKey::Draft {
                        row: doc
                            .doc_db()
                            .filter(|_| store_durable)
                            .map(|doc_db| doc_db.db_id),
                    },
                    None,
                ),
                Some(path) => {
                    let bytes = state.mem.read(path).ok()?;
                    (
                        DocKey::File(path.to_path_buf()),
                        Some(rune_core::codec::decode(bytes)),
                    )
                }
            };
            let pos = doc.journal.pos();
            Some(OpenDoc {
                id,
                facts: DocFacts {
                    key,
                    disk,
                    content: doc.buffer().content().to_string(),
                    dirty: doc.is_dirty(),
                    undo_depth: pos,
                    redo_depth: doc.journal.len().saturating_sub(pos),
                    history_loss_disclosed: rune_tui::messages::history_loss_posted(app, id),
                },
            })
        })
        .collect()
}

fn reopenable_files(docs: &[DocFacts]) -> Vec<PathBuf> {
    docs.iter()
        .filter_map(|facts| match &facts.key {
            DocKey::File(path) => Some(path.clone()),
            DocKey::Draft { .. } => None,
        })
        .collect()
}

fn relaunch(
    state: &mut State,
    db_path: &Path,
    db_file_expected: bool,
    reopen_path: &Path,
    files: &[PathBuf],
) -> Result<Relaunched, String> {
    let exit_errors = quit_like_the_run_loop(&mut state.app, &state.bridge);
    if db_file_expected {
        mark_every_session_dead(db_path)?;
    }

    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::clone(&state.mem) as Arc<dyn Vfs + Send + Sync>;
    let (mut app, bridge, opened_degraded) = launch_bare(&vfs, reopen_path)?;
    app.clock = Arc::clone(&state.manual_clock) as Arc<dyn rune_tui::pointer::Clock + Send + Sync>;
    let draft_doc = app.active;
    for path in files {
        workspace::open_path(&mut app, path);
    }
    drain_all_pending_setup(&mut app, &bridge);
    let seed_open = app
        .documents
        .iter()
        .find(|&(_, doc)| doc.path() == Some(state.path.as_path()))
        .map(|(&id, _)| id);
    let seed_doc = seed_open.unwrap_or_else(|| retired_document_id(&mut app));
    workspace::switch_to(&mut app, seed_doc);
    app.active_doc_mut().focused = true;
    app.frame = Some(FrameSize::new(80, 24));
    app.relayout();
    app.sync_view();

    state.app = app;
    state.bridge = bridge;
    state.seed_doc = seed_doc;
    state.draft_doc = draft_doc;
    state.pending_saves.clear();
    state.pending_rename = None;
    state.pending_trash = None;
    state.pending_highlights.clear();
    state.pending_reads.clear();
    state.pending_replies.clear();
    state.rediverge = invariant::RedivergenceTracker::default();
    state.divergent_save = invariant::DivergentSaveTracker::default();
    Ok(Relaunched {
        exit_errors,
        opened_degraded,
    })
}

fn quit_like_the_run_loop(app: &mut App, bridge: &DbBridge) -> Vec<String> {
    let posts_on_screen = rune_tui::messages::posts(app);
    let mut effects = Effects::default();
    app::update(app, Msg::Quit, &mut effects);
    let (tx, rx) = rune_tui::runtime::loop_channel(app.exit_fallback.clone());
    bridge.attach(tx.clone());
    rune_tui::runtime::settle_exit(
        app,
        rx,
        &tx,
        &rune_tui::runtime::PublishThreads::default(),
        posts_on_screen,
        &mut |_| {},
    )
}

fn mark_every_session_dead(db_path: &Path) -> Result<(), String> {
    let raw = rune_db::open_raw_connection_at_path_for_test(db_path)
        .map_err(|e| format!("open the store file: {e}"))?;
    raw.execute("UPDATE sessions SET pid = -1", [])
        .map_err(|e| format!("mark the dead session: {e}"))?;
    Ok(())
}

fn launch_bare(
    vfs: &Arc<dyn Vfs + Send + Sync>,
    db_path: &Path,
) -> Result<(App, Arc<DbBridge>, bool), String> {
    let bridge = DbBridge::bootstrap();
    let (store, warning) = Store::open(db_path, Arc::clone(vfs), bridge.on_event())
        .map_err(|e| format!("reopen the store: {e}"))?;
    let degraded = store.degraded();
    let db = Db::new(store, Arc::clone(&bridge), degraded);
    let app = boot_app(vfs, Some(db), warning)?;
    Ok((app, bridge, degraded))
}

fn retired_document_id(app: &mut App) -> DocumentId {
    let id = app.open_document(Buffer::new(""));
    app.documents.remove(&id);
    id
}

fn round_trip_fails(
    state: &mut State,
    prev: &mut Snapshot,
    outcome: &mut Outcome,
    doc: &OpenDoc,
    expected_previous: Option<String>,
) -> bool {
    workspace::switch_to(&mut state.app, doc.id);
    state.app.active_doc_mut().focused = true;
    *prev = Snapshot::capture(&mut state.app, false);
    let start_pos = prev.journal_pos;
    let bound = prev.journal_len.saturating_add(8);

    let previous = expected_previous.map(|expected| {
        press_until_journal_pos(
            state,
            prev,
            outcome,
            UNDO_KEY,
            start_pos.saturating_sub(1),
            bound,
        );
        PreviousText {
            expected,
            one_undo_back: prev.content.clone(),
        }
    });
    let floor = prev.journal_floor;
    press_until_journal_pos(state, prev, outcome, UNDO_KEY, floor, bound);
    let reached_undo_floor = prev.journal_pos == prev.journal_floor;
    press_until_journal_pos(state, prev, outcome, REDO_KEY, start_pos, bound);
    if outcome.violation.is_some() {
        return true;
    }
    let trip = RoundTrip {
        key: doc.facts.key.clone(),
        before: doc.facts.content.clone(),
        reached_undo_floor,
        reached_redo_start: prev.journal_pos == start_pos,
        after: prev.content.clone(),
        previous,
    };
    match invariant::restart_undo_round_trip(&trip) {
        Some(violation) => {
            fail(prev, outcome, violation);
            true
        }
        None => false,
    }
}
