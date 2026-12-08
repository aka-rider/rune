//! The launch-action dispatch split out of `main`: `-w` workspace-root
//! validation and resolution, and the multi-file open loop that opens
//! every positional past the first as its own tab.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rune_tui::app::App;
use rune_tui::document::DocumentId;
use rune_tui::resolved::ResolvedPath;
use rune_tui::{workspace, workspaceroot};
use rune_vfs::{FileKind, Vfs};

use crate::cli::CliError;
use crate::db_bootstrap::{
    DbBootstrap, ScratchDoc, bootstrap_db, bootstrap_new_file, bootstrap_store_only,
    bootstrap_untitled_db,
};
use crate::loader::{LoadedFile, load_sighting};
use crate::{AppGuard, exit_code};

/// `-w`'s own validation: `dir` (already absolutized by
/// `cli::parse`) must `stat` successfully as a directory. Distinguishes
/// WHY it didn't — a nonexistent path, an
/// existing non-directory, or some other `stat` failure (permission
/// denied, an I/O error) each get their own [`CliError`] instead of one
/// wildcard "not a directory" collapsing all three. Split out from
/// `bootstrap` so it's exercisable against `Mem` in tests, exactly like
/// `load_sighting` in the parent module.
pub(crate) fn validate_work_dir(vfs: &dyn Vfs, dir: &Path) -> Result<(), CliError> {
    match vfs.stat(dir) {
        Ok(stat) if stat.kind == FileKind::Dir => Ok(()),
        Ok(_) => Err(CliError::NotADirectory(dir.to_path_buf())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(CliError::WorkDirNotFound(dir.to_path_buf()))
        }
        Err(e) => Err(CliError::WorkDirUnreadable(
            dir.to_path_buf(),
            e.to_string(),
        )),
    }
}

/// The one exit path for every [`CliError`] — from `cli::parse` itself or
/// from `validate_work_dir` afterward: the specific message, then
/// [`crate::cli::USAGE_TEXT`], both to stderr.
pub(crate) fn usage_error(e: &CliError) -> std::process::ExitCode {
    eprintln!("rune: {e}");
    eprintln!("{}", crate::cli::USAGE_TEXT);
    std::process::ExitCode::from(exit_code::USAGE)
}

/// `-w` wins outright; otherwise walk up from `cwd` (falling back to the
/// first file's parent) for a `.git`/`.obsidian` marker. Every actual
/// directory read during the walk goes through the injected `vfs`.
pub(crate) fn resolve_root(
    vfs: &dyn Vfs,
    cwd: &Path,
    home: Option<&Path>,
    work_dir: Option<&Path>,
    first_file: Option<&Path>,
) -> PathBuf {
    work_dir.map_or_else(
        || workspaceroot::resolve(vfs, cwd, home, first_file),
        Path::to_path_buf,
    )
}

/// Resolves and opens the first positional, building the `(App,
/// DbBootstrap)` pair `bootstrap` wires up next — split out of
/// `main` to keep it under the 500-line budget. An image path
/// (`kind_for` via `rune_tui::document_support::is_image_path`) never reaches
/// `load_sighting` at all — image bytes are never valid UTF-8 in general, and
/// even a coincidentally UTF-8-clean image must still open read-only, not
/// as editable text — so [`open_first_image`] routes it through the SAME
/// dispatch every extra positional (and the Explorer) already uses,
/// `workspace::open_path`. Every other path keeps the ordinary text-load
/// shape unchanged, in [`open_first_text`].
pub(crate) fn open_first_positional(
    vfs: &Arc<dyn Vfs + Send + Sync>,
    path: ResolvedPath,
    home: Option<&Path>,
) -> Result<(App, DbBootstrap), std::process::ExitCode> {
    if rune_tui::document_support::is_image_path(&path) {
        Ok(open_first_image(vfs, &path, home))
    } else {
        open_first_text(vfs, path, home)
    }
}

/// An image-first launch still needs the session store —
/// later markdown opens (Explorer, extra positionals) must not
/// silently journal nothing for the whole session. The image
/// document itself stays recovery-free either way (`workspace::
/// open_path` binds no `DocDb` for an image), so this only affects
/// documents opened AFTER this one. Opens through a freshly built
/// untitled `App` as an anchor (there is no buffer to pre-load for an
/// image); that anchor's blank draft is closed once the image opens — it
/// was never edited, so discarding it loses nothing, and a single-file
/// image launch should show exactly the image, not the image plus an
/// empty extra tab.
fn open_first_image(
    vfs: &Arc<dyn Vfs + Send + Sync>,
    path: &Path,
    home: Option<&Path>,
) -> (App, DbBootstrap) {
    let mut bootstrap = bootstrap_store_only(Arc::clone(vfs), home);
    let mut app = App::new_untitled(Arc::clone(vfs), bootstrap.db.take());
    let blank = app.active;
    let opened = workspace::open_path(&mut app, path);
    if let Some(image_id) = opened
        && image_id != blank
    {
        // A scratch sink: no runtime/terminal exists yet at this point
        // in the CLI bootstrap, and the blank draft being
        // closed here is never an image document, so `close_now`'s
        // image-delete branch is a no-op on this path either
        // way.
        match workspace::close_now(&mut app, blank, &mut rune_tui::runtime::Effects::default()) {
            workspace::CloseOutcome::Closed => {}
            workspace::CloseOutcome::Unknown => {
                eprintln!("rune: internal error: failed to close the placeholder draft");
            }
        }
    }
    (
        app,
        DbBootstrap {
            banner: bootstrap.banner,
            ..DbBootstrap::default()
        },
    )
}

