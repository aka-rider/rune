#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::sync::Arc;

use rune_core::buffer::{AppliedEdit, Buffer};
use rune_core::cursor::CursorSet;
use rune_core::undo::{EditKind, Step};
use rune_tui::app::{self, App};
use rune_tui::commands::edit;
use rune_tui::keymap::{KeyCode, KeyInput, Mods};
use rune_tui::merge::MergeState;
use rune_tui::runtime::{Effects, Msg};
use rune_vfs::Mem;

const CTRL: Mods = Mods {
    ctrl: true,
    ..Mods::NONE
};
const ALT: Mods = Mods {
    alt: true,
    ..Mods::NONE
};
const SHIFT: Mods = Mods {
    shift: true,
    ..Mods::NONE
};
const ALT_SUP: Mods = Mods {
    alt: true,
    sup: true,
    ..Mods::NONE
};

fn app_with(content: &str) -> App {
    let mut app = App::new(Buffer::new(content), None, Arc::new(Mem::new()), None);
    let id = app.active;
    app.doc_mut(id)
        .unwrap()
        .set_cursors(CursorSet::new(content.len()));
    app.doc_mut(id).unwrap().viewport.set_size(80, 23);
    app
}

fn send(app: &mut App, msg: Msg) {
    let mut effects = Effects::default();
    app::update(app, msg, &mut effects);
    app.sync_view();
}

fn press(app: &mut App, code: KeyCode, mods: Mods) {
    send(app, Msg::Key(KeyInput { code, mods }));
}

fn type_str(app: &mut App, s: &str) {
    for c in s.chars() {
        press(app, KeyCode::Char(c), Mods::NONE);
    }
}

fn press_n(app: &mut App, n: usize, code: KeyCode, mods: Mods) {
    for _ in 0..n {
        press(app, code, mods);
    }
}

fn undo(app: &mut App) {
    press(app, KeyCode::Char('z'), CTRL);
}

fn redo(app: &mut App) {
    press(app, KeyCode::Char('y'), CTRL);
}

fn content(app: &App) -> String {
    app.active_doc().buffer().content().to_string()
}

fn caret(app: &App) -> usize {
    app.active_doc().cursors().primary().position.get()
}

fn pos(app: &App) -> usize {
    app.active_doc().journal.pos()
}

fn assert_undo_sequence(app: &mut App, expected: &[&str]) {
    for want in expected {
        undo(app);
        assert_eq!(content(app), *want);
    }
}

#[test]
fn typing_a_word_then_a_space_and_a_word_undoes_the_second_word_with_its_space() {
    let mut app = app_with("");
    type_str(&mut app, "foo bar");
    assert_undo_sequence(&mut app, &["foo", ""]);
}

#[test]
fn two_spaces_split_the_space_run_from_both_words() {
    let mut app = app_with("");
    type_str(&mut app, "foo  bar");
    assert_undo_sequence(&mut app, &["foo  ", "foo", ""]);
}

#[test]
fn enter_starts_a_group_that_absorbs_the_next_line() {
    let mut app = app_with("");
    type_str(&mut app, "abc");
    press(&mut app, KeyCode::Enter, Mods::NONE);
    type_str(&mut app, "def");
    assert_eq!(content(&app), "abc\ndef");
    assert_undo_sequence(&mut app, &["abc", ""]);
}

#[test]
fn a_backspace_run_is_restored_by_one_undo() {
    let mut app = app_with("hello world");
    press_n(&mut app, 5, KeyCode::Backspace, Mods::NONE);
    assert_eq!(content(&app), "hello ");
    assert_undo_sequence(&mut app, &["hello world"]);
}

#[test]
fn switching_backspace_to_typing_splits_groups() {
    let mut app = app_with("hello world");
    press_n(&mut app, 2, KeyCode::Backspace, Mods::NONE);
    type_str(&mut app, "xy");
    assert_eq!(content(&app), "hello worxy");
    assert_undo_sequence(&mut app, &["hello wor", "hello world"]);
}

#[test]
fn moving_the_cursor_between_typing_splits_groups() {
    let mut app = app_with("");
    type_str(&mut app, "abc");
    press(&mut app, KeyCode::Home, Mods::NONE);
    type_str(&mut app, "XY");
    assert_eq!(content(&app), "XYabc");
    assert_undo_sequence(&mut app, &["abc", ""]);
}

#[test]
fn paste_and_cut_are_each_one_group() {
    let mut app = app_with("");
    send(&mut app, Msg::Paste("AAA".to_string()));
    send(&mut app, Msg::Paste("BBB".to_string()));
    assert_undo_sequence(&mut app, &["AAA", ""]);

    let mut app = app_with("");
    type_str(&mut app, "foo bar");
    press_n(&mut app, 3, KeyCode::Left, SHIFT);
    press(&mut app, KeyCode::Char('x'), CTRL);
    assert_eq!(content(&app), "foo ");
    type_str(&mut app, "z");
    assert_undo_sequence(&mut app, &["foo ", "foo bar", "foo"]);
}

#[test]
fn word_delete_is_one_group() {
    let mut app = app_with("");
    type_str(&mut app, "foo bar baz");
    press(&mut app, KeyCode::Backspace, ALT);
    press(&mut app, KeyCode::Backspace, ALT);
    assert_eq!(content(&app), "foo ");
    assert_undo_sequence(&mut app, &["foo bar ", "foo bar baz"]);
}

