use std::sync::Arc;

use rune_core::buffer::Buffer;
use rune_db::{DbFailure, DocId, ForgetOutcome, NamedDraft, OpOutcome, ScratchRecovery};
use rune_vfs::Vfs;

use crate::app::App;
use crate::db::{Db, DbBridge};
use crate::document::DocumentId;
use crate::{db_ack, draft_handover, messages, workspace};

pub struct ScratchDoc {
    pub db_id: i64,
    pub recovery: ScratchRecovery,
}

pub struct UntitledLaunch {
    pub app: App,
    pub banner: Option<String>,
}

#[derive(Default)]
struct Gathered {
    drafts: Vec<ScratchDoc>,
    handovers: Vec<(ScratchDoc, NamedDraft)>,
    skipped: Vec<DbFailure>,
    notes: Vec<String>,
    degraded: Option<String>,
}

pub fn launch_untitled(
    vfs: &Arc<dyn Vfs + Send + Sync>,
    db: Db,
    open_warning: Option<String>,
) -> UntitledLaunch {
    let Gathered {
        mut drafts,
        mut handovers,
        skipped,
        mut notes,
        degraded,
    } = gather(&db);

    let (app_db, banner, adopt): (_, _, fn(&mut App, DocumentId, &ScratchDoc)) = match degraded {
        Some(why) => {
            notes.extend(db.shutdown());
            drafts.extend(handovers.drain(..).map(|(draft, _)| draft));
            (
                None,
                Some(format!("recovery disabled: {why}")),
                adopt_unbound,
            )
        }
        None => {
            let banner = db
                .degraded
                .then(|| open_warning.unwrap_or_else(|| rune_db::DEGRADED_WARNING.to_string()));
            (Some(db), banner, adopt_bound)
        }
    };

    let mut app = App::new_untitled(Arc::clone(vfs), app_db);
    let mut first = true;
    for draft in &drafts {
        let id = next_draft_tab(&mut app, &mut first);
        adopt(&mut app, id, draft);
    }
    for (draft, named) in &handovers {
        if !draft_handover::open_in_its_file(&mut app, draft, named) {
            let id = next_draft_tab(&mut app, &mut first);
            adopt(&mut app, id, draft);
        }
    }
    for failure in &skipped {
        messages::error(
            &mut app,
            format!(
                "skipped a draft that could not be recovered ({failure}); it stays in the recovery store"
            ),
        );
    }
    for note in notes {
        messages::warn(&mut app, note);
    }
    UntitledLaunch { app, banner }
}

fn adopt_bound(app: &mut App, id: DocumentId, draft: &ScratchDoc) {
    db_ack::adopt_scratch_doc(app, id, draft.db_id, &draft.recovery);
}

fn adopt_unbound(app: &mut App, id: DocumentId, draft: &ScratchDoc) {
    db_ack::adopt_unbound_scratch(app, id, &draft.recovery);
}

fn next_draft_tab(app: &mut App, first: &mut bool) -> DocumentId {
    if std::mem::take(first) {
        return app.active;
    }
    let id = app.open_document(Buffer::new(""));
    let name = workspace::next_untitled_name(app);
    if let Some(doc) = app.doc_mut(id) {
        doc.display_name = Some(name);
    }
    id
}

fn gather(db: &Db) -> Gathered {
    let mut gathered = Gathered::default();
    gathered.degraded = recover_into(&db.bridge, &db.store, &mut gathered).err();
    gathered
}

fn recover_into(
    bridge: &DbBridge,
    store: &rune_db::Store,
    gathered: &mut Gathered,
) -> Result<(), String> {
    let named = store.named_drafts();
    let ids = match bridge.call_blocking(|| store.recoverable_scratch(0)) {
        Ok(OpOutcome::Ids(ids)) => ids,
        Ok(_) => return Err("internal error: unexpected reply to RecoverableScratch".to_string()),
        Err(e) => return Err(format!("recoverable scratch failed: {e}")),
    };

    for db_id in ids {
        match bridge.call_blocking(|| store.reconstruct_scratch(DocId(db_id))) {
            Ok(OpOutcome::Reconstructed(Some(recovery))) => {
                if rune_db::is_blank(&recovery.recovered.content) {
                    forget_blank(bridge, store, db_id, &mut gathered.notes);
                } else if let Some(named) = named.iter().find(|n| n.row == DocId(db_id)) {
                    gathered
                        .handovers
                        .push((ScratchDoc { db_id, recovery }, named.clone()));
                } else {
                    gathered.drafts.push(ScratchDoc { db_id, recovery });
                }
            }
            Ok(OpOutcome::Reconstructed(None)) => {}
            Ok(_) => {
                return Err("internal error: unexpected reply to ReconstructScratch".to_string());
            }
            Err(failure) if failure.kind.is_store_wide() => {
                return Err(format!("reconstruct scratch failed: {failure}"));
            }
            Err(failure) => gathered.skipped.push(failure),
        }
    }

    if gathered.drafts.is_empty() {
        match bridge.call_blocking(|| store.create_scratch()) {
            Ok(OpOutcome::ScratchDocId(id)) => gathered.drafts.push(ScratchDoc {
                db_id: id.0,
                recovery: ScratchRecovery::default(),
            }),
            Ok(_) => return Err("internal error: unexpected reply to CreateScratch".to_string()),
            Err(e) => return Err(format!("create scratch failed: {e}")),
        }
    }

    if let Some(keep) = gathered.drafts.first()
        && let Err(e) = bridge.call_blocking(|| store.gc_empty_scratch(keep.db_id))
    {
        gathered.notes.push(format!(
            "could not clear empty drafts from the recovery store: {e}"
        ));
    }
    Ok(())
}

fn forget_blank(bridge: &DbBridge, store: &rune_db::Store, db_id: i64, notes: &mut Vec<String>) {
    match bridge.call_blocking(|| store.forget_scratch(DocId(db_id))) {
        Ok(OpOutcome::Forget(ForgetOutcome::Forgotten | ForgetOutcome::ClaimedByLiveSession)) => {}
        Ok(other) => notes.push(format!(
            "could not forget blank draft {db_id}: unexpected reply {other:?}"
        )),
        Err(e) => notes.push(format!("could not forget blank draft {db_id}: {e}")),
    }
}

#[cfg(test)]
#[path = "launch_tests.rs"]
mod tests;
