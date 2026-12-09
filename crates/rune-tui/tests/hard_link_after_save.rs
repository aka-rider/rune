#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod rename_common;

use std::path::Path;

use rune_tui::runtime::{CmdKind, Msg};
use rune_tui::workspace;
use rune_vfs::{Vfs, VfsTestExt};

use rename_common::{
    app_with_store, seeded_vfs, send, sup, type_text, wait_for_materialize_prep,
    wait_for_materialize_record, wait_for_probe,
};

#[test]
fn a_saved_tab_no_longer_answers_to_the_old_hard_link_of_its_pre_save_file() {
    let mem = seeded_vfs();
    mem.hard_link(Path::new("/root/a.md"), Path::new("/root/b.md"))
        .expect("b.md links to a.md");
    let (mut app, bridge) = app_with_store(&mem);
    let tab_a = app.active;
    let linked = mem.stat(Path::new("/root/a.md")).unwrap().identity.known();
    app.active_doc_mut().record_file_id(linked);
    type_text(&mut app, "!");

    send(&mut app, sup('s'));
    let prep = wait_for_materialize_prep(&bridge);
    let mut effects = send(&mut app, Msg::Db(prep));
    let save = effects
        .cmds
        .drain(..)
        .find(|cmd| cmd.kind() == CmdKind::Save)
        .expect("the prepare ack spawns the publish");
    send(&mut app, save.run().expect("the publish replies"));
    send(&mut app, Msg::Db(wait_for_materialize_record(&bridge)));
    assert_ne!(
        app.doc(tab_a).unwrap().file_id(),
        linked,
        "the atomic save replaced the file under a.md"
    );

    let opened = workspace::open_path(&mut app, Path::new("/root/b.md")).expect("b.md opens");

    assert_ne!(opened, tab_a, "b.md is now a different file than a.md");
    assert_eq!(app.documents.len(), 2);
}

#[test]
fn a_probe_after_another_program_replaced_the_file_refreshes_the_tab_identity() {
    let mem = seeded_vfs();
    mem.hard_link(Path::new("/root/a.md"), Path::new("/root/b.md"))
        .expect("b.md links to a.md");
    let (mut app, bridge) = app_with_store(&mem);
    let tab_a = app.active;
    let linked = mem.stat(Path::new("/root/a.md")).unwrap().identity.known();
    app.active_doc_mut().record_file_id(linked);
    mem.save_atomic(Path::new("/root/a.md"), b"edited elsewhere")
        .expect("another program replaces a.md");
    workspace::switch_to(&mut app, tab_a);

    send(&mut app, Msg::Db(wait_for_probe(&bridge)));

    assert_eq!(
        app.doc(tab_a).unwrap().file_id(),
        mem.stat(Path::new("/root/a.md")).unwrap().identity.known(),
        "the probe stat re-records the identity of the file now at a.md"
    );
    let opened = workspace::open_path(&mut app, Path::new("/root/b.md")).expect("b.md opens");
    assert_ne!(opened, tab_a, "b.md is the old file, no longer a.md's");
}
