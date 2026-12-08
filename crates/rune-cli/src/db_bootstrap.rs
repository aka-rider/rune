use std::path::{Path, PathBuf};
use std::sync::Arc;

use rune_db::{DbEvent, DbFailure, FailureKind, LoadResult, OpOutcome, Store};
use rune_tui::db::{Db, DbBridge};
use rune_vfs::Vfs;

#[derive(Default)]
pub(crate) struct DbBootstrap {
    pub(crate) db: Option<Db>,
    /// The first positional's store load, bound to its tab through
    /// `rune_tui::db_ack::adopt_load` like any in-app open.
    pub(crate) loaded: Option<Box<LoadResult>>,
    pub(crate) draft: Option<ScratchDoc>,
    pub(crate) banner: Option<String>,
}

fn db_path_for(home: Option<&Path>) -> Option<PathBuf> {
    match home {
        Some(home) if !home.as_os_str().is_empty() => Some(
            home.join("Library")
                .join("Application Support")
                .join("rune")
                .join(rune_db::db_file_name(rune_db::SCHEMA_VERSION)),
        ),
        _ => None,
    }
}

struct OpenedStore {
    bridge: Arc<DbBridge>,
    store: Store,
    degraded_at_open: bool,
    warning: Option<String>,
}

impl From<String> for DbBootstrap {
    fn from(banner: String) -> Self {
        DbBootstrap {
            banner: Some(banner),
            ..DbBootstrap::default()
        }
    }
}

impl From<String> for DbBootstrapUntitled {
    fn from(banner: String) -> Self {
        DbBootstrapUntitled {
            banner: Some(banner),
            ..DbBootstrapUntitled::default()
        }
    }
}

fn open_store(vfs: Arc<dyn Vfs + Send + Sync>, home: Option<&Path>) -> Result<OpenedStore, String> {
    let Some(db_path) = db_path_for(home) else {
        return Err("recovery disabled: $HOME not set".to_string());
    };

    let bridge = DbBridge::bootstrap();
    let (store, warning) = match Store::open(&db_path, vfs, bridge.on_event()) {
        Ok(pair) => pair,
        Err(e) => {
            eprintln!("rune: recovery store unavailable: {e}");
            return Err(format!("recovery disabled: {e}"));
        }
    };
    let degraded_at_open = store.degraded();

    Ok(OpenedStore {
        bridge,
        store,
        degraded_at_open,
        warning,
    })
}

fn degrade(store: Store, msg: impl Into<String>) -> DbBootstrap {
    let msg = msg.into();
    eprintln!("rune: recovery store degraded: {msg}");
    store.shutdown();
    DbBootstrap {
        banner: Some(format!("recovery disabled: {msg}")),
        ..DbBootstrap::default()
    }
}

fn blocking_call(
    bridge: &DbBridge,
    enqueue: impl FnOnce() -> Result<u64, rune_db::Error>,
) -> Result<OpOutcome, DbFailure> {
    let op_id = enqueue().map_err(|e| DbFailure::from(&e))?;
    match bridge.wait_for_bootstrap_event(|evt| match evt {
        DbEvent::Ok { id, .. } | DbEvent::Err { id, .. } => *id == op_id,
        DbEvent::Fatal { .. } => true,
    }) {
        DbEvent::Ok { result, .. } => Ok(result),
        DbEvent::Err { error, .. } => Err(error),
        DbEvent::Fatal { error } => Err(DbFailure::new(FailureKind::WriterGone, error)),
    }
}

pub(crate) fn bootstrap_db(
    vfs: Arc<dyn Vfs + Send + Sync>,
    path: &Path,
    home: Option<&Path>,
    sighting: rune_vfs::Sighting,
) -> DbBootstrap {
    let OpenedStore {
        bridge,
        store,
        degraded_at_open,
        warning: open_warning,
    } = match open_store(vfs, home) {
        Ok(opened) => opened,
        Err(banner) => return banner.into(),
    };

    let load_outcome = blocking_call(&bridge, || store.load_sighted(path, sighting));

    let load_result = match load_outcome {
        Ok(OpOutcome::Load(load_result)) => *load_result,
        Ok(_) => {
            return degrade(store, "internal error: unexpected reply to Load");
        }
        Err(e) => return degrade(store, format!("load failed: {e}")),
    };

    if load_result.saved_obs.is_none() {
        return degrade(
            store,
            "internal error: load did not adopt a saved_obs baseline",
        );
    }

    let banner = if degraded_at_open {
        Some(open_warning.unwrap_or_else(|| rune_db::DEGRADED_WARNING.to_string()))
    } else {
        None
    };

    DbBootstrap {
        db: Some(Db::new(store, bridge, degraded_at_open)),
        loaded: Some(Box::new(load_result)),
        banner,
        ..DbBootstrap::default()
    }
}

