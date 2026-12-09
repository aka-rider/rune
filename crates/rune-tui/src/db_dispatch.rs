use crate::app::App;
use crate::db::PendingOp;
use crate::materialize_ack;
use crate::runtime::Effects;
use rune_db::DbEvent;

fn with_pending_op(app: &mut App, op_id: u64, react: impl FnOnce(&mut App, PendingOp)) {
    if let Some(pending) = app.db_ops.remove(&op_id)
        && app.doc(pending.doc).is_some()
    {
        react(app, pending);
    }
}

pub(crate) fn handle_db_event(app: &mut App, evt: DbEvent, effects: &mut Effects) {
    match evt {
        DbEvent::Ok {
            id: op_id,
            result: rune_db::OpOutcome::Appended { seq, trim },
        } => with_pending_op(app, op_id, |app, pending| {
            crate::db_ack::resolve_append_ack(app, pending.doc, seq);
            if let Err(failure) = trim {
                crate::db_failure::trim_failed(app, pending.doc, &failure);
            }
            if let Some(token) = pending.write_token {
                crate::db_failure::write_landed(app, pending.doc, token);
            }
        }),
        DbEvent::Ok {
            id: op_id,
            result: rune_db::OpOutcome::MaterializePrep(prep),
        } => with_pending_op(app, op_id, |app, pending| {
            materialize_ack::handle_prepare_ack(
                app,
                pending.doc,
                op_id,
                pending.baseline_epoch,
                *prep,
                effects,
            );
        }),
        DbEvent::Ok {
            id: op_id,
            result: rune_db::OpOutcome::Materialize(mat),
        } => with_pending_op(app, op_id, |app, pending| {
            materialize_ack::handle_materialize_ack_for_op(app, pending.doc, op_id, *mat, effects);
        }),
        DbEvent::Ok {
            id: op_id,
            result: rune_db::OpOutcome::Rename(outcome),
        } => {
            app.db_ops.remove(&op_id);
            crate::rename::handle_rename_ack(app, op_id, *outcome, effects);
        }
        DbEvent::Ok {
            id: op_id,
            result: rune_db::OpOutcome::Load(load_result),
        } => with_pending_op(app, op_id, |app, pending| {
            let Some(issue) = pending.load else {
                crate::messages::error(
                    app,
                    "internal error: a recovery load answered an op that never asked for one",
                );
                return;
            };
            crate::db_ack::handle_load_ack(app, pending.doc, *load_result, issue, effects);
        }),
        DbEvent::Ok {
            id: op_id,
            result: rune_db::OpOutcome::Probed(probed),
        } => {
            let Some(pending) = app.db_ops.remove(&op_id) else {
                return;
            };
            let current_epoch = app
                .doc_file_binding(pending.doc)
                .map(|binding| binding.baseline_epoch);
            if pending.baseline_epoch != current_epoch {
                crate::db_enqueue::probe(app, pending.doc);
                return;
            }
            let rune_db::Probed { state, file_id } = *probed;
            if let Some(doc) = app.doc_mut(pending.doc) {
                doc.last_sync = Some(state.kind);
                doc.record_file_id(file_id);
            }
            crate::guard::retract_disk_conflict_on_convergence(app, pending.doc, state.kind);
            crate::merge::retract_active_on_convergence(app, pending.doc, state.kind);
        }
        DbEvent::Ok {
            id: op_id,
            result: rune_db::OpOutcome::MergePrep(prep),
        } => {
            with_pending_op(app, op_id, |app, pending| {
                crate::merge::handle_merge_prep_ack(
                    app,
                    pending.doc,
                    pending.merge_gen,
                    *prep,
                    effects,
                );
            });
        }
        DbEvent::Ok {
            id: op_id,
            result: rune_db::OpOutcome::SnapshotRowId(_),
        } => {
            app.db_ops.remove(&op_id);
        }
        DbEvent::Ok {
            id: op_id,
            result: rune_db::OpOutcome::ScratchDocId(doc_id),
        } => {
            if let Some(pending) = app.db_ops.remove(&op_id) {
                crate::db_ack::handle_create_scratch_ack(
                    app,
                    pending.doc,
                    doc_id.0,
                    pending.scratch_name.as_deref(),
                );
            }
        }
        DbEvent::Ok {
            id: op_id,
            result:
                rune_db::OpOutcome::None
                | rune_db::OpOutcome::Ids(_)
                | rune_db::OpOutcome::Reconstructed(_)
                | rune_db::OpOutcome::Observation(_),
        } => {
            app.db_ops.remove(&op_id);
            app.search_history.ack(op_id);
            app.doc_search_history.ack(op_id);
            app.scope_persistence.ack(op_id);
            app.replace_history.ack(op_id);
            app.command_history.ack(op_id);
            app.wrap_ops.remove(&op_id);
        }
        DbEvent::Ok {
            id: op_id,
            result: rune_db::OpOutcome::Forget(outcome),
        } => {
            app.db_ops.remove(&op_id);
            match outcome {
                rune_db::ForgetOutcome::Forgotten => {}
                rune_db::ForgetOutcome::ClaimedByLiveSession => {
                    crate::messages::info(app, "draft kept in recovery: another rune is using it");
                }
                rune_db::ForgetOutcome::NotScratch => {
                    crate::messages::error(
                        app,
                        "internal error: forget targeted a file-backed row",
                    );
                }
            }
        }
        DbEvent::Err { id: op_id, error } => {
            let pending = app.db_ops.remove(&op_id);
            if app.search_history.fail(op_id) {
                crate::messages::error(app, format!("search history not saved: {error}"));
                return;
            }
            if app.doc_search_history.fail(op_id) {
                crate::messages::error(app, format!("document search history not saved: {error}"));
                return;
            }
            if app.scope_persistence.fail(op_id) {
                crate::messages::error(app, format!("search history scope not saved: {error}"));
                return;
            }
            if app.replace_history.fail(op_id) {
                crate::messages::error(app, format!("replace history not saved: {error}"));
                return;
            }
            if app.command_history.fail(op_id) {
                crate::messages::error(app, format!("command history not saved: {error}"));
                return;
            }
            if app.wrap_ops.remove(&op_id) {
                crate::messages::error(app, format!("word wrap not saved: {error}"));
                return;
            }
            crate::rename::fail_op(app, op_id, error.message.clone(), effects);
            crate::db_failure::route(app, Some(op_id), pending, error);
        }
        DbEvent::Fatal { error } => {
            crate::rename::fail_all(app, error.clone(), effects);
            materialize_ack::on_store_failure(app, &error);
            // A `Fatal` tears down the whole writer thread, so none of
            // these in-flight entries will ever receive their ack; left
            // alone they'd leak for the rest of the session. A missing
            // `db_ops` entry is already a plain no-op elsewhere, so
            // clearing the map here drops no ack that could still land.
            app.db_ops.clear();
            app.wrap_ops.clear();
            app.search_history.abandon_all();
            app.doc_search_history.abandon_all();
            app.scope_persistence.abandon_all();
            app.replace_history.abandon_all();
            app.command_history.abandon_all();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::db::{Db, DbBridge, DocDb};
    use crate::document::Replica;
    use rune_core::buffer::Buffer;
    use rune_db::{BlobHash, ClockFn, Store, SyncKind, SyncState, Version};
    use rune_vfs::{Mem, Vfs};
    use std::path::PathBuf;
    use std::sync::Arc;

    fn in_memory_db() -> Db {
        let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(Mem::new());
        let clock: ClockFn = Arc::new(std::time::SystemTime::now);
        let store = Store::open_in_memory(clock, vfs, Box::new(|_evt| {})).expect("open store");
        let bridge = DbBridge::bootstrap();
        Db::new(store, bridge, false)
    }

    fn clean_state() -> SyncState {
        SyncState {
            kind: SyncKind::Clean,
            ancestor: None,
            ours: Version {
                hash: BlobHash("same".to_string()),
                obs: None,
            },
            theirs: None,
        }
    }

    #[test]
    fn stale_probe_ack_rearms() {
        let vfs = Arc::new(Mem::new());
        let launch = crate::resolved::ResolvedPath::resolve(
            vfs.as_ref(),
            std::path::Path::new("/vault/note.md"),
        )
        .expect("the launch path resolves");
        let mut app = App::new(Buffer::new("body"), Some(launch), vfs, Some(in_memory_db()));
        let id = app.active;
        app.doc_mut(id).expect("doc exists").replica = Replica::Bound(DocDb::new(
            1,
            crate::db::PublishMode::OverwriteExisting,
            rune_db::Seq(0),
        ));
        app.install_file_binding(1, None);

        crate::db_enqueue::probe(&mut app, id);
        let op_id = *app
            .db_ops
            .iter()
            .find(|(_, pending)| pending.is_probe)
            .expect("probe enqueued")
            .0;
        assert_eq!(
            app.db_ops.get(&op_id).expect("op recorded").baseline_epoch,
            Some(0)
        );

        app.file_binding_mut(1)
            .expect("binding exists")
            .baseline_epoch = 1;

        let mut effects = crate::runtime::Effects::default();
        crate::app::update(
            &mut app,
            crate::runtime::Msg::Db(rune_db::DbEvent::Ok {
                id: op_id,
                result: rune_db::OpOutcome::Probed(Box::new(rune_db::Probed {
                    state: clean_state(),
                    file_id: None,
                })),
            }),
            &mut effects,
        );

        assert!(
            app.doc(id).expect("doc exists").last_sync.is_none(),
            "a stale-epoch ack must never overwrite last_sync"
        );
        assert!(
            !app.db_ops.contains_key(&op_id),
            "the stale ack must still be popped from db_ops"
        );
        let reissued = app
            .db_ops
            .values()
            .find(|pending| pending.is_probe && pending.doc == id)
            .expect("a fresh probe must be re-issued");
        assert_eq!(
            reissued.baseline_epoch,
            Some(1),
            "the re-issued probe must record the CURRENT epoch"
        );
    }

    #[test]
    fn stale_prepare_ack_abandons_the_save_without_reclassifying() {
        let vfs = Arc::new(Mem::new());
        let launch = crate::resolved::ResolvedPath::resolve(
            vfs.as_ref(),
            std::path::Path::new("/vault/note.md"),
        )
        .expect("the launch path resolves");
        let mut app = App::new(Buffer::new("body"), Some(launch), vfs, Some(in_memory_db()));
        let id = app.active;
        app.doc_mut(id).expect("doc exists").replica = Replica::Bound(DocDb::new(
            1,
            crate::db::PublishMode::OverwriteExisting,
            rune_db::Seq(0),
        ));
        app.install_file_binding(1, None);
        let op_id = 7;
        app.doc_mut(id).expect("doc exists").begin_prepare(
            1,
            Arc::from("body"),
            crate::document::PublishParams {
                path: PathBuf::from("/vault/note.md"),
                publish_mode: crate::db::PublishMode::OverwriteExisting,
                db_id: 1,
                mode: crate::save::SaveMode::Normal,
                bind_target: None,
            },
            op_id,
        );
        app.db_ops.insert(op_id, PendingOp::prepare(id, 0));

        app.file_binding_mut(1)
            .expect("binding exists")
            .baseline_epoch = 1;

        let mut effects = crate::runtime::Effects::default();
        crate::app::update(
            &mut app,
            crate::runtime::Msg::Db(rune_db::DbEvent::Ok {
                id: op_id,
                result: rune_db::OpOutcome::MaterializePrep(Box::new(
                    rune_db::MaterializePrep::Overwrite {
                        bound_path: "/vault/note.md".to_string(),
                        expect_hash: BlobHash("stale".to_string()),
                        sync: SyncKind::Diverged,
                        position: rune_db::Seq(0),
                    },
                )),
            }),
            &mut effects,
        );

        assert!(
            app.doc(id).expect("doc exists").last_sync.is_none(),
            "a stale-epoch prepare verdict must never overwrite last_sync"
        );
        assert!(
            app.guard.is_none(),
            "a stale-epoch prepare refusal must never raise the disk-conflict Guard"
        );
        assert!(
            !app.doc(id).expect("doc exists").save_in_flight(),
            "the save attempt must be abandoned"
        );
        let reissued = app
            .db_ops
            .values()
            .find(|pending| pending.is_probe && pending.doc == id)
            .expect("a fresh probe must be issued for the post-rewrite world");
        assert_eq!(reissued.baseline_epoch, Some(1));
    }

    #[test]
    fn a_failed_command_history_write_clears_the_dedup_guard() {
        let mut app = App::new(Buffer::new("body"), None, Arc::new(Mem::new()), None);
        app.command_history.last_persisted = Some("save".to_string());
        app.command_history.ops.insert(42);
        app.command_history.newest_op = Some(42);

        let mut effects = crate::runtime::Effects::default();
        crate::app::update(
            &mut app,
            crate::runtime::Msg::Db(rune_db::DbEvent::Err {
                id: 42,
                error: rune_db::DbFailure::new(rune_db::FailureKind::Rejected, "disk full"),
            }),
            &mut effects,
        );

        assert!(
            app.command_history.last_persisted.is_none(),
            "a failed write must clear the dedup guard so a retry is not skipped forever"
        );
        assert!(!app.command_history.ops.contains(&42));
    }

    #[test]
    fn a_failed_search_history_write_clears_the_dedup_guard() {
        let mut app = App::new(Buffer::new("body"), None, Arc::new(Mem::new()), None);
        app.search_history.last_persisted = Some("hi".to_string());
        app.search_history.ops.insert(7);
        app.search_history.newest_op = Some(7);

        let mut effects = crate::runtime::Effects::default();
        crate::app::update(
            &mut app,
            crate::runtime::Msg::Db(rune_db::DbEvent::Err {
                id: 7,
                error: rune_db::DbFailure::new(rune_db::FailureKind::Rejected, "disk full"),
            }),
            &mut effects,
        );

        assert!(
            app.search_history.last_persisted.is_none(),
            "a failed write must clear the dedup guard so a retry is not skipped forever"
        );
        assert!(!app.search_history.ops.contains(&7));
    }

    #[test]
    fn a_failed_word_wrap_write_is_reported_to_the_user() {
        let mut app = App::new(Buffer::new("body"), None, Arc::new(Mem::new()), None);
        app.wrap_ops.insert(9);

        let mut effects = crate::runtime::Effects::default();
        crate::app::update(
            &mut app,
            crate::runtime::Msg::Db(rune_db::DbEvent::Err {
                id: 9,
                error: rune_db::DbFailure::new(rune_db::FailureKind::Rejected, "disk full"),
            }),
            &mut effects,
        );

        assert!(crate::messages::log_text(&app).contains("word wrap not saved: disk full"));
        assert!(app.wrap_ops.is_empty());
    }

    #[test]
    fn a_dead_writer_drops_every_history_write_and_lets_each_value_be_written_again() {
        let mut app = App::new(Buffer::new("body"), None, Arc::new(Mem::new()), None);
        app.search_history.last_persisted = Some("hi".to_string());
        app.search_history.ops.insert(7);
        app.command_history.last_persisted = Some("save".to_string());
        app.command_history.ops.insert(8);

        let mut effects = crate::runtime::Effects::default();
        crate::app::update(
            &mut app,
            crate::runtime::Msg::Db(rune_db::DbEvent::Fatal {
                error: "writer gone".to_string(),
            }),
            &mut effects,
        );

        assert_eq!(app.history_writes_in_flight(), Vec::<u64>::new());
        assert!(app.search_history.last_persisted.is_none());
        assert!(app.command_history.last_persisted.is_none());
    }
}
