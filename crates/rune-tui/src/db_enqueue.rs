use rune_core::buffer::AppliedEdit;
use rune_core::cursor::Cursor;
use rune_core::undo::EditKind;

use rune_db::EditBatch;

use crate::app::App;
use crate::db::{JournalSync, LoadIssue, LoadPurpose, PendingOp, Refused};
use crate::db_failure::enqueue_failed;
use crate::db_undo_map::UndoMap;
use crate::document::{DocumentId, PendingStep, Replica, ReplicaStep};

pub fn append_edit(
    app: &mut App,
    id: DocumentId,
    edits: &[AppliedEdit],
    cursors_before: &[Cursor],
    cursors_after: &[Cursor],
    kind: EditKind,
) {
    let Ok(_) = app.store() else { return };
    let Some(doc) = app.doc_mut(id) else { return };
    if doc.replica.is_binding() {
        doc.replica
            .record_edit(ReplicaStep::new(edits, cursors_before, cursors_after, kind));
        return;
    }
    if doc.replica.is_detached_draft() {
        create_scratch_for_edit(
            app,
            id,
            ReplicaStep::new(edits, cursors_before, cursors_after, kind),
        );
        return;
    }
    if !doc.replica.is_bound() {
        return;
    }
    append_edit_bound(app, id, edits, cursors_before, cursors_after, kind);
}

