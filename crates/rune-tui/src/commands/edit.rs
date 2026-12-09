use rune_core::buffer::{Buffer, Edit};
use rune_core::cursor::{Cursor, CursorId};
use rune_core::undo::EditKind;

use crate::app::App;
use crate::commands::edit_core::commit_edit_batch;
use crate::commands::edit_newline::{self, SmartBackspace};
use crate::commands::nav;
use crate::commands::nav_line;
use crate::document::DocumentId;

pub(crate) fn per_cursor_selection_edits(
    app: &mut App,
    id: DocumentId,
    kind: EditKind,
    text_for: impl Fn(usize, &Cursor, &Buffer) -> String,
    bare: impl Fn(&Buffer, &Cursor) -> Option<(usize, usize)>,
) {
    let Some(doc) = app.doc(id) else { return };
    let cursors_before = doc.cursors().clone();
    let all = cursors_before.all();
    if all.is_empty() {
        return;
    }

    let mut infos: Vec<(Edit, CursorId)> = Vec::new();
    for (i, c) in all.iter().enumerate() {
        let Some(doc) = app.doc(id) else { return };
        let buf = &doc.buffer();
        let edit = if c.has_selection() {
            let (start, end) = c.selection_range();
            Edit {
                start: start.get(),
                end: end.get(),
                insert: text_for(i, c, buf),
            }
        } else if let Some((start, end)) = bare(buf, c) {
            Edit {
                start,
                end,
                insert: text_for(i, c, buf),
            }
        } else {
            continue;
        };
        infos.push((edit, c.id));
    }

    let _ = commit_edit_batch(app, id, infos, &cursors_before, kind);
}

pub fn insert_text(app: &mut App, id: DocumentId, text: &str, kind: EditKind) {
    if text.is_empty() {
        return;
    }
    per_cursor_selection_edits(
        app,
        id,
        kind,
        move |_i, _c, _buf| text.to_string(),
        |_buf, c| Some((c.position.get(), c.position.get())),
    );
}

pub fn insert_char(app: &mut App, id: DocumentId, ch: char) {
    let mut buf = [0u8; 4];
    insert_text(app, id, ch.encode_utf8(&mut buf), EditKind::Insert);
}

pub use crate::commands::undo_walk::{redo, undo};
pub use edit_newline::newline;

pub(crate) fn delete_selection_or_line(app: &mut App, id: DocumentId) {
    per_cursor_selection_edits(
        app,
        id,
        EditKind::Cut,
        |_i, _c, _buf| String::new(),
        |buf, c| Some(nav_line::line_range_incl_newline(buf, c.position.get())),
    );
}

pub fn delete_left(app: &mut App, id: DocumentId) {
    let smart = SmartBackspace::new(app, id);
    per_cursor_selection_edits(
        app,
        id,
        EditKind::DeleteLeft,
        |_i, _c, _buf| String::new(),
        |buf, c| {
            if let Some(range) = smart.range(buf, c) {
                Some(range)
            } else if c.position.get() == 0 {
                None
            } else {
                Some((
                    nav::prev_rune_offset(buf, c.position.get()),
                    c.position.get(),
                ))
            }
        },
    );
}

pub fn delete_right(app: &mut App, id: DocumentId) {
    per_cursor_selection_edits(
        app,
        id,
        EditKind::DeleteRight,
        |_i, _c, _buf| String::new(),
        |buf, c| {
            if c.position.get() >= buf.len() {
                None
            } else {
                Some((
                    c.position.get(),
                    nav::next_rune_offset(buf, c.position.get()),
                ))
            }
        },
    );
}

pub fn delete_word_left(app: &mut App, id: DocumentId) {
    per_cursor_selection_edits(
        app,
        id,
        EditKind::DeleteWordLeft,
        |_i, _c, _buf| String::new(),
        |buf, c| {
            if c.position.get() == 0 {
                None
            } else {
                Some((
                    nav::word_left_offset(buf, c.position.get()),
                    c.position.get(),
                ))
            }
        },
    );
}

pub fn delete_word_right(app: &mut App, id: DocumentId) {
    per_cursor_selection_edits(
        app,
        id,
        EditKind::DeleteWordRight,
        |_i, _c, _buf| String::new(),
        |buf, c| {
            if c.position.get() >= buf.len() {
                None
            } else {
                Some((
                    c.position.get(),
                    nav::word_right_offset(buf, c.position.get()),
                ))
            }
        },
    );
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
#[path = "edit_tests.rs"]
mod tests;
