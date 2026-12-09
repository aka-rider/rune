use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rune_vfs::{PutCondition, PutOutcome, Vfs};

use crate::app::App;
use crate::db_failure::{Reach, degrade_if_store_wide};
use crate::document::{DocumentId, PublishParams};
use crate::materialize_ack::MaterializeVfsOutcome;
use crate::messages;
use crate::rename::Commit;
use crate::rename_create::StoreFailed;
use crate::runtime::{Effects, Msg, TimerKey};
use crate::save::gate::SaveClearance;
use crate::save::{SaveMode, SaveStart};

const SNAPSHOT_DEBOUNCE: Duration = Duration::from_secs(2);

pub(super) fn materialize_now(
    app: &mut App,
    id: DocumentId,
    path: PathBuf,
    version: u64,
    mode: SaveMode,
    clearance: &SaveClearance,
    effects: &mut Effects,
) -> SaveStart {
    let Some(doc) = app.doc(id) else {
        return SaveStart::Refused;
    };
    let Some((db_id, publish_mode)) = doc.doc_db().map(|d| (d.db_id, d.publish_mode)) else {
        return SaveStart::Refused;
    };
    let content: Arc<str> = Arc::from(doc.buffer().content());
    let Some(binding) = app.doc_file_binding(id) else {
        return refuse_inconsistent(app, id, "its file binding is missing");
    };
    let expect_obs = binding.expect_obs;
    let baseline_epoch = binding.baseline_epoch;
    let pending_rebaseline_hash = binding
        .pending_rebaseline_hash
        .clone()
        .map(rune_db::BlobHash);
    let Some(target) = publish_mode.materialize_target(expect_obs) else {
        return refuse_inconsistent(app, id, "it has no baseline observation of the file");
    };
    crate::db_enqueue::catch_up(app, id);
    let Ok(store) = app.store() else {
        save_directly(
            app,
            id,
            Capture {
                path,
                version,
                content,
                mode,
            },
            clearance,
            effects,
        );
        return SaveStart::InFlight;
    };
    let result = store.materialize_prepare(rune_db::DocId(db_id), target, pending_rebaseline_hash);

    match result {
        Ok(op_id) => {
            app.db_ops
                .insert(op_id, crate::db::PendingOp::prepare(id, baseline_epoch));
            if let Some(doc) = app.doc_mut(id) {
                doc.begin_prepare(
                    version,
                    Arc::clone(&content),
                    PublishParams {
                        path,
                        publish_mode,
                        db_id,
                        mode,
                        bind_target: None,
                    },
                    op_id,
                );
            }
            SaveStart::InFlight
        }
        Err(e) => match degrade_if_store_wide(app, &e) {
            Reach::StoreWide => {
                save_directly(
                    app,
                    id,
                    Capture {
                        path,
                        version,
                        content,
                        mode,
                    },
                    clearance,
                    effects,
                );
                SaveStart::InFlight
            }
            Reach::Scoped(failure) => {
                messages::error(
                    app,
                    format!("save not started \u{2014} {failure}; try again"),
                );
                SaveStart::Refused
            }
        },
    }
}

fn refuse_inconsistent(app: &mut App, id: DocumentId, why: &str) -> SaveStart {
    crate::db_ack::detach_unrecoverable(
        app,
        id,
        format!("{why}; save again to write the file without recovery"),
    );
    SaveStart::Refused
}

pub(super) struct Capture {
    pub(super) path: PathBuf,
    pub(super) version: u64,
    pub(super) content: Arc<str>,
    pub(super) mode: SaveMode,
}

pub(super) fn save_directly(
    app: &mut App,
    id: DocumentId,
    capture: Capture,
    _clearance: &SaveClearance,
    effects: &mut Effects,
) {
    let Capture {
        path,
        version,
        content,
        mode,
    } = capture;
    let bytes = rune_core::codec::encode(&content).into_owned();
    let Some(doc) = app.doc_mut(id) else { return };
    let on_disk = Arc::clone(&doc.saved_content);
    let ticket = doc.begin_save(version, content);
    let vfs = Arc::clone(&app.vfs);
    effects.cmds.push(super::save_cmd(super::DirectSave {
        id,
        ticket,
        vfs,
        path,
        bytes,
        version,
        on_disk,
        mode,
    }));
}

