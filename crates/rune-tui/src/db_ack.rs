use crate::app::App;
use crate::db::{DocDb, JournalSync, LoadIssue, LoadPurpose, PublishMode};
use crate::db_undo_map::{BindOutcome, TokenNumbering, UndoMap};
use crate::document::{DocumentId, PendingStep, Replica};
use crate::messages;
use rune_core::buffer::AppliedEdit;
use rune_core::undo::{EditKind, Step};
#[cfg(test)]
use rune_db::BlobHash;
use rune_db::LoadResult;

pub fn handle_load_ack(
    app: &mut App,
    id: DocumentId,
    load_result: LoadResult,
    issue: LoadIssue,
    effects: &mut crate::runtime::Effects,
) {
    if app
        .doc(id)
        .is_some_and(|doc| doc.resolved_path() != Some(&issue.path))
    {
        detach_unrecoverable(
            app,
            id,
            format!(
                "internal error: its recovery data was loaded for its old name, {}",
                crate::rename::display_name(issue.path.as_path())
            ),
        );
        return;
    }
    let reunion = reunite::reunite_external_rename(app, id, &load_result, issue.purpose, effects);
    let shared_row = load_result.doc_id.0;
    match reunion {
        reunite::Reunion::Followed => return,
        reunite::Reunion::KeptBoth { prior } => {
            adopt_load(app, id, load_result, Some(issue.issued_version));
            reunite::give_own_row(app, prior, shared_row);
            return;
        }
        reunite::Reunion::Apart => {}
    }
    match issue.purpose {
        LoadPurpose::Rebaseline { expect_row } => {
            rebaseline_load(app, id, &load_result, expect_row)
        }
        LoadPurpose::Recover => adopt_load(app, id, load_result, Some(issue.issued_version)),
    }
}

fn baseline_of(app: &mut App, id: DocumentId, load_result: &LoadResult) -> Option<rune_db::ObsId> {
    let baseline = load_result.saved_obs;
    if baseline.is_none() {
        detach_unrecoverable(app, id, "load returned no baseline observation");
    }
    baseline
}

fn rebaseline_load(
    app: &mut App,
    id: DocumentId,
    load_result: &LoadResult,
    expect_row: Option<i64>,
) {
    let Some(expect_obs) = baseline_of(app, id, load_result) else {
        return;
    };
    let loaded_row = load_result.doc_id.0;
    let writer_kept_numbering = expect_row == Some(loaded_row);
    let still_bound_there = app.doc_db_id(id) == Some(loaded_row);
    if writer_kept_numbering && !still_bound_there {
        messages::history_loss(
            app,
            messages::Severity::Warn,
            id,
            "undo history for this tab may no longer be recoverable step by step \u{2014} save to settle it",
        );
        return;
    }
    app.rebaseline_file_binding(loaded_row, expect_obs);
    let mode = if writer_kept_numbering {
        BindMode::Preserved
    } else {
        BindMode::Restarted
    };
    let pending = install_doc_db(app, id, load_result, mode);
    crate::db_enqueue::replay_pending(app, id, pending);
}

