use rune_db::{StoredWrap, WordWrap};
use rune_syntax::wrap::WrapMode;

use crate::app::App;
use crate::document::DocumentId;
use crate::messages;

pub fn toggle(app: &mut App) {
    let id = app.active;
    let mode = app.active_doc_mut().viewport.toggle_wrap();
    match (app.db.as_ref(), app.doc_db_id(id)) {
        (None, _) => report_unsaved(app, "there is no recovery store"),
        (Some(db), _) if db.degraded => report_unsaved(app, "the recovery store is degraded"),
        (Some(_), None) => {}
        (Some(_), Some(row)) => enqueue(app, row, mode),
    }
    let message = match mode {
        WrapMode::Soft => "Word wrap: on",
        WrapMode::Off => "Word wrap: off",
    };
    messages::info(app, message);
}

pub(crate) fn settle_on_bind(
    app: &mut App,
    id: DocumentId,
    prior_row: Option<i64>,
    stored: StoredWrap,
) {
    let Some(row) = app.doc_db_id(id) else { return };
    if prior_row == Some(row) {
        return;
    }
    let Some(doc) = app.doc_mut(id) else { return };
    let current = doc.viewport.wrap_mode;
    let shown = match (prior_row, stored) {
        (None, StoredWrap::Chosen(stored)) if !doc.viewport.wrap_chosen => from_store(stored),
        _ => current,
    };
    if shown != current {
        doc.viewport.set_wrap(shown);
    }
    let stored_mode = stored.chosen().map_or(WrapMode::default(), from_store);
    if shown != stored_mode && app.db.as_ref().is_some_and(|db| !db.degraded) {
        enqueue(app, row, shown);
    }
}

fn enqueue(app: &mut App, row: i64, mode: WrapMode) {
    let Some(db) = app.db.as_ref() else { return };
    match db.store.set_word_wrap(rune_db::DocId(row), to_store(mode)) {
        Ok(op_id) => {
            app.wrap_ops.insert(op_id);
        }
        Err(e) => messages::error(app, format!("word wrap not saved: {e}")),
    }
}

fn report_unsaved(app: &mut App, reason: &str) {
    messages::warn(
        app,
        format!("word wrap not saved: {reason}, so the choice lasts until you quit"),
    );
}

fn to_store(mode: WrapMode) -> WordWrap {
    match mode {
        WrapMode::Soft => WordWrap::On,
        WrapMode::Off => WordWrap::Off,
    }
}

fn from_store(stored: WordWrap) -> WrapMode {
    match stored {
        WordWrap::On => WrapMode::Soft,
        WordWrap::Off => WrapMode::Off,
    }
}