pub(crate) struct ScratchDoc {
    pub(crate) db_id: i64,
    pub(crate) recovery: rune_db::ScratchRecovery,
}

#[derive(Default)]
pub(crate) struct DbBootstrapUntitled {
    pub(crate) db: Option<Db>,
    pub(crate) scratch_docs: Vec<ScratchDoc>,
    pub(crate) unbound_drafts: Vec<rune_db::Recovered>,
    pub(crate) skipped_drafts: Vec<DbFailure>,
    pub(crate) banner: Option<String>,
}

fn degrade_untitled(
    store: Store,
    held: Vec<ScratchDoc>,
    msg: impl Into<String>,
) -> DbBootstrapUntitled {
    let msg = msg.into();
    eprintln!("rune: recovery store degraded: {msg}");
    store.shutdown();
    DbBootstrapUntitled {
        unbound_drafts: held
            .into_iter()
            .map(|draft| draft.recovery.recovered)
            .collect(),
        banner: Some(format!("recovery disabled: {msg}")),
        ..DbBootstrapUntitled::default()
    }
}

fn forget_blank_scratch(bridge: &DbBridge, store: &Store, db_id: i64) {
    match blocking_call(bridge, || store.forget_scratch(rune_db::DocId(db_id))) {
        Ok(OpOutcome::Forget(rune_db::ForgetOutcome::Forgotten)) => {}
        Ok(OpOutcome::Forget(rune_db::ForgetOutcome::ClaimedByLiveSession)) => {
            eprintln!("rune: kept blank draft {db_id}: another rune is using it");
        }
        Ok(other) => {
            eprintln!("rune: forget_scratch failed (non-fatal): unexpected reply {other:?}");
        }
        Err(e) => {
            eprintln!("rune: forget_scratch failed (non-fatal): {e}");
        }
    }
}

pub(crate) fn bootstrap_untitled_db(
    vfs: Arc<dyn Vfs + Send + Sync>,
    home: Option<&Path>,
) -> DbBootstrapUntitled {
    let OpenedStore {
        bridge,
        store,
        degraded_at_open,
        warning: open_warning,
    } = match open_store(vfs, home) {
        Ok(opened) => opened,
        Err(banner) => return banner.into(),
    };

    let recoverable_ids = match blocking_call(&bridge, || store.recoverable_scratch(0)) {
        Ok(OpOutcome::Ids(ids)) => ids,
        Ok(_) => {
            return degrade_untitled(
                store,
                Vec::new(),
                "internal error: unexpected reply to RecoverableScratch",
            );
        }
        Err(e) => {
            return degrade_untitled(
                store,
                Vec::new(),
                format!("recoverable scratch failed: {e}"),
            );
        }
    };

    let mut scratch_docs = Vec::new();
    let mut skipped_drafts = Vec::new();
    for db_id in recoverable_ids {
        match blocking_call(&bridge, || store.reconstruct_scratch(rune_db::DocId(db_id))) {
            Ok(OpOutcome::Reconstructed(Some(recovery))) => {
                if rune_db::is_blank(&recovery.recovered.content) {
                    forget_blank_scratch(&bridge, &store, db_id);
                } else {
                    scratch_docs.push(ScratchDoc { db_id, recovery });
                }
            }
            Ok(OpOutcome::Reconstructed(None)) => {}
            Ok(_) => {
                return degrade_untitled(
                    store,
                    scratch_docs,
                    "internal error: unexpected reply to ReconstructScratch",
                );
            }
            Err(failure) if failure.kind.is_store_wide() => {
                return degrade_untitled(
                    store,
                    scratch_docs,
                    format!("reconstruct scratch failed: {failure}"),
                );
            }
            Err(failure) => skipped_drafts.push(failure),
        }
    }

    if scratch_docs.is_empty() {
        match blocking_call(&bridge, || store.create_scratch()) {
            Ok(OpOutcome::ScratchDocId(id)) => scratch_docs.push(ScratchDoc {
                db_id: id.0,
                recovery: rune_db::ScratchRecovery::default(),
            }),
            Ok(_) => {
                return degrade_untitled(
                    store,
                    Vec::new(),
                    "internal error: unexpected reply to CreateScratch",
                );
            }
            Err(e) => {
                return degrade_untitled(store, Vec::new(), format!("create scratch failed: {e}"));
            }
        }
    }

    if let Some(keep) = scratch_docs.first()
        && let Err(e) = blocking_call(&bridge, || store.gc_empty_scratch(keep.db_id))
    {
        eprintln!("rune: gc_empty_scratch failed (non-fatal): {e}");
    }

    let db = Db::new(store, bridge, degraded_at_open);
    let banner = if degraded_at_open {
        Some(open_warning.unwrap_or_else(|| rune_db::DEGRADED_WARNING.to_string()))
    } else {
        None
    };

    DbBootstrapUntitled {
        db: Some(db),
        scratch_docs,
        skipped_drafts,
        banner,
        ..DbBootstrapUntitled::default()
    }
}