fn append_edit_bound(
    app: &mut App,
    id: DocumentId,
    edits: &[AppliedEdit],
    cursors_before: &[Cursor],
    cursors_after: &[Cursor],
    kind: EditKind,
) {
    if catch_up(app, id) == CaughtUp::Bridged {
        return;
    }
    send_append(
        app,
        id,
        edits,
        cursors_before,
        cursors_after,
        kind,
        AppendOf::UserEdit,
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaughtUp {
    Level,
    Bridged,
}

pub(crate) fn catch_up(app: &mut App, id: DocumentId) -> CaughtUp {
    let Some(doc_db) = app
        .doc_mut(id)
        .and_then(crate::document::Document::doc_db_mut)
    else {
        return CaughtUp::Level;
    };
    if doc_db.journal == JournalSync::NeedsBridge {
        doc_db.pending_rebase = None;
        rebase(app, id);
        return CaughtUp::Bridged;
    }
    flush_pending_rebase(app, id);
    CaughtUp::Level
}

pub(crate) fn documents_with_lagging_journal(app: &App) -> Vec<DocumentId> {
    app.documents
        .keys()
        .copied()
        .filter(|&id| {
            app.doc(id)
                .and_then(crate::document::Document::doc_db)
                .is_some_and(|doc_db| doc_db.journal == JournalSync::NeedsBridge)
        })
        .collect()
}

pub(crate) fn heal_journals_for_exit(app: &mut App) {
    for id in documents_with_lagging_journal(app) {
        catch_up(app, id);
    }
}

pub(crate) fn flush_pending_rebase(app: &mut App, id: DocumentId) {
    let Some(step) = app
        .doc_mut(id)
        .and_then(crate::document::Document::doc_db_mut)
        .and_then(|db| db.pending_rebase.take())
    else {
        return;
    };
    send_append(
        app,
        id,
        &step.edits,
        &step.cursors_before,
        &step.cursors_after,
        step.kind,
        AppendOf::Bridge,
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppendOf {
    UserEdit,
    Bridge,
}

fn send_append(
    app: &mut App,
    id: DocumentId,
    edits: &[AppliedEdit],
    cursors_before: &[Cursor],
    cursors_after: &[Cursor],
    kind: EditKind,
    of: AppendOf,
) {
    let Some(db_id) = app.doc_db_id(id) else {
        return;
    };
    let resolved_edits = resolve_drift(app, id, db_id, edits);
    let Some(doc_db) = app.doc(id).and_then(crate::document::Document::doc_db) else {
        return;
    };
    let token = doc_db.token;
    let token_origin = doc_db.token_origin.clone();
    let Ok(store) = app.store() else { return };
    let result = store.append_edit(
        rune_db::DocId(db_id),
        token,
        &token_origin,
        EditBatch {
            edits: &resolved_edits,
            cursors_before,
            cursors_after,
            kind,
        },
    );
    match result {
        Ok(op_id) => {
            app.db_ops.insert(op_id, PendingOp::append(id, token));
            if of == AppendOf::UserEdit
                && let Some(doc_db) = app
                    .doc_mut(id)
                    .and_then(crate::document::Document::doc_db_mut)
            {
                doc_db.undo.redo_tail_truncated();
            }
        }
        Err(e) => enqueue_failed(app, PendingOp::append(id, token), &e),
    }
}

// Detects and neutralizes drift between `id`'s own buffer coordinates and
// what `db_id`'s row actually, durably reconstructs to (a sibling binding's
// edits landing in between, or an external reload the buffer never
// adopted): a binding whose buffer no longer matches the shared truth must
// never journal an edit at coordinates computed against its own stale view,
// or the edit lands at the wrong offset in the row's real reconstruction.
//
// Cheap in the ordinary case (a lone, never-diverged binding) — no content
// clone happens at all. Once diverged, a pure single-edit insertion is
// re-targeted to the tail of the row's own current content (an "append
// what I just typed" merge — the only unambiguous translation without a
// real operational-transform engine); anything else falls back to one
// whole-content replace-all — content-correct always, fully surgical only
// when it can be.
fn resolve_drift(
    app: &mut App,
    id: DocumentId,
    db_id: i64,
    edits: &[AppliedEdit],
) -> Vec<AppliedEdit> {
    let needs_check = app
        .doc(id)
        .and_then(crate::document::Document::doc_db)
        .is_some_and(|d| d.diverged)
        || app.documents_bound_to(db_id).len() > 1;
    if !needs_check {
        return edits.to_vec();
    }

    let new_buffer_content = app
        .doc(id)
        .map_or_default(|d| d.buffer().content().to_string());
    let mut diverged = app
        .doc(id)
        .and_then(crate::document::Document::doc_db)
        .is_some_and(|d| d.diverged);
    let shared = app
        .file_binding(db_id)
        .map_or_default(|f| f.shared_content.clone());
    if !diverged {
        let synced = app
            .doc(id)
            .and_then(crate::document::Document::doc_db)
            .map_or_default(|d| d.synced_content.clone());
        diverged = synced != shared;
    }

    let (result, new_shared) = if !diverged {
        (edits.to_vec(), new_buffer_content.clone())
    } else if let [edit] = edits
        && edit.deleted.is_empty()
    {
        let pos = shared.len();
        let new_shared = format!("{shared}{}", edit.insert);
        (
            vec![AppliedEdit {
                start: pos,
                end: pos + edit.insert.len(),
                deleted: String::new(),
                insert: edit.insert.clone(),
            }],
            new_shared,
        )
    } else {
        (
            vec![AppliedEdit {
                start: 0,
                end: shared.len(),
                deleted: shared.clone(),
                insert: new_buffer_content.clone(),
            }],
            new_buffer_content.clone(),
        )
    };

    if let Some(doc_db) = app.doc_mut(id).and_then(|d| d.doc_db_mut()) {
        doc_db.diverged = diverged;
        doc_db.synced_content = new_shared.clone();
    }
    if let Some(fb) = app.file_binding_mut(db_id) {
        fb.shared_content = new_shared;
    }
    result
}

// A count past `i64::MAX` is unreachable for any real journal; saturating
// here keeps the arithmetic total without a panic path.
pub(crate) fn journal_i64(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

pub(crate) fn replay_pending(app: &mut App, id: DocumentId, pending: Vec<PendingStep>) {
    for step in pending {
        match step {
            PendingStep::Edit(step) => append_edit_bound(
                app,
                id,
                &step.edits,
                &step.cursors_before,
                &step.cursors_after,
                step.kind,
            ),
            PendingStep::Move { local_pos } => move_undo_pos_bound(app, id, local_pos),
        }
    }
}

pub fn move_undo_pos(app: &mut App, id: DocumentId, local_pos: usize) {
    let Ok(_) = app.store() else { return };
    if let Some(doc) = app.doc_mut(id)
        && doc.replica.is_binding()
    {
        doc.replica.record_move(local_pos);
        return;
    }
    move_undo_pos_bound(app, id, local_pos);
}

fn move_undo_pos_bound(app: &mut App, id: DocumentId, local_pos: usize) {
    if app.doc_db_id(id).is_none() {
        return;
    }
    if catch_up(app, id) == CaughtUp::Bridged {
        return;
    }
    let Some(doc_db) = app.doc(id).and_then(crate::document::Document::doc_db) else {
        return;
    };
    let db_id = doc_db.db_id;
    let token = doc_db.token;
    let token_origin = doc_db.token_origin.clone();
    let Some(resolved_pos) = doc_db.undo.resolve(journal_i64(local_pos)) else {
        rebase(app, id);
        return;
    };
    let Ok(store) = app.store() else { return };
    let result = store.move_undo_pos(rune_db::DocId(db_id), token, &token_origin, resolved_pos);
    match result {
        Ok(op_id) => {
            app.db_ops
                .insert(op_id, PendingOp::move_undo_pos(id, token));
        }
        Err(e) => enqueue_failed(app, PendingOp::move_undo_pos(id, token), &e),
    }
}

fn rebase(app: &mut App, id: DocumentId) {
    let Some(doc_db) = app
        .doc_mut(id)
        .and_then(crate::document::Document::doc_db_mut)
    else {
        return;
    };
    doc_db.token = rune_db::BindingToken::next();
    doc_db.token_origin = rune_db::TokenOrigin::at(doc_db.last_known_seq);
    doc_db.diverged = false;
    doc_db.journal = JournalSync::BridgeSent;
    send_bridge(app, id);
    let Some(doc) = app.doc_mut(id) else { return };
    let pos = journal_i64(doc.journal.pos());
    let Some(doc_db) = doc.doc_db_mut() else {
        return;
    };
    doc_db.undo = UndoMap::of_rebase(pos);
}

fn send_bridge(app: &mut App, id: DocumentId) {
    let Some(doc) = app.doc(id) else { return };
    let content = doc.buffer().content().to_string();
    let Some(doc_db) = doc.doc_db() else { return };
    let (db_id, token, token_origin) = (doc_db.db_id, doc_db.token, doc_db.token_origin.clone());
    let Ok(store) = app.store() else { return };
    match store.resync_content(rune_db::DocId(db_id), token, &token_origin, &content) {
        Ok(op_id) => {
            app.db_ops.insert(op_id, PendingOp::append(id, token));
            if let Some(doc_db) = app
                .doc_mut(id)
                .and_then(crate::document::Document::doc_db_mut)
            {
                doc_db.synced_content = content.clone();
            }
            if let Some(binding) = app.file_binding_mut(db_id) {
                binding.shared_content = content;
            }
        }
        Err(e) => enqueue_failed(app, PendingOp::append(id, token), &e),
    }
}

#[path = "db_enqueue_load.rs"]
mod db_enqueue_load;
use db_enqueue_load::create_scratch_for_edit;
pub use db_enqueue_load::{
    LoadIntent, create_scratch, forget_scratch, load_document, load_document_best_effort, probe,
};
