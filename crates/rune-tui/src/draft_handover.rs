use rune_core::buffer::Edit;
use rune_core::undo::EditKind;
use rune_db::NamedDraft;

use crate::app::App;
use crate::commands::edit_core::apply_edit_batch_with_cursors;
use crate::db::DraftRow;
use crate::document::DocumentId;
use crate::launch::ScratchDoc;
use crate::{messages, workspace};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Handover {
    row: DraftRow,
    text: String,
    file_changed: bool,
}

pub(crate) fn open_in_its_file(app: &mut App, draft: &ScratchDoc, named: &NamedDraft) -> bool {
    let Some(id) = workspace::open_path(app, &named.path) else {
        return false;
    };
    let Some(doc) = app.doc_mut(id) else {
        return false;
    };
    doc.handover = Some(Handover {
        row: DraftRow::just_created(draft.db_id),
        text: draft.recovery.recovered.content.clone(),
        file_changed: named.file_changed,
    });
    true
}

pub(crate) fn land(app: &mut App, id: DocumentId) {
    let Some(handover) = app.doc_mut(id).and_then(|doc| doc.handover.take()) else {
        return;
    };
    let Some(doc) = app.doc(id) else { return };
    let name = doc.file_name().to_string();
    let cursors_before = doc.cursors().clone();
    let edit = Edit {
        start: 0,
        end: doc.buffer().content().len(),
        insert: handover.text,
    };
    let applied = apply_edit_batch_with_cursors(
        app,
        id,
        vec![(edit, cursors_before.primary().id)],
        &cursors_before,
        EditKind::Other,
        crate::find::replace::collapsed_after_the_last_edit,
    );
    if !applied {
        messages::warn(
            app,
            format!(
                "{name}: a draft saved to it could not be restored \u{2014} it stays in recovery"
            ),
        );
        return;
    }
    crate::db_enqueue::forget_scratch(app, id, handover.row);
    if handover.file_changed {
        messages::warn(
            app,
            format!(
                "{name} changed on disk after a draft was saved to it \u{2014} the draft is shown as unsaved changes; undo shows the file on disk"
            ),
        );
    } else {
        messages::info(
            app,
            format!("{name}: recovered unsaved changes from its draft"),
        );
    }
}
