use rune_core::codec;
use rune_db::SyncKind;

use crate::app::App;
use crate::document::DocumentId;
use crate::messages;
use crate::runtime::{Cmd, CmdError, Effects, Msg};

pub(crate) fn discard_without_store(app: &mut App, id: DocumentId, effects: &mut Effects) {
    let Some(doc) = app.doc(id) else { return };
    if doc.save_in_flight() {
        messages::warn(app, "save in progress — discard after it completes");
        return;
    }
    let Some(path) = doc.path().map(std::path::Path::to_path_buf) else {
        messages::warn(app, "discard needs a file on disk — this document has none");
        return;
    };
    let version = doc.buffer().version();
    let vfs = std::sync::Arc::clone(&app.vfs);
    effects.cmds.push(Cmd::read_file(move || {
        let result = rune_vfs::get(vfs.as_ref(), &path, rune_vfs::MAX_DOCUMENT_BYTES)
            .map(|sighting| sighting.bytes)
            .map_err(CmdError::from);
        Some(Msg::DiskTextRead {
            doc: id,
            version,
            result,
        })
    }));
    crate::guard::clear_guard(app);
    messages::info(app, "reading the file from disk");
}

pub(crate) fn handle_disk_text_read(
    app: &mut App,
    id: DocumentId,
    version: u64,
    result: Result<Vec<u8>, CmdError>,
) {
    let Some(doc) = app.doc(id) else { return };
    if doc.buffer().version() != version {
        messages::warn(
            app,
            "discard cancelled — the document changed while the file was read; your words are kept",
        );
        return;
    }
    if doc.save_in_flight() {
        messages::warn(
            app,
            "discard cancelled — a save started while the file was read; your words are kept",
        );
        return;
    }
    let bytes = match result {
        Ok(bytes) => bytes,
        Err(e) => {
            messages::error(app, format!("discard failed: {e}; your words are kept"));
            return;
        }
    };
    let text = codec::decode(bytes);
    if rune_core::is_suspicious_shrink(doc.buffer().content().len(), text.len()) {
        messages::warn(
            app,
            "discard cancelled — the file on disk is much shorter than your document; your words are kept",
        );
        return;
    }
    if !super::landing::install_whole_range(app, id, &text, 0) {
        messages::error(app, "discard failed — the document could not be updated");
        return;
    }
    if let Some(doc) = app.doc_mut(id) {
        doc.adopt_disk_text(&text);
    }
    super::set_last_sync(app, id, SyncKind::Clean);
    messages::info(app, "disk changes adopted");
}
