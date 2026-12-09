use super::harness::Launch;
use super::*;
use rune_syntax::wrap::WrapMode;

const A: &str = "/vault/a.md";
const B: &str = "/vault/b.md";

fn vault(label: &str) -> (ScratchHome, Arc<Mem>) {
    let mem = Arc::new(Mem::new());
    mem.save_atomic(Path::new(A), b"alpha").expect("seed a");
    mem.save_atomic(Path::new(B), b"beta").expect("seed b");
    (ScratchHome::new(label), mem)
}

#[test]
fn a_file_with_word_wrap_toggled_off_reopens_off_while_another_file_keeps_the_default() {
    let (home, mem) = vault("wrap-off-reopens");
    let mut run = Launch::named(&home.0, mem, A);
    assert_eq!(run.active_wrap(), WrapMode::Soft);
    run.toggle_wrap();
    assert_eq!(run.active_wrap(), WrapMode::Off);

    run.relaunch_named(A);
    assert_eq!(run.active_wrap(), WrapMode::Off);

    run.relaunch_named(B);
    assert_eq!(run.active_wrap(), WrapMode::Soft);
}

#[test]
fn toggling_word_wrap_back_on_is_remembered_too() {
    let (home, mem) = vault("wrap-back-on");
    let mut run = Launch::named(&home.0, mem, A);
    run.toggle_wrap();
    run.relaunch_named(A);
    run.toggle_wrap();

    run.relaunch_named(A);

    assert_eq!(run.active_wrap(), WrapMode::Soft);
}

#[test]
fn a_renamed_file_keeps_its_word_wrap_choice() {
    let (home, mem) = vault("wrap-renamed");
    let mut run = Launch::named(&home.0, mem, A);
    run.toggle_wrap();
    run.name_draft("2");

    run.relaunch_named("/vault/a2.md");

    assert_eq!(run.active_wrap(), WrapMode::Off);
}

#[test]
fn a_draft_keeps_its_word_wrap_choice_when_it_is_named() {
    let (home, mem) = vault("wrap-named-draft");
    let mut run = Launch::bare_on(&home.0, mem);
    run.type_text("words");
    run.toggle_wrap();
    run.name_draft("fresh");

    run.relaunch_named("/fresh.md");

    assert_eq!(run.active_wrap(), WrapMode::Off);
}

#[test]
fn an_unsaved_draft_comes_back_after_a_restart_with_its_word_wrap_choice() {
    let (home, mem) = vault("wrap-recovered-draft");
    let mut run = Launch::bare_on(&home.0, mem);
    run.type_text("words");
    run.toggle_wrap();

    run.relaunch_bare();

    assert_eq!(run.texts(), ["words"]);
    assert_eq!(run.active_wrap(), WrapMode::Off);
}

#[test]
fn toggling_word_wrap_with_a_degraded_store_still_toggles_and_says_it_is_not_saved() {
    let (home, mem) = vault("wrap-degraded");
    let mut run = Launch::named(&home.0, mem, A);
    run.kill_store();
    run.type_text("!");
    assert!(!run.recovery_enabled(), "test setup: the store degraded");

    run.toggle_wrap();

    assert_eq!(run.active_wrap(), WrapMode::Off);
    let log = run.message_log();
    assert!(
        log.contains("word wrap not saved: the recovery store is degraded"),
        "{log}"
    );
}

#[test]
fn a_draft_toggled_before_its_row_is_acknowledged_still_keeps_the_choice() {
    let (home, mem) = vault("wrap-before-ack");
    let mut run = Launch::bare_on(&home.0, mem);
    run.new_draft_unsettled();
    run.toggle_wrap();
    run.type_text("words");

    run.relaunch_bare();

    assert_eq!(run.texts(), ["words"]);
    assert_eq!(run.active_wrap(), WrapMode::Off);
}

#[test]
fn toggling_word_wrap_off_and_on_before_a_first_open_finishes_loading_keeps_the_users_choice() {
    let (home, mem) = vault("wrap-before-load");
    let mut run = Launch::named(&home.0, mem, B);
    run.toggle_wrap();
    run.relaunch_named(A);

    run.open_unsettled(B);
    run.toggle_wrap_unsettled();
    run.toggle_wrap_unsettled();
    run.settle();

    assert_eq!(run.active_text(), "beta");
    assert_eq!(run.active_wrap(), WrapMode::Soft);
}