#[test]
fn multi_cursor_typing_groups_like_single_cursor() {
    let mut app = app_with("x\nx");
    let id = app.active;
    app.doc_mut(id).unwrap().set_cursors(CursorSet::new(0));
    press(&mut app, KeyCode::Down, ALT_SUP);
    assert_eq!(app.active_doc().cursors().all().len(), 2);
    type_str(&mut app, "foo bar");
    assert_eq!(content(&app), "foo barx\nfoo barx");
    assert_undo_sequence(&mut app, &["foox\nfoox", "x\nx"]);
}

#[test]
fn held_ctrl_z_undoes_one_group_per_event() {
    let mut app = app_with("");
    type_str(&mut app, "alpha beta gamma");
    assert_undo_sequence(&mut app, &["alpha beta", "alpha", ""]);
    undo(&mut app);
    assert_eq!(content(&app), "");
    assert_eq!(pos(&app), 0);
}

#[test]
fn undo_restores_the_cursor_from_before_the_group() {
    let mut app = app_with("hello");
    press_n(&mut app, 2, KeyCode::Left, Mods::NONE);
    type_str(&mut app, "XY");
    assert_eq!(content(&app), "helXYlo");
    press(&mut app, KeyCode::Home, Mods::NONE);
    undo(&mut app);
    assert_eq!(content(&app), "hello");
    assert_eq!(caret(&app), 3);
}

#[test]
fn redo_restores_the_cursor_after_it() {
    let mut app = app_with("hello");
    press_n(&mut app, 2, KeyCode::Left, Mods::NONE);
    type_str(&mut app, "XY");
    undo(&mut app);
    assert_eq!(caret(&app), 3);
    redo(&mut app);
    assert_eq!(content(&app), "helXYlo");
    assert_eq!(caret(&app), 5);
}

#[test]
fn n_undos_then_n_redos_restore_the_buffer_byte_for_byte() {
    let mut app = app_with("");
    type_str(&mut app, "hi  there");
    press(&mut app, KeyCode::Enter, Mods::NONE);
    type_str(&mut app, "next line");
    press_n(&mut app, 3, KeyCode::Backspace, Mods::NONE);
    let original = content(&app);

    let mut seen = vec![original.clone()];
    while pos(&app) > 0 {
        undo(&mut app);
        seen.push(content(&app));
    }
    assert_eq!(seen.last().unwrap(), "");
    assert!(seen.len() > 3, "the fixture must span several groups");

    for want in seen.iter().rev().skip(1) {
        redo(&mut app);
        assert_eq!(content(&app), *want);
    }
    assert_eq!(content(&app), original);
}

#[test]
fn undo_on_an_empty_journal_changes_nothing() {
    let mut app = app_with("");
    undo(&mut app);
    assert_eq!(content(&app), "");
    assert_eq!(pos(&app), 0);
    assert_eq!(
        rune_tui::messages::newest_text(&app),
        Some("nothing to undo")
    );
    redo(&mut app);
    assert_eq!(
        rune_tui::messages::newest_text(&app),
        Some("nothing to redo")
    );
}

#[test]
fn merge_active_consumes_exactly_one_step_per_press() {
    let mut app = app_with("");
    type_str(&mut app, "hello");
    let id = app.active;
    assert_eq!(app.doc(id).unwrap().journal.undo_group_len(), 5);

    app.merge = MergeState::Active {
        doc: id,
        session: rune_tui::merge::MergeSession {
            conflicts: Vec::new(),
            cur: 0,
            saved_display_name: None,
            theirs_obs: rune_db::ObsId::new(1).expect("nonzero"),
            install_pos: 0,
        },
    };

    edit::undo(&mut app, id);
    assert_eq!(pos(&app), 4);
    edit::undo(&mut app, id);
    assert_eq!(pos(&app), 3);
}

#[test]
fn a_mid_run_apply_failure_leaves_the_durable_position_at_the_step_actually_reached() {
    let mut app = app_with("abZ9");
    let id = app.active;

    let cursors = CursorSet::new(4).all().to_vec();
    let insert = |start: usize, end: usize, text: &str| Step {
        edits: vec![AppliedEdit {
            start,
            end,
            deleted: String::new(),
            insert: text.to_string(),
        }],
        cursors_before: cursors.clone(),
        cursors_after: cursors.clone(),
        kind: EditKind::Insert,
    };
    {
        let doc = app.doc_mut(id).unwrap();
        doc.journal.push(insert(100, 100, "Q"));
        doc.journal.push(insert(2, 3, "Z"));
        doc.journal.push(insert(3, 4, "9"));
    }
    assert_eq!(
        app.doc(id).unwrap().journal.undo_group_len(),
        3,
        "the fixture must be one group so a single press walks into the bad step"
    );

    undo(&mut app);
    assert_eq!(
        content(&app),
        "ab",
        "the successful steps of this press must still have landed"
    );
    assert_eq!(
        pos(&app),
        1,
        "the journal position (mirrored to the durable store) must sit at \
         the step actually reached, not the full planned count and not the \
         pre-press position"
    );
    assert!(
        rune_tui::messages::newest_text(&app)
            .unwrap_or_default()
            .starts_with("undo failed"),
        "the failed step must surface an error"
    );
}

#[test]
fn typing_after_vertical_navigation_is_still_one_group() {
    let mut app = app_with("first line\nsecond line");
    press(&mut app, KeyCode::Up, Mods::NONE);
    press(&mut app, KeyCode::Down, Mods::NONE);
    press(&mut app, KeyCode::Left, Mods::NONE);
    type_str(&mut app, "abc");
    assert_eq!(content(&app).len(), "first line\nsecond line".len() + 3);
    assert_undo_sequence(&mut app, &["first line\nsecond line"]);
}
