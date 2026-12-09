use super::{BindMode, RowClaim, bind_document_row, claim_row, doc_db_for, history};
use crate::app::App;
use crate::db::PublishMode;
use crate::document::DocumentId;
use crate::messages;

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
    let Some(claim) = claim_row(app, id, row_id) else {
        return;
    };
    bind_scratch_row(
        app,
        id,
        claim,
        &rune_db::Lineage::default(),
        "",
        BindMode::Restarted,
        rune_db::StoredWrap::Unset,
    );
}

pub(super) fn bind_scratch_row(
    app: &mut App,
    id: DocumentId,
    claim: RowClaim,
    history: &rune_db::Lineage,
    row_content: &str,
    mode: BindMode,
    stored_wrap: rune_db::StoredWrap,
) {
    if app.doc(id).is_none() {
        return;
    }
    let doc_db = doc_db_for(claim, PublishMode::CreateOnly, history, mode);
    let pending = bind_document_row(app, id, doc_db, row_content, mode, stored_wrap);
    crate::db_enqueue::flush_pending_rebase(app, id);
    app.install_file_binding(claim.row, None);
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
