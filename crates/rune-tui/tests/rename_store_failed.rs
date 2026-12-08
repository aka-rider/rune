#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod rename_common;

use std::path::Path;

use rune_tui::rename::RenameState;
use rune_vfs::Vfs;

use rename_common::{
    bound_draft_session, bound_session, commit_name, kill_writer_and_confirm_dead, name_draft,
};

#[test]
fn a_draft_named_after_the_store_died_is_still_created_under_that_name() {
    let (mut session, mem) = bound_draft_session();
    let draft = session.app().active;
    assert!(session.type_("draft body").is_none());
    assert!(session.deliver_db_all().is_none());
    let target = rune_tui::explorer::initial_root(session.app()).join("fresh.md");
    kill_writer_and_confirm_dead(&session, draft);

    name_draft(&mut session, "fresh");
    assert!(session.deliver().is_none());

    assert_eq!(mem.read(&target).unwrap(), b"draft body");
    assert_eq!(session.app().rename, RenameState::Idle);
    assert_eq!(session.app().doc(draft).unwrap().file_name(), "fresh.md");
}

#[test]
fn a_file_renamed_after_the_store_died_is_still_renamed_on_disk() {
    let (mut session, mem) = bound_session();
    let bound = session.app().active;
    kill_writer_and_confirm_dead(&session, bound);

    commit_name(&mut session, "renamed");
    assert!(session.deliver().is_none());

    assert!(mem.read(Path::new("/root/renamed.md")).is_ok());
    assert!(mem.read(Path::new("/root/a.md")).is_err());
    assert_eq!(session.app().rename, RenameState::Idle);
    assert_eq!(session.app().doc(bound).unwrap().file_name(), "renamed.md");
}