/// Binds a freshly loaded document row to tab `id`: restores the stored
/// lineage and unsaved text into the tab, reports what could not be
/// restored, and installs the binding. Every first bind of a file-backed
/// tab, the in-app open and the launch-time open alike, goes through here.
pub fn adopt_load(
    app: &mut App,
    id: DocumentId,
    load_result: LoadResult,
    issued_version: Option<u64>,
) {
    let Some(expect_obs) = baseline_of(app, id, &load_result) else {
        return;
    };

    if app.merge.doc() == Some(id) {
        crate::merge::auto_exit(app);
    }
    let Some(restored) = history::restore(app, id, &load_result, issued_version) else {
        return;
    };
    let adopted = restored
        .hydration
        .as_ref()
        .is_some_and(crate::document::Hydration::installed_draft);
    match restored.hydration {
        Some(
            crate::document::Hydration::Adopted | crate::document::Hydration::AdoptedMuchShorter,
        ) if load_result.sync.kind == rune_db::SyncKind::Diverged
            && load_result.resumable_merge.is_none() =>
        {
            let merge = crate::global::label_for(crate::global::GlobalCommand::Merge);
            messages::warn(
                app,
                format!(
                    "recovered unsaved changes — the file on disk has changed since \u{21c4} {merge} to reconcile"
                ),
            );
        }
        Some(
            crate::document::Hydration::Adopted | crate::document::Hydration::AdoptedMuchShorter,
        ) if load_result.sync.kind == rune_db::SyncKind::DiskAhead
            && load_result.resumable_merge.is_none() =>
        {
            let merge = crate::global::label_for(crate::global::GlobalCommand::Merge);
            messages::warn(
                app,
                format!(
                    "the file changed on disk \u{2014} your version is kept; \u{21c4} {merge} to reconcile"
                ),
            );
        }
        Some(crate::document::Hydration::AdoptedMuchShorter) => {
            messages::warn(
                app,
                "recovered unsaved changes — much shorter than the file on disk; undo steps back, saving replaces the file",
            );
        }
        Some(crate::document::Hydration::Adopted) => {
            messages::info(app, "recovered unsaved changes");
        }
        Some(crate::document::Hydration::NoChange) | None => {
            if load_result.disk_moved_under_clean_buffer {
                let name = app.doc(id).map_or("the file", |doc| doc.file_name());
                let undo = if restored.declined.is_none() {
                    " (undo to see the previous)"
                } else {
                    ""
                };
                let notice =
                    format!("{name} changed on disk \u{2014} showing the new version{undo}");
                messages::info(app, notice);
            }
        }
    }
    history::report_history(app, id, &load_result, restored.declined);
    app.install_or_join_file_binding(load_result.doc_id.0, Some(expect_obs));
    let pending = install_doc_db(app, id, &load_result, restored.mode);
    crate::db_enqueue::replay_pending(app, id, pending);
    let Some(doc) = app.doc_mut(id) else { return };
    doc.last_sync = Some(load_result.sync.kind);
    doc.nlink = Some(load_result.nlink);
    warn_hard_links(app, load_result.nlink);
    if adopted && let Some(resume) = load_result.resumable_merge {
        crate::merge::resume_from_store(
            app,
            id,
            &resume.blocks_json,
            resume.theirs_obs,
            resume.theirs_text,
        );
    }
}

fn doc_db_for(
    row_id: i64,
    publish: PublishMode,
    history: &rune_db::Lineage,
    mode: BindMode,
) -> DocDb {
    let mut doc_db = DocDb::new(row_id, publish, history.position_seq());
    if matches!(mode, BindMode::Seeded { .. }) {
        doc_db.token_origin = rune_db::TokenOrigin::from_lineage(history);
    }
    doc_db
}

fn install_doc_db(
    app: &mut App,
    id: DocumentId,
    load_result: &LoadResult,
    mode: BindMode,
) -> Vec<PendingStep> {
    let doc_db = doc_db_for(
        load_result.doc_id.0,
        PublishMode::OverwriteExisting,
        &load_result.history,
        mode,
    );
    bind_document_row(
        app,
        id,
        doc_db,
        &load_result.recovered.content,
        mode,
        load_result.word_wrap,
    )
}

#[derive(Clone, Copy)]
enum BindMode {
    Restarted,
    Seeded { pos: usize },
    Preserved,
}

impl BindMode {
    fn numbering(self) -> TokenNumbering {
        match self {
            BindMode::Seeded { pos } => TokenNumbering::Seeded {
                lineage_len: crate::db_enqueue::journal_i64(pos),
            },
            BindMode::Restarted | BindMode::Preserved => TokenNumbering::FromBridge,
        }
    }
}

