#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::path::Path;
use std::sync::Arc;

use rune_core::buffer::Buffer;
use rune_db::{DbEvent, OpOutcome};
use rune_tui::app::{self, App};
use rune_tui::db::{Db, DbBridge, LoadIssue, LoadPurpose, PendingOp};
use rune_tui::pane::Pane;
use rune_tui::resolved::ResolvedPath;
use rune_tui::runtime::{CmdKind, Effects, Msg};
use rune_tui::{messages, workspace};
use rune_vfs::{Mem, Vfs, VfsTestExt};

const A: &str = "/vault/a.md";
const B: &str = "/vault/b.md";

const SWITCHED: &str = "/vault/b.md is the same file as /vault/a.md (hard link); switched to it";

fn linked_pair() -> Arc<Mem> {
    let mem = Arc::new(Mem::new());
    mem.save_atomic(Path::new(A), b"shared bytes")
        .expect("seed a.md");
    mem.hard_link(Path::new(A), Path::new(B))
        .expect("b.md is a hard link of a.md");
    mem
}

fn vfs_of(mem: &Arc<Mem>) -> Arc<dyn Vfs + Send + Sync> {
    Arc::clone(mem) as Arc<dyn Vfs + Send + Sync>
}

fn resolved(mem: &Arc<Mem>, path: &str) -> ResolvedPath {
    ResolvedPath::resolve(vfs_of(mem).as_ref(), Path::new(path)).expect("the path resolves")
}

fn app_open_on_a(mem: &Arc<Mem>) -> App {
    App::new(
        Buffer::new("shared bytes"),
        Some(resolved(mem, A)),
        vfs_of(mem),
        None,
    )
}

fn ack_load(app: &mut App, bridge: &DbBridge) {
    let evt = bridge.wait_for_bootstrap_event(|evt| {
        matches!(
            evt,
            DbEvent::Ok {
                result: OpOutcome::Load(_),
                ..
            }
        )
    });
    app::update(app, Msg::Db(evt), &mut Effects::default());
}

#[test]
fn opening_a_hard_link_of_an_open_file_switches_to_its_tab_and_says_so() {
    let mem = linked_pair();
    let mut app = app_open_on_a(&mem);
    let tab_a = app.active;
    let other = app.open_document(Buffer::new("elsewhere"));
    workspace::switch_to(&mut app, other);

    let opened = workspace::open_path(&mut app, Path::new(B));

    assert_eq!(opened, Some(tab_a), "the open resolves to the existing tab");
    assert_eq!(app.documents.len(), 2, "no second document for one file");
    assert_eq!(app.active, tab_a, "focus is on the existing tab");
    assert_eq!(
        app.doc(tab_a).unwrap().path(),
        Some(Path::new(A)),
        "the tab keeps its own path"
    );
    assert_eq!(messages::newest_text(&app), Some(SWITCHED));
}

#[test]
fn a_hard_link_open_never_renames_the_stored_binding_of_the_first_path() {
    let mem = linked_pair();
    let bridge = DbBridge::bootstrap();
    let store = rune_db::Store::open_in_memory(
        Arc::new(std::time::SystemTime::now),
        vfs_of(&mem),
        bridge.on_event(),
    )
    .expect("open store");
    let mut app = App::new(
        Buffer::new("shared bytes"),
        Some(resolved(&mem, A)),
        vfs_of(&mem),
        Some(Db::new(store, Arc::clone(&bridge), false)),
    );
    let tab_a = app.active;
    let op_id = app
        .db
        .as_ref()
        .unwrap()
        .store
        .load(Path::new(A))
        .expect("enqueue the open-time load");
    app.db_ops.insert(
        op_id,
        PendingOp::load(
            tab_a,
            LoadIssue {
                issued_version: app.doc(tab_a).unwrap().buffer().version(),
                purpose: LoadPurpose::Recover,
                path: resolved(&mem, A),
            },
        ),
    );
    ack_load(&mut app, &bridge);

    assert_eq!(workspace::open_path(&mut app, Path::new(B)), Some(tab_a));

    assert_eq!(app.doc(tab_a).unwrap().path(), Some(Path::new(A)));
    app.db
        .as_ref()
        .unwrap()
        .store
        .load(Path::new(A))
        .expect("enqueue a probe load of a.md");
    let probe = bridge.wait_for_bootstrap_event(|evt| {
        matches!(
            evt,
            DbEvent::Ok {
                result: OpOutcome::Load(_),
                ..
            }
        )
    });
    let DbEvent::Ok {
        result: OpOutcome::Load(load),
        ..
    } = probe
    else {
        panic!("expected a Load ack");
    };
    assert_eq!(
        load.renamed_from, None,
        "the row still answers to a.md, so it was never rebound to b.md"
    );
}

#[test]
fn a_link_followed_to_a_hard_link_of_an_open_file_issues_no_read_and_focuses_the_tab() {
    let mem = linked_pair();
    let mut app = app_open_on_a(&mem);
    let tab_a = app.active;
    let other = app.open_document(Buffer::new("elsewhere"));
    workspace::switch_to(&mut app, other);
    let mut effects = Effects::default();

    workspace::open_path_async(&mut app, Path::new(B), None, &mut effects);

    assert!(
        effects.cmds.iter().all(|c| c.kind() != CmdKind::ReadFile),
        "nothing is read for a file that is already open"
    );
    assert_eq!(app.active, tab_a);
    assert_eq!(app.focus(), Pane::Editor);
    assert_eq!(messages::newest_text(&app), Some(SWITCHED));
}

#[test]
fn a_read_reply_for_a_path_that_became_a_hard_link_of_an_open_tab_adds_no_tab() {
    let mem = linked_pair();
    let mut app = app_open_on_a(&mem);
    let tab_a = app.active;
    let other = app.open_document(Buffer::new("elsewhere"));
    workspace::switch_to(&mut app, other);

    app::update(
        &mut app,
        Msg::FileOpened {
            path: Path::new(B).to_path_buf(),
            result: Ok(b"shared bytes".to_vec()),
            anchor: None,
            preview_generation: None,
        },
        &mut Effects::default(),
    );

    assert_eq!(app.documents.len(), 2);
    assert_eq!(app.active, tab_a);
    assert_eq!(messages::newest_text(&app), Some(SWITCHED));
}

#[test]
fn two_unrelated_files_stay_two_tabs() {
    let mem = linked_pair();
    mem.save_atomic(Path::new("/vault/c.md"), b"shared bytes")
        .expect("seed c.md with the same bytes");
    let mut app = app_open_on_a(&mem);
    let tab_a = app.active;

    let opened = workspace::open_path(&mut app, Path::new("/vault/c.md")).expect("c.md opens");

    assert_ne!(opened, tab_a);
    assert_eq!(app.documents.len(), 2);
    assert_eq!(messages::newest_text(&app), None);
}

#[test]
fn opening_a_symlink_to_an_open_file_reactivates_its_tab_without_a_hard_link_message() {
    let mem = linked_pair();
    mem.symlink(Path::new("/vault/s.md"), Path::new(A))
        .expect("seed a symlink to a.md");
    let mut app = app_open_on_a(&mem);
    let tab_a = app.active;

    let opened = workspace::open_path(&mut app, Path::new("/vault/s.md"));

    assert_eq!(opened, Some(tab_a));
    assert_eq!(app.documents.len(), 1);
    assert_eq!(messages::newest_text(&app), None);
}
