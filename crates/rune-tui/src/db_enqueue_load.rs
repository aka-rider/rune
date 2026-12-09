use std::path::{Path, PathBuf};

use super::*;
use crate::document::Backing;

// Returns whether the op was actually enqueued: a re-baseline caller must
// drop `id`'s existing `db` binding on `false` rather than leave it
// standing with a baseline it can no longer refresh.
pub fn load_document(
    app: &mut App,
    id: DocumentId,
    path: &crate::resolved::ResolvedPath,
    intent: LoadIntent,
) -> bool {
    load_document_inner(app, id, path, intent, LoadErrorPolicy::Degrade)
}

// Unlike `load_document`, an error here never degrades the store: this
// runs from inside a `Fatal` teardown loop still mid-flight over other
// documents' own saves, and degrading the store from within that loop
// would let its in-flight sweep drop a later document's still-queued save
// before its own synthetic ack even lands. The re-baseline is best-effort
// bookkeeping and must never tear the whole world down.
pub fn load_document_best_effort(
    app: &mut App,
    id: DocumentId,
    path: &crate::resolved::ResolvedPath,
) -> bool {
    load_document_inner(
        app,
        id,
        path,
        LoadIntent::Rebaseline,
        LoadErrorPolicy::Ignore,
    )
}

#[derive(Clone, Copy)]
pub enum LoadIntent {
    Recover,
    Rebaseline,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoadErrorPolicy {
    Degrade,
    Ignore,
}

fn load_document_inner(
    app: &mut App,
    id: DocumentId,
    path: &crate::resolved::ResolvedPath,
    intent: LoadIntent,
    on_err: LoadErrorPolicy,
) -> bool {
    if app.store().is_err() {
        return false;
    }
    let Some(doc) = app.doc(id) else { return false };
    let issued_version = doc.buffer().version();
    let bound_row = doc.doc_db().map(|d| d.db_id);
    let purpose = match intent {
        LoadIntent::Recover => LoadPurpose::Recover,
        LoadIntent::Rebaseline => LoadPurpose::Rebaseline {
            expect_row: bound_row,
        },
    };
    let Ok(store) = app.store() else {
        return false;
    };
    let enqueued = store.load(path.as_path());
    match enqueued {
        Ok(op_id) => {
            app.db_ops.insert(
                op_id,
                PendingOp::load(
                    id,
                    LoadIssue {
                        issued_version,
                        purpose,
                        path: path.clone(),
                    },
                ),
            );
            // A document with no binding yet starts buffering: every edit
            // committed before this op's ack lands must reach the store
            // eventually, not be dropped.
            if let Some(start) = app.doc(id).map(WindowStart::now) {
                open_binding_window(app, id, Backing::File, start, None);
            }
            true
        }
        Err(e) => {
            if on_err == LoadErrorPolicy::Degrade {
                enqueue_failed(app, PendingOp::housekeeping(id), &e);
            }
            false
        }
    }
}

struct Unschedulable(PathBuf);

pub fn probe(app: &mut App, id: DocumentId) {
    probe_all(app, &[id]);
}

pub fn probe_all(app: &mut App, ids: &[DocumentId]) {
    let mut unscheduled: Vec<PathBuf> = Vec::new();
    for &id in ids {
        if let Err(Unschedulable(path)) = enqueue_probe(app, id)
            && !unscheduled.contains(&path)
        {
            unscheduled.push(path);
        }
    }
    if !unscheduled.is_empty() {
        let message = probe_not_scheduled(app.root.as_deref(), &unscheduled);
        crate::messages::warn(app, message);
    }
}

fn probe_not_scheduled(root: Option<&Path>, paths: &[PathBuf]) -> String {
    let names: Vec<String> = paths
        .iter()
        .map(|path| match root {
            Some(root) => crate::filesearch::display_relative(root, path),
            None => path.display().to_string(),
        })
        .collect();
    format!(
        "disk-sync check couldn't be scheduled for {} \u{2014} switch tabs to retry",
        names.join(", ")
    )
}

// Deferred instead of enqueued while any document bound to the same
// `db_id` has a save in flight: a save from one tab invalidates the disk
// for every tab open on that file, so a probe issued now would only read
// the pre-save world and get dropped by the epoch check its ack lands into
// anyway. `FileBinding::pending_probe` records the request instead; the
// materialize-ack handler re-calls this function for every bound document
// once any of their saves resolves, so each ends up reading the disk fact
// fresh from the post-save world, exactly once.
fn enqueue_probe(app: &mut App, id: DocumentId) -> Result<(), Unschedulable> {
    if app.store().is_err() {
        return Ok(());
    }
    let Some(doc) = app.doc(id) else {
        return Ok(());
    };
    let Some(db_id) = doc.doc_db().map(|d| d.db_id) else {
        return Ok(());
    };
    let Some(path) = doc.path().map(Path::to_path_buf) else {
        return Ok(());
    };
    if app.any_save_in_flight_for(db_id) {
        let Some(binding) = app.file_binding_mut(db_id) else {
            return Err(Unschedulable(path));
        };
        binding.pending_probe = true;
        return Ok(());
    }
    if app
        .db_ops
        .values()
        .any(|pending| pending.doc == id && pending.is_probe)
    {
        return Ok(());
    }
    let baseline_epoch = app.file_binding(db_id).map_or(0, |b| b.baseline_epoch);
    let Ok(store) = app.store() else {
        return Ok(());
    };
    match store.probe(rune_db::DocId(db_id)) {
        Ok(op_id) => {
            app.db_ops
                .insert(op_id, PendingOp::probe(id, baseline_epoch));
        }
        Err(e) => enqueue_failed(app, PendingOp::probe(id, baseline_epoch), &e),
    }
    Ok(())
}

struct WindowStart {
    base: String,
    opened_at: usize,
}

impl WindowStart {
    fn now(doc: &crate::document::Document) -> WindowStart {
        WindowStart {
            base: doc.buffer().content().to_string(),
            opened_at: doc.journal.pos(),
        }
    }

