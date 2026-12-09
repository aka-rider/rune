use super::detach_file_binding;
use crate::app::App;
use crate::db::LoadPurpose;
use crate::document::{Document, DocumentId, RowWait};
use crate::messages;
use rune_db::LoadResult;

/// An external rename O -> N with a tab still open at O makes opening N
/// mint a duplicate: the fresh document is bound to N, while the store
/// finds the same file by inode and reports `renamed_from = O`. The tab at
/// O carries the user's undo history, so it follows its file to N and the
/// just-minted duplicate retires — unless either side holds anything
/// unsettled, in which case both tabs stay. The fresh tab journals into a
/// temporary draft row of its own at once; the tab at O moves to a draft
/// row of its own once no save or merge holds it, and only then does the
/// fresh tab re-baseline onto the file's row, carrying its text across.
pub(super) fn reunite_external_rename(
    app: &mut App,
    id: DocumentId,
    load_result: &LoadResult,
    purpose: LoadPurpose,
    effects: &mut crate::runtime::Effects,
) -> Reunion {
    let Some(renamed_from) = load_result.renamed_from.as_deref() else {
        return Reunion::Apart;
    };
    if !matches!(purpose, LoadPurpose::Recover) {
        return Reunion::Apart;
    }
    let old_path = std::path::Path::new(renamed_from);
    let Some(new_path) = app.doc(id).and_then(Document::resolved_path).cloned() else {
        return Reunion::Apart;
    };
    if new_path.as_path() == old_path {
        return Reunion::Apart;
    }
    let Some(prior) = app
        .documents
        .iter()
        .find(|(other, doc)| **other != id && doc.path() == Some(old_path))
        .map(|(other, _)| *other)
    else {
        return Reunion::Apart;
    };
    let (old_label, new_label) = rename_labels(old_path, new_path.as_path());
    let fresh_untouched = app
        .doc(id)
        .is_some_and(|doc| !doc.is_dirty() && !doc.save_in_flight())
        && app.rename.doc() != Some(id);
    let prior_settled = app
        .doc(prior)
        .is_some_and(|doc| !doc.is_dirty() && !doc.save_in_flight())
        && app.merge.doc() != Some(prior);
    if !fresh_untouched || !prior_settled {
        messages::warn(
            app,
            format!(
                "{old_label} was renamed to {new_label} on disk \u{2014} it is open in another tab with unsettled changes, so both tabs were kept"
            ),
        );
        return Reunion::KeptBoth { prior };
    }
    app.rebind_document_path(prior, new_path.clone());
    let _ = crate::workspace::close_now(app, id, effects);
    crate::workspace::switch_to(app, prior);
    if !crate::db_enqueue::load_document_best_effort(app, prior, &new_path) {
        detach_file_binding(app, prior);
    }
    messages::info(
        app,
        format!("{old_label} was renamed to {new_label} on disk \u{2014} its open tab followed"),
    );
    Reunion::Followed
}

pub(super) enum Reunion {
    Apart,
    Followed,
    KeptBoth { prior: DocumentId },
}

pub(super) fn await_row(app: &mut App, id: DocumentId, holder: DocumentId, row: i64) {
    detach_file_binding(app, id);
    if let Some(doc) = app.doc_mut(id) {
        doc.awaiting_row = Some(RowWait { holder, row });
    }
    crate::db_enqueue::create_scratch(app, id);
}

pub(crate) fn settle_row_waits(app: &mut App) {
    let waiting: Vec<(DocumentId, RowWait)> = app
        .documents
        .iter()
        .filter_map(|(&id, doc)| doc.awaiting_row.map(|wait| (id, wait)))
        .collect();
    for (id, wait) in waiting {
        settle_row_wait(app, id, wait);
    }
}

fn settle_row_wait(app: &mut App, id: DocumentId, wait: RowWait) {
    let held = app.doc_db_id(wait.holder) == Some(wait.row);
    let holder_busy = app.doc(wait.holder).is_some_and(Document::save_in_flight)
        || app.merge.doc() == Some(wait.holder);
    if held && holder_busy {
        return;
    }
    if let Some(doc) = app.doc_mut(id) {
        doc.awaiting_row = None;
    }
    if held {
        detach_file_binding(app, wait.holder);
        crate::db_enqueue::create_scratch(app, wait.holder);
    }
    let Some(path) = app.doc(id).and_then(Document::resolved_path).cloned() else {
        return;
    };
    if !crate::db_enqueue::load_document(app, id, &path, crate::db_enqueue::LoadIntent::Rebaseline)
    {
        super::detach_unrecoverable(app, id, "its recovery load could not be issued");
    }
}

fn rename_labels(old: &std::path::Path, new: &std::path::Path) -> (String, String) {
    let name = |path: &std::path::Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
    };
    match (name(old), name(new)) {
        (Some(old_name), Some(new_name)) if old_name != new_name => (old_name, new_name),
        _ => (old.display().to_string(), new.display().to_string()),
    }
}