fn open_first_text(
    vfs: &Arc<dyn Vfs + Send + Sync>,
    path: ResolvedPath,
    home: Option<&Path>,
) -> Result<(App, DbBootstrap), std::process::ExitCode> {
    // One sighting decides both "does this path exist" and, if so, the
    // buffer's text — never a separate `vfs.stat` plus a separate read of
    // the same path.
    let loaded = match load_sighting(vfs.as_ref(), &path) {
        Ok(loaded) => loaded,
        Err(e) => {
            eprintln!("rune: failed to read {}: {e}", path.display());
            return Err(std::process::ExitCode::from(exit_code::IO_ERR));
        }
    };

    // The recovery store. `rune_db::load` itself requires the target to
    // already exist on disk (`vfs.resolve`+`vfs.read` with no
    // NotFound-tolerant branch, unlike `load_sighting` above), so a missing
    // path has nothing to `Load` — but that is not "no recovery this
    // launch": a named-but-not-yet-created file is exactly a recovery-backed
    // untitled draft that already knows its name, so it binds a scratch row
    // instead, the same route the no-positional launch takes
    // (`bootstrap_new_file`). Any bootstrap failure is still non-fatal
    // (protect the user's words over every other feature) — reported to
    // stderr, not to the TUI (which hasn't started yet), and the editor
    // proceeds with `app.db = None`.
    //
    // The buffer stays exactly what `load_sighting` read off disk here —
    // adopting `recovered_content` goes through the same hydration
    // chokepoint (`Document::hydrate`) `db::handle_load_ack` uses, once
    // `App::new` exists to hold it. Pre-replacing the buffer here would skip
    // that chokepoint's suspicion check entirely.
    let (buffer, mut db_bootstrap, raw_bytes) = match loaded {
        Some(LoadedFile { sighting, text }) => {
            let raw_bytes = rune_core::codec::count_raw_bytes(&text);
            (
                rune_core::buffer::Buffer::new(text),
                bootstrap_db(Arc::clone(vfs), &path, home, sighting),
                raw_bytes,
            )
        }
        None => (
            rune_core::buffer::Buffer::new(""),
            bootstrap_new_file(Arc::clone(vfs), &path, home),
            0,
        ),
    };

    let mut app = App::new(
        buffer,
        Some(path.clone()),
        Arc::clone(vfs),
        db_bootstrap.db.take(),
    );
    if raw_bytes > 0 {
        workspace::warn_raw_bytes(&mut app, &path, raw_bytes);
    }
    Ok((app, db_bootstrap))
}

pub(crate) fn open_untitled(
    vfs: &Arc<dyn Vfs + Send + Sync>,
    home: Option<&Path>,
) -> (App, DbBootstrap) {
    let mut bootstrap = bootstrap_untitled_db(Arc::clone(vfs), home);

    let mut app = App::new_untitled(Arc::clone(vfs), bootstrap.db.take());

    let mut first = true;
    for draft in &bootstrap.scratch_docs {
        let id = next_draft_tab(&mut app, &mut first);
        adopt_scratch_doc(&mut app, id, draft);
    }
    for draft in &bootstrap.unbound_drafts {
        let id = next_draft_tab(&mut app, &mut first);
        adopt_unbound_draft(&mut app, id, draft);
    }
    for failure in &bootstrap.skipped_drafts {
        rune_tui::messages::error(
            &mut app,
            format!(
                "skipped a draft that could not be recovered ({failure}); it stays in the recovery store"
            ),
        );
    }

    (
        app,
        DbBootstrap {
            banner: bootstrap.banner,
            ..DbBootstrap::default()
        },
    )
}

fn next_draft_tab(app: &mut App, first: &mut bool) -> DocumentId {
    if std::mem::take(first) {
        return app.active;
    }
    let id = app.open_document(rune_core::buffer::Buffer::new(""));
    let name = workspace::next_untitled_name(app);
    if let Some(doc) = app.doc_mut(id) {
        doc.display_name = Some(name);
    }
    id
}

fn adopt_unbound_draft(app: &mut App, id: DocumentId, draft: &rune_db::Recovered) {
    let Some(doc) = app.doc_mut(id) else { return };
    if let rune_tui::document::Hydration::Refused(reason) =
        doc.hydrate("", &draft.content, &draft.cursors)
    {
        rune_tui::messages::error(app, format!("crash recovery: {reason}"));
    }
}