struct PriorBinding {
    db_id: i64,
    last_known_seq: rune_db::Seq,
    pending_rebase: Option<Step>,
    token: rune_db::BindingToken,
    token_origin: rune_db::TokenOrigin,
    undo: UndoMap,
    diverged: bool,
    journal: JournalSync,
    synced_content: String,
}

fn bind_document_row(
    app: &mut App,
    id: DocumentId,
    doc_db: DocDb,
    row_content: &str,
    mode: BindMode,
    stored_wrap: Option<rune_db::WordWrap>,
) -> Vec<PendingStep> {
    let prior_row = app.doc_db_id(id);
    let pending = replace_binding(app, id, doc_db, row_content, mode);
    crate::commands::wrap::settle_on_bind(app, id, prior_row, stored_wrap);
    pending
}

fn replace_binding(
    app: &mut App,
    id: DocumentId,
    mut doc_db: DocDb,
    row_content: &str,
    mode: BindMode,
) -> Vec<PendingStep> {
    let new_db_id = doc_db.db_id;
    app.set_shared_content(new_db_id, row_content);
    let Some(doc) = app.doc_mut(id) else {
        return Vec::new();
    };
    let prior = doc.doc_db_mut().map(|db| PriorBinding {
        db_id: db.db_id,
        last_known_seq: db.last_known_seq,
        pending_rebase: db.pending_rebase.take(),
        token: db.token,
        token_origin: db.token_origin.clone(),
        undo: db.undo,
        diverged: db.diverged,
        journal: db.journal,
        synced_content: db.synced_content.clone(),
    });
    let window = doc.replica.take_window();
    let journal_pos = doc.journal.pos();
    let mirrored_steps = window.mirrored_steps(journal_pos);
    let mut pending = window.pending;
    let local_pos = crate::db_enqueue::journal_i64(journal_pos);
    match prior {
        Some(prior) if prior.db_id == new_db_id => {
            match mode {
                BindMode::Preserved => {
                    doc_db.token = prior.token;
                    doc_db.token_origin = prior.token_origin;
                    doc_db.undo = prior.undo;
                    doc_db.diverged = prior.diverged;
                    doc_db.journal = prior.journal;
                    doc_db.synced_content = prior.synced_content;
                }
                BindMode::Restarted | BindMode::Seeded { .. } => {
                    doc_db.journal = prior.journal.after_restart();
                    doc_db.diverged = doc.buffer().content() != row_content;
                    doc_db.synced_content = row_content.to_string();
                    doc_db.undo = UndoMap::of_bind(BindOutcome {
                        local_pos,
                        numbering: mode.numbering(),
                        bridged: false,
                        replayed: 0,
                    });
                }
            }
            doc_db.last_known_seq = doc_db.last_known_seq.max(prior.last_known_seq);
            doc_db.pending_rebase = prior.pending_rebase;
            doc.replica = Replica::Bound(doc_db);
            pending
        }
        prior => {
            let flush_now = !pending.is_empty() && mirrored_steps.is_none();
            let base = match (window.base, mirrored_steps) {
                (Some(base), Some(_)) => base,
                _ => {
                    pending.clear();
                    doc.buffer().content().to_string()
                }
            };
            let bridged = base != row_content;
            if bridged {
                doc_db.pending_rebase = Some(Step {
                    edits: vec![AppliedEdit {
                        start: 0,
                        end: row_content.len(),
                        deleted: row_content.to_string(),
                        insert: base,
                    }],
                    kind: EditKind::Other,
                    ..Step::default()
                });
            }
            doc_db.synced_content = row_content.to_string();
            doc_db.undo = UndoMap::of_bind(BindOutcome {
                local_pos,
                numbering: mode.numbering(),
                bridged,
                replayed: crate::db_enqueue::journal_i64(mirrored_steps.unwrap_or(0)),
            });
            doc.replica = Replica::Bound(doc_db);
            if let Some(prior) = prior {
                app.prune_file_binding(prior.db_id);
            }
            if flush_now {
                crate::db_enqueue::flush_pending_rebase(app, id);
            }
            pending
        }
    }
}

