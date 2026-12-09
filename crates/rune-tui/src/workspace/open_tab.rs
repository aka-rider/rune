use crate::app::App;
use crate::document::DocumentId;
use crate::messages;
use crate::resolved::ResolvedPath;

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
    if let Some(id) = app.documents.document_for(path) {
        return Some(OpenTab {
            id,
            via: Via::SamePath,
        });
    }
    let wanted = app.vfs.stat(path).ok()?.identity.known()?;
    app.documents
        .order()
        .iter()
        .copied()
        .find(|&id| {
            app.doc(id)
                .and_then(|doc| doc.resolved_path())
                .and_then(|open| app.vfs.stat(open).ok())
                .and_then(|stat| stat.identity.known())
                == Some(wanted)
        })
        .map(|id| OpenTab {
            id,
            via: Via::HardLink,
        })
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
