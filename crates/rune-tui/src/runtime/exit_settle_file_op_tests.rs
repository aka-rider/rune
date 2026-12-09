#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc;

use rune_core::buffer::Buffer;
use rune_vfs::{Mem, Vfs, VfsTestExt};

use crate::app::App;
use crate::runtime::pool::Pool;
use crate::runtime::{Cmd, CmdKind, Effects, Msg, PublishThreads, spawn_cmd};

use super::settle_exit;

struct InFlightFileOp {
    app: App,
    mem: Arc<Mem>,
    held: Option<Cmd>,
    gate: mpsc::Sender<()>,
}

type GatedRun = Box<dyn FnOnce() -> Option<Msg> + Send>;

fn gate_cmd(app: App, mem: Arc<Mem>, op: Cmd, wrap: fn(GatedRun) -> Cmd) -> InFlightFileOp {
    let (gate, gated) = mpsc::channel::<()>();
    let held = wrap(Box::new(move || {
        gated.recv().ok()?;
        op.run()
    }));
    InFlightFileOp {
        app,
        mem,
        held: Some(held),
        gate,
    }
}

fn app_on(mem: &Arc<Mem>, path: &str) -> App {
    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::clone(mem) as Arc<dyn Vfs + Send + Sync>;
    let launch = crate::resolved::ResolvedPath::resolve(vfs.as_ref(), Path::new(path))
        .expect("the launch path resolves");
    App::new(Buffer::new("hello"), Some(launch), vfs, None)
}

fn storeless_rename_in_flight() -> InFlightFileOp {
    let mem = Arc::new(Mem::new());
    mem.save_atomic(Path::new("/old.md"), b"hello")
        .expect("seed old.md");
    let mut app = app_on(&mem, "/old.md");
    app.title.set_text("new.md");
    let mut effects = Effects::default();
    assert_eq!(
        crate::rename::begin(&mut app, &mut effects),
        crate::rename::Commit::Accepted
    );
    let rename = effects
        .cmds
        .into_iter()
        .find(|cmd| cmd.kind() == CmdKind::Rename)
        .expect("a store-less rename runs as a Cmd");
    gate_cmd(app, mem, rename, Cmd::rename)
}

fn trash_in_flight() -> InFlightFileOp {
    let mem = Arc::new(Mem::new());
    mem.save_atomic(Path::new("/doc.md"), b"hello")
        .expect("seed doc.md");
    let mut app = app_on(&mem, "/doc.md");
    let mut effects = Effects::default();
    crate::trash::confirm(&mut app, "/doc.md".into(), &mut effects);
    let trash = effects
        .cmds
        .into_iter()
        .find(|cmd| cmd.kind() == CmdKind::Trash)
        .expect("a trash runs as a Cmd");
    gate_cmd(app, mem, trash, Cmd::trash)
}

impl InFlightFileOp {
    fn quit(&mut self, on_first_frame: impl FnOnce(&Mem)) -> Vec<String> {
        let (tx, rx) = crate::runtime::loop_channel(None);
        let saves = PublishThreads::default();
        let pool = Pool::new(1, tx.clone());
        let held = self.held.take().expect("quit once");
        spawn_cmd(held, tx.clone(), &saves, &pool);
        self.app.should_quit = true;
        let posts = crate::messages::posts(&self.app);
        let mut on_first_frame = Some(on_first_frame);
        let mem = Arc::clone(&self.mem);
        let gate = self.gate.clone();
        settle_exit(&mut self.app, rx, &tx, &saves, posts, &mut |_| {
            if let Some(act) = on_first_frame.take() {
                act(&mem);
                gate.send(()).expect("open the gate");
            }
        })
    }
}

#[test]
fn a_store_less_rename_in_flight_at_quit_is_completed_before_exit() {
    let mut session = storeless_rename_in_flight();

    let errors = session.quit(|_| {});

    assert_eq!(
        session.mem.read(Path::new("/new.md")).expect("read new.md"),
        b"hello",
        "the rename the user asked for must land even when the quit arrives mid-rename"
    );
    assert!(!session.app.rename.in_flight());
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn a_store_less_rename_that_fails_during_quit_is_reported() {
    let mut session = storeless_rename_in_flight();

    let errors = session.quit(|mem| mem.remove(Path::new("/old.md")).expect("remove old.md"));

    assert!(
        matches!(errors.as_slice(), [only, _kept] if only.starts_with("could not rename old.md")),
        "{errors:?}"
    );
}

#[test]
fn a_trash_in_flight_at_quit_is_completed_before_exit() {
    let mut session = trash_in_flight();

    let errors = session.quit(|_| {});

    assert!(
        session.mem.read(Path::new("/doc.md")).is_err(),
        "the trash the user confirmed must land even when the quit arrives mid-trash"
    );
    assert!(!session.app.trash.in_flight());
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn a_trash_that_fails_during_quit_is_reported() {
    let mut session = trash_in_flight();

    let errors = session.quit(|mem| mem.remove(Path::new("/doc.md")).expect("remove doc.md"));

    assert!(
        matches!(errors.as_slice(), [only, _kept] if only.starts_with("trash failed")),
        "{errors:?}"
    );
}
