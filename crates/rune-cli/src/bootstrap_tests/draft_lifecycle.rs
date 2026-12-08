use super::harness::{Fault, Launch, WriteLock};
use super::*;

const NO_DRAFTS: [&str; 1] = [""];

fn three_drafts(run: &mut Launch) {
    run.type_text("first draft");
    run.new_draft();
    run.type_text("second draft");
    run.new_draft();
    run.type_text("third draft");
}

fn close_all_drafts(run: &mut Launch) {
    for _ in 0..3 {
        run.close_discard();
    }
}

#[test]
fn closed_drafts_stay_gone_after_relaunch() {
    let home = ScratchHome::new("drafts-stay-gone");
    let mut run = Launch::bare(&home.0);
    three_drafts(&mut run);
    run.relaunch();
    assert_eq!(run.texts().len(), 3, "test setup: all drafts come back");

    close_all_drafts(&mut run);
    run.relaunch();

    assert_eq!(run.texts(), NO_DRAFTS);
}

#[test]
#[ignore = "repro H1: sticky degraded flag skips forget on close"]
fn a_store_error_on_one_draft_never_stops_closing_other_drafts_from_forgetting_them() {
    let home = ScratchHome::new("error-then-close");
    let mut run = Launch::bare(&home.0);
    run.type_text("first draft");
    run.new_draft();
    run.type_text("second draft");
    run.new_draft();
    {
        let _fault = Fault::inject(&run.db_path(), "events", "INSERT");
        run.type_text("third draft");
    }

    close_all_drafts(&mut run);
    run.relaunch();

    assert_eq!(run.texts(), NO_DRAFTS);
}

#[test]
#[ignore = "repro H2: closing a named draft never forgets its row"]
fn a_named_draft_discarded_on_close_is_not_recovered_by_a_bare_launch() {
    let home = ScratchHome::new("named-discard");
    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::new(Mem::new());
    let mut run = Launch::named(&home.0, vfs, "/vault/new.md");
    run.type_text("never saved");

    run.close_discard();
    run.relaunch_bare();

    assert_eq!(run.texts(), NO_DRAFTS);
}

#[test]
#[ignore = "repro H3: a recovered draft is still attributed to its dead author"]
fn a_draft_recovered_by_one_live_rune_is_not_recovered_by_another() {
    let home = ScratchHome::new("two-live-runes");
    let mut first = Launch::bare(&home.0);
    first.type_text("one draft, one owner");
    first.relaunch();
    assert_eq!(first.active_text(), "one draft, one owner");

    let mut second = Launch::bare(&home.0);

    assert_eq!(second.texts(), NO_DRAFTS);
}

#[test]
#[ignore = "repro H4: a busy write degrades the store for good"]
fn a_busy_write_never_stops_closing_drafts_from_forgetting_them() {
    let home = ScratchHome::new("busy-then-close");
    let mut run = Launch::bare(&home.0);
    run.type_text("first draft");
    run.new_draft();
    run.type_text("second draft");
    run.new_draft();
    {
        let _lock = WriteLock::hold(&run.db_path());
        run.type_text("third draft");
    }

    close_all_drafts(&mut run);
    run.relaunch();

    assert_eq!(run.texts(), NO_DRAFTS);
}