pub(crate) fn detach_unrecoverable(app: &mut App, id: DocumentId, reason: impl std::fmt::Display) {
    detach_file_binding(app, id);
    let text = match app.doc(id) {
        Some(doc) => format!(
            "crash recovery unavailable for {}: {reason}",
            doc.file_name()
        ),
        None => format!("crash recovery unavailable: {reason}"),
    };
    messages::error(app, text);
}

fn detach_file_binding(app: &mut App, id: DocumentId) {
    let old_db_id = app.doc_db_id(id);
    if let Some(doc) = app.doc_mut(id) {
        doc.replica.detach();
    }
    if let Some(db_id) = old_db_id {
        app.prune_file_binding(db_id);
    }
}

pub fn warn_hard_links(app: &mut App, nlink: i64) {
    if nlink > 1 {
        messages::warn(
            app,
            format!(
                "this file has {nlink} hard links \u{2014} saving replaces it atomically, so the other links keep the old content"
            ),
        );
    }
}

/// `id` no longer live (an ack racing a future close) is a correct, silent
/// drop — the document it would have updated is already gone.
pub fn resolve_append_ack(app: &mut App, id: DocumentId, seq: rune_db::Seq) {
    let Some(doc) = app.doc_mut(id) else { return };
    if let Some(doc_db) = doc.doc_db_mut() {
        doc_db.resolve_append_ack(seq);
    }
}

pub fn handle_create_scratch_ack(
    app: &mut App,
    id: DocumentId,
    row_id: i64,
    scratch_name: Option<&std::path::Path>,
) {
    let Some(doc) = app.doc(id) else {
        crate::db_enqueue::forget_scratch(app, id, crate::db::DraftRow::just_created(row_id));
        return;
    };
    if doc.path() == scratch_name {
        bind_scratch_doc(app, id, row_id);
        return;
    }
    let shown = doc.file_name().to_string();
    crate::db_enqueue::forget_scratch(app, id, crate::db::DraftRow::just_created(row_id));
    messages::error(
        app,
        format!("internal error: a recovery row arrived for {shown} after it already had a file"),
    );
}

pub fn bind_scratch_doc(app: &mut App, id: DocumentId, row_id: i64) {
    bind_scratch_row(
        app,
        id,
        row_id,
        &rune_db::Lineage::default(),
        "",
        BindMode::Restarted,
        None,
    );
}

fn bind_scratch_row(
    app: &mut App,
    id: DocumentId,
    row_id: i64,
    history: &rune_db::Lineage,
    row_content: &str,
    mode: BindMode,
    stored_wrap: Option<rune_db::WordWrap>,
) {
    if app.doc(id).is_none() {
        return;
    }
    let doc_db = doc_db_for(row_id, PublishMode::CreateOnly, history, mode);
    let pending = bind_document_row(app, id, doc_db, row_content, mode, stored_wrap);
    crate::db_enqueue::flush_pending_rebase(app, id);
    app.install_or_join_file_binding(row_id, None);
    crate::db_enqueue::replay_pending(app, id, pending);
}

pub fn adopt_scratch_doc(
    app: &mut App,
    id: DocumentId,
    row_id: i64,
    recovery: &rune_db::ScratchRecovery,
) {
    history::adopt_scratch(app, id, row_id, recovery);
}

pub fn adopt_unbound_scratch(app: &mut App, id: DocumentId, recovery: &rune_db::ScratchRecovery) {
    history::adopt_unbound_scratch(app, id, recovery);
}

#[cfg(test)]
#[path = "db_ack_history_tests.rs"]
mod history_tests;

#[path = "db_ack_history.rs"]
mod history;

#[cfg(test)]
#[path = "db_ack_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "db_ack_rebind_tests.rs"]
mod rebind_tests;

#[path = "db_ack_reunite.rs"]
mod reunite;
