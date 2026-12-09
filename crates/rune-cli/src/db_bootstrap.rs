use std::path::{Path, PathBuf};
use std::sync::Arc;

use rune_db::{LoadResult, OpOutcome, Store};
use rune_tui::db::{Db, DbBridge};
use rune_tui::launch::ScratchDoc;
use rune_vfs::Vfs;

#[derive(Default)]
pub(crate) struct DbBootstrap {
    pub(crate) db: Option<Db>,
    /// The first positional's store load, bound to its tab through
    /// `rune_tui::db_ack::adopt_load` like any in-app open.
    pub(crate) loaded: Option<Box<LoadResult>>,
    pub(crate) draft: Option<ScratchDoc>,
    pub(crate) banner: Option<String>,
    pub(crate) notices: Vec<String>,
}

pub(crate) fn state_dir_for(home: Option<&Path>) -> Option<PathBuf> {
    match home {
        Some(home) if !home.as_os_str().is_empty() => Some(
            home.join("Library")
                .join("Application Support")
                .join("rune"),
        ),
        _ => None,
    }
}

fn db_path_for(home: Option<&Path>) -> Option<PathBuf> {
    state_dir_for(home).map(|dir| dir.join(rune_db::db_file_name(rune_db::SCHEMA_VERSION)))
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

fn open_store(vfs: Arc<dyn Vfs + Send + Sync>, home: Option<&Path>) -> Result<OpenedStore, String> {
    let Some(db_path) = db_path_for(home) else {
        return Err("recovery disabled: $HOME not set".to_string());
    };

    let bridge = DbBridge::bootstrap();
    let (store, warning) = Store::open(&db_path, vfs, bridge.on_event())
        .map_err(|e| format!("recovery disabled: {e}"))?;
    let degraded_at_open = store.degraded();

    Ok(OpenedStore {
        bridge,
        store,
        degraded_at_open,
        warning,
    })
}

pub(crate) fn open_db(
    vfs: Arc<dyn Vfs + Send + Sync>,
    home: Option<&Path>,
) -> Result<(Db, Option<String>), String> {
    let OpenedStore {
        bridge,
        store,
        degraded_at_open,
        warning,
    } = open_store(vfs, home)?;
    Ok((Db::new(store, bridge, degraded_at_open), warning))
}

fn degrade(store: Store, msg: impl Into<String>) -> DbBootstrap {
    let msg = msg.into();
    let notices = store.open_notices().to_vec();
    store.shutdown();
    DbBootstrap {
        banner: Some(format!("recovery disabled: {msg}")),
        notices,
        ..DbBootstrap::default()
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

    let load_outcome = bridge.call_blocking(|| store.load_sighted(path, sighting));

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
            let db_id = match bridge.call_blocking(|| store.create_named_scratch(&intended_path)) {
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
    let candidate_ids = match bridge.call_blocking(|| store.find_named_scratch(intended_path)) {
        Ok(OpOutcome::Ids(ids)) => ids,
        Ok(_) => {
            return Err("internal error: unexpected reply to FindNamedScratch".to_string());
        }
        Err(e) => return Err(format!("find named scratch failed: {e}")),
    };

    for db_id in candidate_ids {
        match bridge.call_blocking(|| store.reconstruct_scratch(rune_db::DocId(db_id))) {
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
