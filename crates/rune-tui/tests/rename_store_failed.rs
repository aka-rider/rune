#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod rename_common;

use std::path::Path;

use rune_tui::rename::RenameState;
use rune_vfs::{Vfs, VfsTestExt};

use rename_common::{
    bound_draft_session, bound_session, commit_name, kill_store_through,
    kill_writer_and_confirm_dead, name_draft,
};

fn recovery_disabled_posts(session: &rune_fuzz::Session) -> usize {
    rune_tui::messages::log(session.app())
        .iter()
        .filter(|message| message.text.starts_with("recovery disabled"))
        .map(|message| message.count.get())
        .sum()
}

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

#[test]
fn a_file_renamed_on_a_degraded_store_takes_the_storeless_path_and_warns_once() {
    let (mut session, mem) = bound_session();
    let bound = session.app().active;
    kill_store_through(&mut session, bound);
    assert_eq!(recovery_disabled_posts(&session), 1);

    commit_name(&mut session, "renamed");
    assert!(session.deliver().is_none());

    assert!(mem.read(Path::new("/root/renamed.md")).is_ok());
    assert_eq!(session.app().rename, RenameState::Idle);
    assert_eq!(recovery_disabled_posts(&session), 1);
}

#[test]
fn a_draft_named_on_a_degraded_store_takes_the_storeless_path_and_warns_once() {
    let (mut session, mem) = bound_draft_session();
    let draft = session.app().active;
    assert!(session.type_("draft body").is_none());
    assert!(session.deliver_db_all().is_none());
    let target = rune_tui::explorer::initial_root(session.app()).join("fresh.md");
    kill_store_through(&mut session, draft);
    assert_eq!(recovery_disabled_posts(&session), 1);

    name_draft(&mut session, "fresh");
    assert!(session.deliver().is_none());

    assert!(mem.read(&target).is_ok());
    assert_eq!(session.app().rename, RenameState::Idle);
    assert_eq!(recovery_disabled_posts(&session), 1);
}

#[test]
fn a_collision_on_a_degraded_store_does_not_offer_replace() {
    let (mut session, mem) = bound_session();
    let bound = session.app().active;
    mem.save_atomic(Path::new("/root/b.md"), b"theirs")
        .expect("seed b.md");
    kill_store_through(&mut session, bound);

    commit_name(&mut session, "b");
    assert!(session.deliver().is_none());

    assert!(
        matches!(session.app().rename, RenameState::Collision { .. }),
        "expected a collision, got {:?}",
        session.app().rename
    );
    assert!(
        !rune_tui::footer::footer_text(session.app())
            .contains(rune_tui::guard::RENAME_REPLACE.help),
        "replace needs a working store to capture the displaced bytes"
    );
}
