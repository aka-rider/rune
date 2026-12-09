use std::path::{Path, PathBuf};
use std::sync::Arc;

use rune_db::RenameOutcome;
use rune_vfs::Vfs;

use crate::app::App;
use crate::db_failure::{Reach, degrade_if_store_wide};
use crate::document::{DocumentId, Replica};
use crate::messages;
use crate::rename::{Commit, RenameState, Ticket};
use crate::resolved::ResolvedPath;
use crate::runtime::{Cmd, CmdError, Effects, Msg};
use crate::save::gate::{self, SaveEntry};

enum Route {
    Now(Via),
    AfterBind,
}

#[derive(Clone, Copy)]
enum Via {
    Store { db_id: i64, create_only: bool },
    Plain,
}

fn route(app: &App, id: DocumentId) -> Option<Route> {
    let replica = &app.doc(id)?.replica;
    Some(match (replica, app.store().is_ok()) {
        (_, false) | (Replica::Detached(..), true) => Route::Now(Via::Plain),
        (Replica::Binding { .. }, true) => Route::AfterBind,
        (Replica::Bound(doc_db), true) => Route::Now(Via::Store {
            db_id: doc_db.db_id,
            create_only: doc_db.publish_mode.is_create_only(),
        }),
    })
}

pub(crate) fn commit_or_await(
    app: &mut App,
    id: DocumentId,
    to: ResolvedPath,
    effects: &mut Effects,
) -> Commit {
    match route(app, id) {
        None => {
            messages::warn(app, "can't name \u{2014} that document is no longer open");
            Commit::Refused
        }
        Some(Route::Now(via)) => commit_now(app, id, to, via, effects),
        Some(Route::AfterBind) => {
            let name = crate::rename::display_name(to.as_path());
            let verb = match app.doc(id).and_then(|doc| doc.path()) {
                Some(_) => "renaming to",
                None => "creating",
            };
            messages::info(
                app,
                format!("{verb} {name} once crash recovery is ready\u{2026}"),
            );
            app.rename = RenameState::AwaitingBind { doc: id, to };
            Commit::Accepted
        }
    }
}

pub(crate) fn settle_awaiting_bind(app: &mut App, effects: &mut Effects) {
    let RenameState::AwaitingBind { doc, to } = &app.rename else {
        return;
    };
    let (id, to) = (*doc, to.clone());
    let route = route(app, id);
    if matches!(route, Some(Route::AfterBind)) {
        return;
    }
    app.rename = RenameState::Idle;
    let Some(Route::Now(via)) = route else {
        return;
    };
    if commit_now(app, id, to, via, effects) == Commit::Refused {
        crate::rename::return_to_title(app, id);
    }
}

fn commit_now(
    app: &mut App,
    id: DocumentId,
    to: ResolvedPath,
    via: Via,
    effects: &mut Effects,
) -> Commit {
    match via {
        Via::Store { db_id, create_only } => {
            commit_via_store(app, id, to.clone(), db_id, create_only)
                .unwrap_or_else(|StoreFailed| commit_plain(app, id, to, effects))
        }
        Via::Plain => commit_plain(app, id, to, effects),
    }
}

pub(crate) struct StoreFailed;

fn current_path(app: &App, id: DocumentId) -> Option<PathBuf> {
    app.doc(id)
        .and_then(|doc| doc.path())
        .map(Path::to_path_buf)
}

fn commit_via_store(
    app: &mut App,
    id: DocumentId,
    to: ResolvedPath,
    db_id: i64,
    create_only: bool,
) -> Result<Commit, StoreFailed> {
    let Some(from) = current_path(app, id).filter(|_| !create_only) else {
        let Ok(clearance) = gate::clear(app, id, SaveEntry::BindNew) else {
            return Ok(Commit::Refused);
        };
        return crate::save::bind_new_now(app, id, to, db_id, &clearance);
    };
    let Ok(store) = app.store() else {
        return Err(StoreFailed);
    };
    match store.rename_file(rune_db::DocId(db_id), &from, &to) {
        Ok(op_id) => {
            app.db_ops.insert(op_id, crate::db::PendingOp::new(id));
            Ok(committing(app, id, from, to, Ticket::Db(op_id)))
        }
        Err(e) => match degrade_if_store_wide(app, &e) {
            Reach::StoreWide => Err(StoreFailed),
            Reach::Scoped(failure) => {
                messages::error(
                    app,
                    format!("rename not started \u{2014} {failure}; try again"),
                );
                Ok(Commit::Refused)
            }
        },
    }
}

fn commit_plain(app: &mut App, id: DocumentId, to: ResolvedPath, effects: &mut Effects) -> Commit {
    let Some(from) = current_path(app, id) else {
        return create_plain_gated(app, id, to, effects);
    };
    let generation = app.next_rename_gen.mint();
    effects.cmds.push(rename_cmd(
        Arc::clone(&app.vfs),
        from.clone(),
        to.as_path().to_path_buf(),
        generation,
    ));
    committing(app, id, from, to, Ticket::Cmd(generation))
}