pub(crate) fn bootstrap_new_file(
    vfs: Arc<dyn Vfs + Send + Sync>,
    path: &Path,
    home: Option<&Path>,
) -> DbBootstrap {
    let OpenedStore {
        bridge,
        store,
        degraded_at_open,
        warning: open_warning,
    } = match open_store(vfs, home) {
        Ok(opened) => opened,
        Err(banner) => return banner.into(),
    };

    let intended_path = path.to_string_lossy().into_owned();
    let inherited = match find_named_draft(&bridge, &store, &intended_path) {
        Ok(inherited) => inherited,
        Err(e) => return degrade(store, e),
    };

    let draft = match inherited {
        Some(draft) => draft,
        None => {
            let db_id = match blocking_call(&bridge, || store.create_named_scratch(&intended_path))
            {
                Ok(OpOutcome::ScratchDocId(id)) => id.0,
                Ok(_) => {
                    return degrade(store, "internal error: unexpected reply to CreateScratch");
                }
                Err(e) => return degrade(store, format!("create scratch failed: {e}")),
            };
            ScratchDoc {
                db_id,
                recovery: rune_db::ScratchRecovery::default(),
            }
        }
    };

    let db = Db::new(store, bridge, degraded_at_open);
    let banner = if degraded_at_open {
        Some(open_warning.unwrap_or_else(|| rune_db::DEGRADED_WARNING.to_string()))
    } else {
        None
    };

    DbBootstrap {
        db: Some(db),
        draft: Some(draft),
        banner,
        ..DbBootstrap::default()
    }
}

fn find_named_draft(
    bridge: &DbBridge,
    store: &Store,
    intended_path: &str,
) -> Result<Option<ScratchDoc>, String> {
    let candidate_ids = match blocking_call(bridge, || store.find_named_scratch(intended_path)) {
        Ok(OpOutcome::Ids(ids)) => ids,
        Ok(_) => {
            return Err("internal error: unexpected reply to FindNamedScratch".to_string());
        }
        Err(e) => return Err(format!("find named scratch failed: {e}")),
    };

    for db_id in candidate_ids {
        match blocking_call(bridge, || store.reconstruct_scratch(rune_db::DocId(db_id))) {
            Ok(OpOutcome::Reconstructed(Some(recovery))) => {
                return Ok(Some(ScratchDoc { db_id, recovery }));
            }
            Ok(OpOutcome::Reconstructed(None)) => {}
            Ok(_) => {
                return Err("internal error: unexpected reply to ReconstructScratch".to_string());
            }
            Err(e) => return Err(format!("reconstruct scratch failed: {e}")),
        }
    }
    Ok(None)
}

pub(crate) fn bootstrap_store_only(
    vfs: Arc<dyn Vfs + Send + Sync>,
    home: Option<&Path>,
) -> DbBootstrap {
    let OpenedStore {
        bridge,
        store,
        degraded_at_open,
        warning: open_warning,
    } = match open_store(vfs, home) {
        Ok(opened) => opened,
        Err(banner) => return banner.into(),
    };

    let db = Db::new(store, bridge, degraded_at_open);
    let banner = if degraded_at_open {
        Some(open_warning.unwrap_or_else(|| rune_db::DEGRADED_WARNING.to_string()))
    } else {
        None
    };

    DbBootstrap {
        db: Some(db),
        banner,
        ..DbBootstrap::default()
    }
}

#[cfg(test)]
#[path = "db_bootstrap_tests.rs"]
mod tests;
