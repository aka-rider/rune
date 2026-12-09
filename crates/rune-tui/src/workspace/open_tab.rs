use crate::app::App;
use crate::document::{Document, DocumentId};
use crate::messages;
use crate::resolved::ResolvedPath;
use rune_vfs::FileId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Via {
    SamePath,
    HardLink,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OpenTab {
    pub id: DocumentId,
    pub via: Via,
}

pub(crate) fn find(app: &App, path: &ResolvedPath) -> Option<OpenTab> {
    app.documents.document_for(path).map(|id| OpenTab {
        id,
        via: Via::SamePath,
    })
}

pub(crate) fn find_linked(app: &App, identity: Option<FileId>) -> Option<OpenTab> {
    let wanted = identity?;
    app.documents
        .order()
        .iter()
        .copied()
        .find(|&id| app.doc(id).and_then(Document::file_id) == Some(wanted))
        .map(|id| OpenTab {
            id,
            via: Via::HardLink,
        })
}

pub(crate) fn find_read(
    app: &App,
    path: &ResolvedPath,
    identity: Option<FileId>,
) -> Option<OpenTab> {
    find(app, path).or_else(|| find_linked(app, identity))
}

pub(crate) fn show(app: &mut App, tab: OpenTab, asked: &ResolvedPath) {
    super::switch_to(app, tab.id);
    if tab.via == Via::HardLink
        && let Some(open) = app.doc(tab.id).and_then(|doc| doc.path())
    {
        let text = format!(
            "{} is the same file as {} (hard link); switched to it",
            asked.display(),
            open.display()
        );
        messages::info(app, text);
    }
}
