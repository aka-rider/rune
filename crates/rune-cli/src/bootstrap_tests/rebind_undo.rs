use super::harness::Launch;
use super::*;

const RACED: &str = "/vault/raced.md";

fn raced_draft(home: &Path) -> Launch {
    let mem = Arc::new(Mem::new());
    let mut run = Launch::named(home, mem.clone(), RACED);
    run.type_text("a");
    run.type_text("b");
    run.type_text("c");
    run.undo();
    mem.save_atomic(Path::new(RACED), b"x")
        .expect("another process creates the target first");
    run.save_and_settle();
    run
}

fn recovery_errors(run: &mut Launch) -> Vec<String> {
    run.error_messages()
        .into_iter()
        .filter(|message| message.contains("recovery could not record"))
        .collect()
}

#[test]
fn a_redo_after_a_lost_create_race_rebinds_the_draft_without_a_recovery_error() {
    let home = ScratchHome::new("redo-after-lost-race");
    let mut run = raced_draft(&home.0);
    assert_eq!(run.active_text(), "ab", "test setup: the undo took effect");

    run.redo();

    assert_eq!(run.active_text(), "abc");
    assert_eq!(recovery_errors(&mut run), Vec::<String>::new());
}

#[test]
fn a_redo_after_a_lost_create_race_survives_relaunch() {
    let home = ScratchHome::new("redo-after-lost-race-relaunch");
    let mut run = raced_draft(&home.0);
    run.redo();
    let on_screen = run.active_text();

    run.hangup();
    run.relaunch_after_hangup();

    assert_eq!(run.active_text(), on_screen);
}

#[test]
fn an_undo_walk_after_a_lost_create_race_matches_the_screen() {
    let home = ScratchHome::new("undo-walk-after-lost-race");
    let mut run = raced_draft(&home.0);

    run.undo();
    assert_eq!(run.active_text(), "a");
    run.redo();
    run.redo();

    assert_eq!(run.active_text(), "abc");
    assert_eq!(recovery_errors(&mut run), Vec::<String>::new());
}

#[test]
fn a_draft_that_lost_its_row_undoes_step_by_step_after_recovery_resumes() {
    let home = ScratchHome::new("lost-row-undo-walk");
    let mut run = Launch::named(&home.0, Arc::new(Mem::new()), RACED);
    run.type_text("one");
    run.delete_rows_of_kind("scratch");
    run.type_text(" two");
    assert!(
        run.newest_message().contains("crash recovery unavailable"),
        "test setup: the lost row was reported: {}",
        run.newest_message()
    );
    run.type_text(" three");
    run.type_text(" four");
    run.type_text(" five");

    run.relaunch_named(RACED);
    assert_eq!(run.active_text(), "one two three four five");
    let mut walked = Vec::new();
    for _ in 0..3 {
        run.undo();
        walked.push(run.active_text());
    }

    assert_eq!(walked, ["one two three four", "one two three", "one two"]);
}

#[test]
fn a_redo_after_a_retried_draft_row_binds_survives_relaunch() {
    let home = ScratchHome::new("retried-row-redo");
    let mut run = Launch::named(&home.0, Arc::new(Mem::new()), RACED);
    run.type_text("one");
    run.delete_rows_of_kind("scratch");
    run.type_text(" two");
    run.type_text_unsettled(" three");
    run.type_text_unsettled(" four");
    run.undo_unsettled();
    run.settle();

    run.redo();

    assert_eq!(run.active_text(), "one two three four");
    assert_eq!(recovery_errors(&mut run), Vec::<String>::new());
    run.relaunch_named(RACED);
    assert_eq!(run.active_text(), "one two three four");
}

#[test]
fn a_redo_after_walking_back_through_a_lost_row_history_restores_every_step() {
    let home = ScratchHome::new("lost-row-redo-walk");
    let mut run = Launch::named(&home.0, Arc::new(Mem::new()), RACED);
    run.type_text("one");
    run.delete_rows_of_kind("scratch");
    run.type_text(" two");
    run.type_text(" three");
    run.type_text(" four");

    run.relaunch_named(RACED);
    run.undo();
    run.undo();
    run.redo();
    run.redo();

    assert_eq!(run.active_text(), "one two three four");
}
