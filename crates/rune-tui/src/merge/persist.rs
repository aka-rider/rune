use rune_db::{MergeCloseState, ObsId};
use serde::{Deserialize, Serialize};

use crate::app::App;
use crate::db::PendingOp;
use crate::db_failure::{Reach, degrade_if_store_wide};
use crate::document::DocumentId;
use crate::messages;

use super::session::{Block, Conflict, ConflictBlock, MergeSession};
use super::state::MergeState;

#[derive(Serialize, Deserialize)]
struct BlocksPayload {
    blocks: Vec<Block>,
    conflicts: Vec<Conflict>,
}

fn blocks_json(pairs: &[ConflictBlock]) -> Option<String> {
    let blocks = pairs.iter().map(|p| p.block.clone()).collect();
    let conflicts = pairs.iter().map(|p| p.conflict.clone()).collect();
    serde_json::to_string(&BlocksPayload { blocks, conflicts }).ok()
}

fn pairs_from_payload(payload: BlocksPayload) -> Vec<ConflictBlock> {
    payload
        .blocks
        .into_iter()
        .zip(payload.conflicts)
        .map(|(block, conflict)| ConflictBlock { conflict, block })
        .collect()
}

pub(super) fn enqueue_merge_open(
    app: &mut App,
    doc: DocumentId,
    base_obs: Option<ObsId>,
    theirs_obs: ObsId,
    content: &str,
    pairs: &[ConflictBlock],
) {
    let Some(json) = blocks_json(pairs) else {
        messages::error(app, "merge state not persisted — could not be encoded");
        return;
    };
    enqueue(app, doc, |store, db_id| {
        store.merge_open(rune_db::DocId(db_id), base_obs, theirs_obs, content, &json)
    });
}

pub(super) fn enqueue_merge_progress(
    app: &mut App,
    doc: DocumentId,
    content: &str,
    pairs: &[ConflictBlock],
) {
    let Some(json) = blocks_json(pairs) else {
        messages::error(app, "merge state not persisted — could not be encoded");
        return;
    };
    enqueue(app, doc, |store, db_id| {
        store.merge_progress(rune_db::DocId(db_id), content, &json)
    });
}

pub(super) fn enqueue_merge_close(app: &mut App, doc: DocumentId, state: MergeCloseState) {
    enqueue(app, doc, |store, db_id| {
        store.merge_close(rune_db::DocId(db_id), state)
    });
}

fn enqueue(
    app: &mut App,
    doc: DocumentId,
    submit: impl FnOnce(&rune_db::Store, i64) -> Result<u64, rune_db::Error>,
) {
    let Some(db_id) = app.doc_db_id(doc) else {
        return;
    };
    let Some(db) = app.db.as_ref() else { return };
    if db.degraded {
        return;
    }
    match submit(&db.store, db_id) {
        Ok(op_id) => {
            app.db_ops.insert(op_id, PendingOp::new(doc));
        }
        Err(e) => {
            if let Reach::Scoped(failure) = degrade_if_store_wide(app, &e) {
                messages::warn(
                    app,
                    format!("merge progress not recorded \u{2014} {failure}"),
                );
            }
        }
    }
}

pub(crate) fn resume_from_store(
    app: &mut App,
    doc: DocumentId,
    blocks_json: &str,
    theirs_obs: ObsId,
    theirs_text: String,
) {
    const UNREADABLE: &str = "merge not resumed — stored merge state could not be read";
    if let MergeState::Active {
        doc: active_doc, ..
    } = &app.merge
        && *active_doc != doc
    {
        messages::warn(
            app,
            "merge not resumed — another document's merge is already active",
        );
        return;
    }
    let Ok(payload) = serde_json::from_str::<BlocksPayload>(blocks_json) else {
        messages::error(app, UNREADABLE);
        return;
    };
    let Some(document) = app.doc(doc) else { return };
    let buffer_len = document.buffer().content().len();
    let install_pos = document.journal.pos();
    if payload.blocks.len() != payload.conflicts.len()
        || !ranges_well_formed(&payload.blocks, buffer_len)
    {
        messages::error(app, UNREADABLE);
        return;
    }
    let pairs = pairs_from_payload(payload);

    let unresolved = pairs
        .iter()
        .filter(|p| !p.block.resolution.is_resolved())
        .count();
    if unresolved == 0 {
        enqueue_merge_close(app, doc, MergeCloseState::Completed);
        return;
    }

    let content = document.buffer().content().to_string();
    let Some(pane_theirs_text) = reconstruct_theirs(&content, &pairs) else {
        messages::error(app, UNREADABLE);
        return;
    };
    enqueue_merge_progress(app, doc, &content, &pairs);

    let saved_display_name = super::install_resolver_display_name(app, doc);

    let cur = pairs
        .iter()
        .position(|p| !p.block.resolution.is_resolved())
        .unwrap_or(0);
    let target = pairs.get(cur).map_or(0, |p| p.block.range.start);
    crate::diff_view::install_text(app, doc, pane_theirs_text, "disk".to_string());
    app.merge = MergeState::Active {
        doc,
        session: MergeSession {
            conflicts: pairs,
            cur,
            saved_display_name,
            theirs_obs,
            theirs_text,
            install_pos,
        },
    };
    if let Some(d) = app.doc_mut(doc) {
        let clamped = rune_core::buffer::clamp_to_char_boundary(d.buffer().content(), target);
        d.move_cursors_closing_undo_group(rune_core::cursor::CursorSet::new(clamped));
    }
    messages::info(app, format!("merge resumed — {unresolved} conflict(s)"));
}

fn ranges_well_formed(blocks: &[Block], buffer_len: usize) -> bool {
    let mut sorted: Vec<&Block> = blocks.iter().collect();
    sorted.sort_by_key(|b| b.range.start);
    let mut prev_end = 0usize;
    for b in sorted {
        if b.range.start > b.range.end || b.range.end > buffer_len || b.range.start < prev_end {
            return false;
        }
        prev_end = b.range.end;
    }
    true
}

fn reconstruct_theirs(content: &str, pairs: &[ConflictBlock]) -> Option<String> {
    let mut ordered: Vec<&ConflictBlock> = pairs.iter().collect();
    ordered.sort_by_key(|p| p.block.range.start);
    let mut out = String::new();
    let mut at = 0usize;
    for pair in ordered {
        if pair.block.range.start < at {
            return None;
        }
        out.push_str(content.get(at..pair.block.range.start)?);
        out.push_str(&pair.conflict.theirs);
        at = pair.block.range.end;
    }
    out.push_str(content.get(at..)?);
    Some(out)
}

#[cfg(test)]
#[path = "persist_tests.rs"]
mod tests;
