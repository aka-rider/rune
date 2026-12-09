use rune_core::buffer::Buffer;
use rune_core::cursor::{Cursor, CursorSet};

use crate::app::App;
use crate::clipboard::{OSC52_MAX_PAYLOAD_BYTES, osc52_copy, pbpaste_cmd};
use crate::commands::edit;
use crate::commands::nav_line;
use crate::document::DocumentId;
use crate::messages;
use crate::pane::Pane;
use crate::runtime::{Effects, PasteTarget};

pub(crate) const NOTHING_TO_COPY: &str = "nothing to copy";
const UNREADABLE_SELECTION: &str =
    "selection could not be read from the buffer: nothing was copied or cut";

pub(crate) fn write_to_clipboard_or_report(
    app: &mut App,
    text: &str,
    effects: &mut Effects,
) -> bool {
    if text.is_empty() {
        messages::info(app, NOTHING_TO_COPY);
        return false;
    }
    if text.len() > OSC52_MAX_PAYLOAD_BYTES {
        messages::warn(
            app,
            format!(
                "selection too large to copy to the system clipboard \
                 ({} bytes, limit {OSC52_MAX_PAYLOAD_BYTES})",
                text.len()
            ),
        );
        return false;
    }
    effects.write(osc52_copy(text.as_bytes()));
    true
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct UnreadableSelection;

pub(crate) fn extract_copy_text(
    buf: &Buffer,
    cursors: &CursorSet,
) -> Result<String, UnreadableSelection> {
    let parts = cursors
        .all()
        .iter()
        .map(|c| copy_text_for_cursor(buf, c))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(parts.join("\n"))
}

pub(crate) fn copy_text_or_report(
    app: &mut App,
    extracted: Result<String, UnreadableSelection>,
) -> Option<String> {
    extracted
        .inspect_err(|_| messages::warn(app, UNREADABLE_SELECTION))
        .ok()
}

fn copy_text_for_cursor(buf: &Buffer, c: &Cursor) -> Result<String, UnreadableSelection> {
    let (start, end) = if c.has_selection() {
        let (start, end) = c.selection_range();
        (start.get(), end.get())
    } else {
        nav_line::line_range_incl_newline(buf, c.position.get())
    };
    buf.slice(start, end)
        .map(str::to_string)
        .ok_or(UnreadableSelection)
}

pub fn copy(app: &mut App, id: DocumentId, effects: &mut Effects) {
    let Some(doc) = app.doc(id) else { return };
    let extracted = extract_copy_text(doc.buffer(), doc.cursors());
    let Some(text) = copy_text_or_report(app, extracted) else {
        return;
    };
    write_to_clipboard_or_report(app, &text, effects);
}

pub fn cut(app: &mut App, id: DocumentId, effects: &mut Effects) {
    let Some(doc) = app.doc(id) else { return };
    let extracted = extract_copy_text(doc.buffer(), doc.cursors());
    let read_only_reason = doc.read_only.refusal_message();
    let Some(text) = copy_text_or_report(app, extracted) else {
        return;
    };
    let copied = write_to_clipboard_or_report(app, &text, effects);
    match (read_only_reason, copied) {
        (None, true) => edit::delete_selection_or_line(app, id),
        (None, false) if text.is_empty() => {}
        (None, false) => messages::warn(
            app,
            "selection was not cut: it could not be copied to the clipboard",
        ),
        (Some(reason), true) => messages::warn(app, format!("copied, not cut: {reason}")),
        (Some(reason), false) => messages::warn(app, reason),
    }
}

pub fn paste(effects: &mut Effects, target: PasteTarget) {
    effects.cmds.push(pbpaste_cmd(target));
}

pub fn handle_paste_content(app: &mut App, id: DocumentId, text: &str) {
    if text.is_empty() {
        return;
    }
    if app.doc(id).is_none_or(|doc| doc.cursors().is_empty()) {
        return;
    }
    edit::insert_text(app, id, text, rune_core::undo::EditKind::Paste);
}

/// Deliberately not gated on `app.guard`, unlike the key pipeline's stage
/// 1: a paste carries user content, and dropping it because a prompt
/// happens to be up discards something the user explicitly asked to
/// insert — the buffer is journaled and undoable, so landing it there is
/// the safer failure mode than losing it.
pub(crate) fn route_bracketed_paste(app: &mut App, text: &str, effects: &mut Effects) {
    match crate::focus::target(app) {
        crate::focus::FocusTarget::Find => crate::find::keys::paste(app, text),
        crate::focus::FocusTarget::FileSearch => crate::filesearch::keys::paste(app, text, effects),
        crate::focus::FocusTarget::Palette => crate::palette::keys::paste(app, text),
        crate::focus::FocusTarget::Explorer
        | crate::focus::FocusTarget::Tabs
        | crate::focus::FocusTarget::Editor
        | crate::focus::FocusTarget::Title
        | crate::focus::FocusTarget::Messages => match app.focus() {
            Pane::Title => crate::title::keys::paste(app, app.active, text),
            Pane::Editor => handle_paste_content(app, app.active, text),
            Pane::Explorer | Pane::Tabs | Pane::Messages => {
                messages::warn(app, "nothing to paste into here");
            }
        },
    }
}

#[cfg(test)]
#[path = "clipboard_tests.rs"]
mod tests;
