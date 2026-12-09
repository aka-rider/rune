use rune_db::{DbFailure, FailureKind};

use crate::app::App;
use crate::db::{JournalSync, PendingOp};
use crate::document::{DocumentId, Replica};
use crate::{materialize_ack, messages};

pub(crate) enum Reach {
    StoreWide,
    Scoped(DbFailure),
}

pub(crate) fn degrade_if_store_wide(app: &mut App, error: &rune_db::Error) -> Reach {
    let failure = DbFailure::from(error);
    if failure.kind.is_store_wide() {
        materialize_ack::on_store_failure(app, &failure.message);
        Reach::StoreWide
    } else {
        Reach::Scoped(failure)
    }
}

pub(crate) fn enqueue_failed(app: &mut App, pending: PendingOp, error: &rune_db::Error) {
    if let Reach::Scoped(failure) = degrade_if_store_wide(app, error) {
        route(app, None, Some(pending), failure);
    }
}

pub(crate) fn route(
    app: &mut App,
    op_id: Option<u64>,
    pending: Option<PendingOp>,
    failure: DbFailure,
) {
    let Some(pending) = pending else {
        unattributed(app, &failure);
        return;
    };
    if let Some(token) = pending.write_token {
        journal_write_failed(app, pending.doc, token, failure);
    } else if pending.doc_scoped {
        doc_op_failed(app, &pending, &failure);
    } else if failure.kind.is_store_wide() {
        materialize_ack::on_store_failure(app, &failure.message);
    } else {
        own_op_failed(app, op_id, pending.doc, &failure);
    }
}

pub(crate) fn write_landed(app: &mut App, id: DocumentId, token: rune_db::BindingToken) {
    let healed = app
        .doc_mut(id)
        .and_then(crate::document::Document::doc_db_mut)
        .is_some_and(|doc_db| doc_db.write_landed(token));
    if healed {
        messages::supersede(app, messages::MessageKey::JournalLag(id));
    }
}

pub(crate) fn trim_failed(app: &mut App, id: DocumentId, failure: &DbFailure) {
    let name = app
        .doc(id)
        .map_or_else(String::new, |doc| doc.file_name().to_string());
    messages::warn(
        app,
        format!(
            "{name}: recovery could not trim old undo history ({failure}); your edits are still recorded, and the trim retries later"
        ),
    );
}

fn unattributed(app: &mut App, failure: &DbFailure) {
    if failure.kind.is_store_wide() {
        materialize_ack::on_store_failure(app, &failure.message);
    } else {
        messages::error(app, format!("recovery store: {failure}"));
    }
}

fn journal_write_failed(
    app: &mut App,
    id: DocumentId,
    token: rune_db::BindingToken,
    failure: DbFailure,
) {
    if failure.kind.is_store_wide() {
        materialize_ack::on_store_failure(app, &failure.message);
        return;
    }
    let Some(doc) = app.doc_mut(id) else {
        messages::warn(
            app,
            format!("a recovery write for a closed document failed: {failure}"),
        );
        return;
    };
    let name = doc.file_name().to_string();
    let Some(doc_db) = doc.doc_db_mut() else {
        return;
    };
    let healed_by_the_bridge = doc_db.journal == JournalSync::BridgeSent && doc_db.token != token;
    if healed_by_the_bridge {
        return;
    }
    if failure.kind == FailureKind::RowGone {
        crate::db_ack::detach_unrecoverable(app, id, &failure);
        return;
    }
    let first_failure = doc_db.journal == JournalSync::InSync;
    doc_db.journal = JournalSync::NeedsBridge;
    doc_db.lag_reason = Some(failure.message.clone());
    if first_failure {
        messages::error_keyed(
            app,
            messages::MessageKey::JournalLag(id),
            format!(
                "{name}: recovery could not record your last change ({failure}); it retries on your next edit"
            ),
        );
    }
}

fn doc_op_failed(app: &mut App, pending: &PendingOp, failure: &DbFailure) {
    let failed_load_was_binding = pending.load.is_some()
        && app
            .doc(pending.doc)
            .is_some_and(|doc| matches!(doc.replica, Replica::Binding { .. }));
    if failed_load_was_binding {
        crate::db_ack::detach_unrecoverable(app, pending.doc, failure);
        return;
    }
    let text = match app.doc(pending.doc) {
        Some(doc) => format!("{}: {failure}", doc.file_name()),
        None => format!("recovery: {failure}"),
    };
    messages::error(app, text);
}

fn own_op_failed(app: &mut App, op_id: Option<u64>, id: DocumentId, failure: &DbFailure) {
    let Some(doc) = app.doc(id) else {
        messages::error(app, format!("recovery: {failure}"));
        return;
    };
    if matches!(doc.replica, Replica::Binding { .. }) {
        crate::db_ack::detach_unrecoverable(app, id, failure);
    } else if op_id.is_some() && (doc.prep_op() == op_id || doc.record_op() == op_id) {
        materialize_ack::fail_saves_of(app, id, &failure.message);
    } else {
        let text = format!("{}: {failure}", doc.file_name());
        messages::error(app, text);
    }
}