fn committing(
    app: &mut App,
    id: DocumentId,
    from: PathBuf,
    to: ResolvedPath,
    ticket: Ticket,
) -> Commit {
    app.rename = RenameState::Committing {
        doc: id,
        from,
        to,
        ticket,
        draft_baseline: None,
    };
    Commit::Accepted
}

/// No `rename_replace` counterpart here: without a store there is nowhere
/// to durably capture the displaced bytes, and that guarantee does not
/// bend for convenience.
pub(crate) fn rename_cmd(
    vfs: Arc<dyn Vfs + Send + Sync>,
    from: PathBuf,
    to: PathBuf,
    generation: crate::generation::RenameGen,
) -> Cmd {
    Cmd::rename(move || {
        let result = match vfs.rename_excl(&from, &to) {
            Ok(()) => Ok(RenameOutcome::Renamed { durable: true }),
            Err(e) if rune_vfs::published_not_durable(&e) => {
                Ok(RenameOutcome::Renamed { durable: false })
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => match vfs.stat(&to) {
                Ok(seen) => Ok(RenameOutcome::Collided { seen }),
                Err(e) => Err(CmdError::Io(e)),
            },
            Err(e) => Err(CmdError::Io(e)),
        };
        Some(Msg::RenameDone { generation, result })
    })
}

/// A pathless draft's Enter is a CREATE, not a rename: a collision here is
/// always a footer refusal, never a `RenameCollision` guard — offering
/// `[R]eplace` would overwrite a foreign file with a buffer that has no CAS
/// baseline.
pub(crate) fn bind_new(app: &mut App, id: DocumentId, name: &str, effects: &mut Effects) -> Commit {
    if gate::clear(app, id, SaveEntry::BindNew).is_err() {
        return Commit::Refused;
    }
    let dir = crate::explorer::initial_root(app);
    let Some(path) = crate::workspace::resolve_or_report(app, &dir.join(name), "create") else {
        return Commit::Refused;
    };
    commit_or_await(app, id, path, effects)
}

fn create_plain_gated(
    app: &mut App,
    id: DocumentId,
    path: ResolvedPath,
    effects: &mut Effects,
) -> Commit {
    if gate::clear(app, id, SaveEntry::BindNew).is_err() {
        return Commit::Refused;
    }
    create_plain(app, id, path, effects);
    Commit::Accepted
}

fn create_plain(app: &mut App, id: DocumentId, path: ResolvedPath, effects: &mut Effects) {
    crate::commands::strip_trailing::leave_reading_then_strip(app, id);
    let (version, content) = app.doc(id).map_or_else(
        || (0, Arc::from("")),
        |d| (d.buffer().version(), Arc::<str>::from(d.buffer().content())),
    );
    let bytes = rune_core::codec::encode(&content).into_owned();
    let generation = app.next_rename_gen.mint();

    effects.cmds.push(create_cmd(
        Arc::clone(&app.vfs),
        path.as_path().to_path_buf(),
        bytes,
        generation,
    ));
    // `from` is EMPTY, and that is the discriminant `apply_outcome`'s
    // `Collided` arm uses to tell a draft-create refusal from a rename
    // collision — structurally unreachable for a rename, which always has
    // a `from`.
    app.rename = RenameState::Committing {
        doc: id,
        from: PathBuf::new(),
        to: path,
        ticket: Ticket::Cmd(generation),
        draft_baseline: Some(crate::document::SaveCapture { version, content }),
    };
}

/// A no-clobber `rune_vfs::put` (`IfAbsent` — durable temp write, then
/// `rename_excl`). A losing race comes back as `Collided` with the
/// winner's stat (the temp is removed); a non-collision publish failure
/// keeps the temp — the only place these bytes physically exist outside
/// the buffer.
fn create_cmd(
    vfs: Arc<dyn Vfs + Send + Sync>,
    path: PathBuf,
    bytes: Vec<u8>,
    generation: crate::generation::RenameGen,
) -> Cmd {
    Cmd::rename(move || {
        let result = match rune_vfs::put(
            vfs.as_ref(),
            &path,
            &bytes,
            rune_vfs::PutCondition::IfAbsent,
        ) {
            Ok(rune_vfs::PutOutcome::Committed { durable, .. }) => {
                Ok(RenameOutcome::Renamed { durable })
            }
            Ok(rune_vfs::PutOutcome::Conflict { current, .. }) => {
                current.sighted.stat().map_or_else(
                    || Err(CmdError::Refused("target already exists".to_string())),
                    |seen| Ok(RenameOutcome::Collided { seen }),
                )
            }
            Ok(_) => Err(CmdError::Refused(
                "create failed: unexpected publish outcome".to_string(),
            )),
            Err(e) => Err(CmdError::Io(e)),
        };
        Some(Msg::RenameDone { generation, result })
    })
}