pub(crate) fn bind_new_now(
    app: &mut App,
    id: DocumentId,
    path: crate::resolved::ResolvedPath,
    db_id: i64,
    _clearance: &SaveClearance,
) -> Result<Commit, StoreFailed> {
    crate::commands::strip_trailing::leave_reading_then_strip(app, id);
    let Some(doc) = app.doc(id) else {
        messages::warn(app, "can't name \u{2014} that document is no longer open");
        return Ok(Commit::Refused);
    };
    let version = doc.buffer().version();
    let content: Arc<str> = Arc::from(doc.buffer().content());
    crate::db_enqueue::catch_up(app, id);
    let Ok(store) = app.store() else {
        return Err(StoreFailed);
    };
    let result = store.materialize_prepare(
        rune_db::DocId(db_id),
        rune_db::MaterializeTarget::BindNew,
        None,
    );

    match result {
        Ok(op_id) => {
            app.db_ops.insert(op_id, crate::db::PendingOp::new(id));
            if let Some(doc) = app.doc_mut(id) {
                doc.begin_prepare(
                    version,
                    Arc::clone(&content),
                    PublishParams {
                        path: path.clone().into_path_buf(),
                        publish_mode: crate::db::PublishMode::CreateOnly,
                        db_id,
                        mode: SaveMode::Normal,
                        bind_target: Some(path),
                    },
                    op_id,
                );
            }
            Ok(Commit::Accepted)
        }
        Err(e) => match degrade_if_store_wide(app, &e) {
            Reach::StoreWide => Err(StoreFailed),
            Reach::Scoped(failure) => {
                messages::error(
                    app,
                    format!("name not applied \u{2014} {failure}; try again"),
                );
                Ok(Commit::Refused)
            }
        },
    }
}

pub(crate) fn run_materialize_vfs(
    vfs: &dyn Vfs,
    path: &Path,
    publish_mode: crate::db::PublishMode,
    content: &str,
    expect_hash: &str,
    bound_path: Option<&str>,
    mode: SaveMode,
) -> MaterializeVfsOutcome {
    let encoded = rune_core::codec::encode(content);
    let data = encoded.as_ref();

    let resolved = match vfs.resolve(path) {
        Ok(r) => r,
        Err(e) => return MaterializeVfsOutcome::Error(e.to_string()),
    };

    if publish_mode.is_create_only() {
        if let Some(dir) = resolved.parent()
            && !dir.as_os_str().is_empty()
            && let Err(e) = vfs.mkdir_all(dir)
        {
            return MaterializeVfsOutcome::Error(e.to_string());
        }
        let outcome = rune_vfs::put(vfs, &resolved, data, PutCondition::IfAbsent);
        return wrap_put_outcome(outcome, resolved);
    }

    if let Some(bound) = bound_path {
        match vfs.resolve(Path::new(bound)) {
            Ok(db_resolved) if db_resolved != resolved => {
                return MaterializeVfsOutcome::PathDisagreement;
            }
            Ok(_) => {}
            Err(e) => return MaterializeVfsOutcome::Error(e.to_string()),
        }
    }

    let condition = match mode {
        SaveMode::Normal => match rune_vfs::Etag::from_stored(expect_hash) {
            Ok(etag) => PutCondition::IfMatch(etag),
            Err(e) => return MaterializeVfsOutcome::Error(e.to_string()),
        },
        SaveMode::Force => {
            let expect = if expect_hash.is_empty() {
                None
            } else {
                match rune_vfs::Etag::from_stored(expect_hash) {
                    Ok(etag) => Some(etag),
                    Err(e) => return MaterializeVfsOutcome::Error(e.to_string()),
                }
            };
            PutCondition::Force { expect }
        }
    };
    let outcome = rune_vfs::put(vfs, &resolved, data, condition);
    wrap_put_outcome(outcome, resolved)
}

fn wrap_put_outcome(
    outcome: std::io::Result<PutOutcome>,
    resolved_path: PathBuf,
) -> MaterializeVfsOutcome {
    match outcome {
        Ok(outcome) => MaterializeVfsOutcome::Put {
            resolved_path,
            outcome: Box::new(outcome),
        },
        Err(e) => MaterializeVfsOutcome::Error(e.to_string()),
    }
}

pub(crate) fn schedule_snapshot_debounce(app: &mut App, id: DocumentId) {
    if app.db.is_none() {
        return;
    }
    let Some(doc) = app.doc_mut(id) else { return };
    let Some(doc_db) = doc.doc_db_mut() else {
        return;
    };
    doc_db.snapshot_generation = doc_db.snapshot_generation.wrapping_add(1);
    let generation = doc_db.snapshot_generation;
    app.timers.arm(
        TimerKey::Snapshot(id),
        SNAPSHOT_DEBOUNCE,
        Msg::SnapshotDue { id, generation },
    );
}

#[cfg(test)]
#[path = "materialize_tests/mod.rs"]
mod tests;