    fn before(doc: &crate::document::Document, step: &Step) -> Result<WindowStart, String> {
        let opened_at = doc
            .journal
            .pos()
            .checked_sub(1)
            .ok_or("its journal does not contain the edit that triggered recovery")?;
        let before = rune_core::undo::apply_inverse(doc.buffer(), &step.edits)
            .map_err(|e| format!("the edit that triggered recovery cannot be undone: {e}"))?;
        Ok(WindowStart {
            base: before.content().to_string(),
            opened_at,
        })
    }
}

fn open_binding_window(
    app: &mut App,
    id: DocumentId,
    backing: Backing,
    start: WindowStart,
    first_step: Option<Step>,
) {
    if let Some(doc) = app.doc_mut(id)
        && matches!(doc.replica, Replica::Detached(_))
    {
        doc.replica = Replica::binding(backing, start.base, start.opened_at);
        if let Some(step) = first_step {
            doc.replica.record_edit(step);
        }
    }
}

pub fn create_scratch(app: &mut App, id: DocumentId) {
    let Some(start) = app.doc(id).map(WindowStart::now) else {
        return;
    };
    enqueue_scratch(app, id, start, None);
}

pub(crate) fn create_scratch_for_edit(app: &mut App, id: DocumentId, step: Step) {
    let Some(doc) = app.doc(id) else { return };
    match WindowStart::before(doc, &step) {
        Ok(start) => enqueue_scratch(app, id, start, Some(step)),
        Err(reason) => crate::db_ack::detach_unrecoverable(app, id, reason),
    }
}

fn enqueue_scratch(
    app: &mut App,
    id: DocumentId,
    start: WindowStart,
    first_step: Option<Step>,
) {
    let intended = app
        .doc(id)
        .and_then(|doc| doc.path())
        .map(std::path::Path::to_path_buf);
    let Ok(store) = app.store() else { return };
    let enqueued = match &intended {
        Some(path) => store.create_named_scratch(&path.to_string_lossy()),
        None => store.create_scratch(),
    };
    match enqueued {
        Ok(op_id) => {
            app.db_ops
                .insert(op_id, PendingOp::create_scratch(id, intended));
            open_binding_window(app, id, Backing::Draft, start, first_step);
        }
        Err(e) => enqueue_failed(app, PendingOp::new(id), &e),
    }
}

pub fn forget_scratch(app: &mut App, id: DocumentId, row: crate::db::DraftRow) {
    let store = match app.store() {
        Ok(store) => store,
        Err(Refused::NoStore) => return,
        Err(Refused::Disabled) => {
            crate::messages::warn(
                app,
                "draft kept in recovery: recovery is disabled, so it may return at the next launch",
            );
            return;
        }
    };
    match store.forget_scratch(rune_db::DocId(row.db_id())) {
        Ok(op_id) => {
            app.db_ops.insert(op_id, PendingOp::housekeeping(id));
        }
        Err(e) => enqueue_failed(app, PendingOp::housekeeping(id), &e),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use rune_core::buffer::Buffer;
    use rune_vfs::{Mem, VfsTestExt};

    use crate::db::{Db, DbBridge, DocDb, PublishMode};
    use crate::document::{DocumentId, Replica};

    use super::{App, probe, probe_all};

    fn in_memory_db() -> Db {
        let vfs: Arc<dyn rune_vfs::Vfs + Send + Sync> = Arc::new(Mem::new());
        let clock: rune_db::ClockFn = Arc::new(std::time::SystemTime::now);
        let store =
            rune_db::Store::open_in_memory(clock, vfs, Box::new(|_evt| {})).expect("open store");
        let bridge = DbBridge::bootstrap();
        Db::new(store, bridge, false)
    }

    fn app_at_doc_md(vfs: Arc<Mem>) -> App {
        let path = crate::resolved::ResolvedPath::resolve(vfs.as_ref(), Path::new("/doc.md"))
            .expect("the launch path resolves");
        App::new(Buffer::new("hello"), Some(path), vfs, Some(in_memory_db()))
    }

    fn bind_with_save_in_flight(app: &mut App, id: DocumentId, db_id: i64) {
        let doc = app.doc_mut(id).expect("doc open");
        doc.replica = Replica::Bound(DocDb::new(
            db_id,
            PublishMode::OverwriteExisting,
            rune_db::Seq(0),
        ));
        let (version, content) = (doc.buffer().version(), Arc::from(doc.buffer().content()));
        doc.begin_save(version, content);
    }

    #[test]
    fn a_deferral_with_no_file_binding_to_stash_it_in_is_reported_to_the_caller() {
        let mut app = app_at_doc_md(Arc::new(Mem::new()));
        let id = app.active;
        bind_with_save_in_flight(&mut app, id, 1);

        probe(&mut app, id);

        assert_eq!(
            crate::messages::newest_text(&app),
            Some("disk-sync check couldn't be scheduled for /doc.md \u{2014} switch tabs to retry"),
            "a deferral that could not be recorded must be reported, not silently dropped"
        );
    }

    #[test]
    fn unrecordable_deferrals_post_one_warning_naming_each_file_once() {
        let vfs = Arc::new(Mem::new());
        vfs.save_atomic(Path::new("/other.md"), b"other")
            .expect("seed other.md");
        let mut app = app_at_doc_md(Arc::clone(&vfs));
        app.set_root(PathBuf::from("/"));
        let doc = app.active;
        let other =
            crate::workspace::open_path(&mut app, Path::new("/other.md")).expect("other.md opens");
        bind_with_save_in_flight(&mut app, doc, 1);
        bind_with_save_in_flight(&mut app, other, 2);

        probe_all(&mut app, &[doc, other, doc]);

        let log = crate::messages::log_text(&app);
        assert_eq!(
            log.matches("couldn't be scheduled").count(),
            1,
            "one warning for the whole batch, got {log:?}"
        );
        assert_eq!(
            crate::messages::newest_text(&app),
            Some(
                "disk-sync check couldn't be scheduled for doc.md, other.md \u{2014} switch tabs to retry"
            )
        );
    }

    #[test]
    fn unrecordable_deferrals_tell_same_named_files_apart_by_their_folder() {
        let vfs = Arc::new(Mem::new());
        vfs.save_atomic(Path::new("/a/notes.md"), b"a")
            .expect("seed a/notes.md");
        vfs.save_atomic(Path::new("/b/notes.md"), b"b")
            .expect("seed b/notes.md");
        let mut app = app_at_doc_md(Arc::clone(&vfs));
        app.set_root(PathBuf::from("/"));
        let first = crate::workspace::open_path(&mut app, Path::new("/a/notes.md"))
            .expect("a/notes.md opens");
        let second = crate::workspace::open_path(&mut app, Path::new("/b/notes.md"))
            .expect("b/notes.md opens");
        bind_with_save_in_flight(&mut app, first, 1);
        bind_with_save_in_flight(&mut app, second, 2);

        probe_all(&mut app, &[first, second]);

        assert_eq!(
            crate::messages::newest_text(&app),
            Some(
                "disk-sync check couldn't be scheduled for a/notes.md, b/notes.md \u{2014} switch tabs to retry"
            )
        );
    }
    #[test]
    fn a_deferral_that_is_recorded_reports_success() {
        let mut app = app_at_doc_md(Arc::new(Mem::new()));
        let id = app.active;
        bind_with_save_in_flight(&mut app, id, 1);
        app.install_or_join_file_binding(1, None);

        probe(&mut app, id);

        assert!(
            !crate::messages::log_text(&app).contains("couldn't be scheduled"),
            "a recorded deferral posts no warning"
        );
        assert!(
            app.file_binding(1)
                .expect("binding installed")
                .pending_probe,
            "the probe must actually have been deferred"
        );
    }
}