/// Binds `scratch.db_id` onto `id`'s `Document` and adopts any recovered
/// text — delegated to `rune_tui::db_ack::adopt_scratch_doc`, the same
/// chokepoint every store bind funnels through, so the launch-time path
/// can never drift from the async-ack one.
fn adopt_scratch_doc(app: &mut App, id: DocumentId, scratch: &ScratchDoc) {
    rune_tui::db_ack::adopt_scratch_doc(app, id, scratch.db_id, &scratch.recovery);
}

/// The first positional is already open (in `bootstrap`) and stays the
/// active, displayed document — every REMAINING file opens as its own tab
/// through the same path the Explorer uses. A failure there posts its own
/// message into the log via `workspace::open_path` itself instead of
/// aborting startup — a log has no single-slot limit, so a later failure
/// never silently overwrites an earlier one; every failure across the
/// whole batch gets its own entry.
pub(crate) fn read_diff_left(
    vfs: &dyn Vfs,
    path: &Path,
) -> Result<Vec<u8>, std::process::ExitCode> {
    match vfs.read(path) {
        Ok(bytes) => Ok(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("rune: {} not found", path.display());
            Err(std::process::ExitCode::from(exit_code::IO_ERR))
        }
        Err(e) => {
            eprintln!("rune: failed to read {}: {e}", path.display());
            Err(std::process::ExitCode::from(exit_code::IO_ERR))
        }
    }
}

pub(crate) fn open_extra_files(app: &mut AppGuard, files: &[PathBuf], first_doc_id: DocumentId) {
    for extra in files.iter().skip(1) {
        workspace::open_path(app, extra);
    }
    if files.len() > 1 {
        workspace::switch_to(app, first_doc_id);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use rune_vfs::{Mem, VfsTestExt};

    /// Finding 1 regression: `adopt_scratch_doc` hydrates a recovered
    /// scratch draft into an otherwise-empty buffer — `is_dirty` must read
    /// the recovered bytes as different from the baseline, not fall back to
    /// reading `saved_content` as if it still matched an empty buffer.
    #[test]
    fn adopt_scratch_doc_marks_the_document_dirty() {
        let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(Mem::new());
        let mut app = App::new_untitled(Arc::clone(&vfs), None);
        let id = app.active;

        adopt_scratch_doc(
            &mut app,
            id,
            &ScratchDoc {
                db_id: 1,
                recovery: rune_db::ScratchRecovery {
                    recovered: rune_db::Recovered {
                        content: "recovered draft text".to_string(),
                        cursors: Vec::new(),
                    },
                    ..rune_db::ScratchRecovery::default()
                },
            },
        );

        assert!(
            app.doc(id).expect("doc exists").is_dirty(),
            "a recovered draft that differs from its (empty) baseline must be dirty"
        );
    }

    #[test]
    fn validate_work_dir_rejects_a_regular_file() {
        let vfs = Mem::new();
        let path = Path::new("/not/a/dir.md");
        vfs.save_atomic(path, b"hi").expect("seed the mem vfs");

        let err = validate_work_dir(&vfs, path).expect_err("a regular file is not a directory");
        assert!(matches!(err, CliError::NotADirectory(p) if p == path));
    }

    #[test]
    fn validate_work_dir_distinguishes_a_missing_directory() {
        let vfs = Mem::new();
        let err = validate_work_dir(&vfs, Path::new("/nope"))
            .expect_err("a missing directory must error");
        assert!(matches!(err, CliError::WorkDirNotFound(p) if p == Path::new("/nope")));
    }

    #[test]
    fn validate_work_dir_accepts_an_existing_directory() {
        let vfs = Mem::new();
        vfs.save_atomic(Path::new("/vault/a.md"), b"hi")
            .expect("seed a file so /vault stats as a (synthetic) directory");

        validate_work_dir(&vfs, Path::new("/vault")).expect("an existing directory must validate");
    }

    #[test]
    fn validate_work_dir_distinguishes_an_unreadable_directory_from_a_missing_one() {
        let vfs = Mem::new();
        vfs.fail_next(rune_vfs::OpKind::Stat, std::io::ErrorKind::PermissionDenied);

        let err = validate_work_dir(&vfs, Path::new("/locked"))
            .expect_err("a permission-denied stat must error");
        let description = format!("{err:?}");
        assert!(
            matches!(err, CliError::WorkDirUnreadable(p, _) if p == Path::new("/locked")),
            "a non-NotFound stat failure must report WorkDirUnreadable, not WorkDirNotFound: {description}"
        );
    }

    #[test]
    fn resolve_root_returns_the_explicit_work_dir_unchanged() {
        let vfs = Mem::new();
        let work_dir = Path::new("/explicit/work/dir");

        let root = resolve_root(&vfs, Path::new("/cwd"), None, Some(work_dir), None);

        assert_eq!(root, work_dir);
    }

    #[test]
    fn open_untitled_without_home_still_banners() {
        let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(Mem::new());

        let (_app, db_bootstrap) = open_untitled(&vfs, None);

        assert!(
            db_bootstrap.banner.is_some(),
            "a no-positional launch with no usable $HOME must still surface a banner"
        );
    }
}
